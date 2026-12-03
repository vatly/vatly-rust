//! Fluent end to end: builders against the mock API, and the mock's signed webhooks delivered
//! over HTTP to a receiver that runs the processor into in-memory storage.

use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{HeaderMap, StatusCode};
use vatly_fluent::api::types::{MandateMethod, SubscriptionStatus};
use vatly_fluent::memory::*;
use vatly_fluent::storage::{FluentEvent, SubscriptionRepository};
use vatly_fluent::{Config, CustomerProfile, Error, Vatly, Wiring};
use vatly_mock::MockVatly;

const KEY: &str = "test_fluent_key_abcdefghijklmn";
const SECRET: &str = "whsec_fluent_e2e";

struct App {
    vatly: Vatly,
    mock: MockVatly,
    subscriptions: Arc<MemorySubscriptions>,
    orders: Arc<MemoryOrders>,
    bindings: Arc<MemoryCustomerBindings>,
    calls: Arc<MemoryWebhookCalls>,
    events: Arc<MemoryEvents>,
    reversals: Arc<MemoryReversals>,
}

/// Status a receiver answers, the way vatly-laravel's controller does.
fn status_for(result: &Result<vatly_api::webhooks::Webhook, Error>) -> StatusCode {
    match result {
        Ok(_) => StatusCode::CREATED,
        Err(Error::WebhookSecretNotConfigured) => StatusCode::SERVICE_UNAVAILABLE,
        Err(Error::InvalidWebhookSignature | Error::WebhookModeMismatch { .. }) => StatusCode::FORBIDDEN,
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

async fn app() -> App {
    let mock = MockVatly::start().await;
    let (subscriptions, orders, bindings, calls, events, reversals) = Default::default();
    let mut config = Config::new(KEY);
    config.api_url = Some(mock.url.clone());
    config.webhook_secret = Some(SECRET.into());
    config.default_redirect_url_success = Some("https://app.test/billing/ok".into());
    config.default_redirect_url_canceled = Some("https://app.test/billing/no".into());
    let app = App {
        vatly: Vatly::new(
            Wiring::new(config)
                .subscriptions(Arc::clone(&subscriptions) as _)
                .orders(Arc::clone(&orders) as _)
                .customer_bindings(Arc::clone(&bindings) as _)
                .webhook_calls(Arc::clone(&calls) as _)
                .events(Arc::clone(&events) as _)
                .reversals(Arc::clone(&reversals) as _),
        )
        .unwrap(),
        mock,
        subscriptions,
        orders,
        bindings,
        calls,
        events,
        reversals,
    };

    let processor = app.vatly.webhook_processor();
    let receiver = axum::Router::new().route(
        "/webhooks/vatly",
        axum::routing::post(move |headers: HeaderMap, body: Bytes| {
            let processor = processor.clone();
            async move {
                let signature = headers.get("Vatly-Signature").and_then(|v| v.to_str().ok()).unwrap_or_default();
                status_for(&processor.handle(&body, signature).await)
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/webhooks/vatly", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, receiver).await.unwrap() });
    app.mock.webhooks_to(url, SECRET);
    app
}

#[tokio::test]
async fn a_bound_customer_subscribes_and_webhooks_sync_the_local_records() {
    let app = app().await;
    let plan = app.mock.add_plan("Pro", 1500, true);
    let pro_plus = app.mock.add_plan("Pro Plus", 3000, true);

    let customer = app
        .vatly
        .customers()
        .create_for("user-42", &CustomerProfile::new("ada@example.test", Some("Ada")))
        .await
        .unwrap();
    assert!(matches!(
        app.vatly.customers().create_for("user-42", &CustomerProfile::new("x@example.test", None)).await,
        Err(Error::CustomerAlreadyBound { .. })
    ));

    let checkout = app
        .vatly
        .subscription_builder(CustomerProfile::vatly_id(&customer.id))
        .to_plan(&plan)
        .with_percentage_discount(10, Some("Launch"))
        .create()
        .await
        .unwrap();
    let order_id = app.mock.pay_checkout(&checkout.id, "ada@example.test").await.unwrap();

    let deliveries = app.mock.deliveries();
    let names: Vec<_> = deliveries.iter().map(|d| (d.event_name.as_str(), d.status)).collect();
    assert_eq!(names, [("checkout.paid", Some(201)), ("order.paid", Some(201)), ("subscription.started", Some(201))]);

    let order = &app.orders.all()[0];
    assert_eq!((order.vatly_id.as_str(), order.host_customer_id.as_deref()), (order_id.as_str(), Some("user-42")));
    // €15.00 − 10% = €13.50, + 21% VAT = €16.34 (rounded).
    assert_eq!((order.subtotal, order.total, order.status.as_str()), (1350, 1634, "paid"));
    let subscription = app.subscriptions.all().pop().unwrap();
    assert_eq!(subscription.host_customer_id.as_deref(), Some("user-42"));
    assert_eq!(subscription.mandate.as_ref().unwrap().method, MandateMethod::Card);
    assert!(subscription.is_valid() && subscription.is_recurring());

    // The audit log redacts personal data.
    let order_call = app.calls.all().into_iter().find(|c| c.event_name == "order.paid").unwrap();
    assert_eq!(order_call.object["customerDetails"]["email"], "[redacted]");
    assert_eq!(order_call.vatly_customer_id.as_deref(), Some(customer.id.as_str()));
    let created: Vec<_> = app.events.all().into_iter().filter(|e| !matches!(e, FluentEvent::Webhook(_))).collect();
    assert_eq!(created.len(), 2);

    // Swap now: the handle stores the new plan; the subscription.updated webhook agrees.
    let handle = app.vatly.find_subscription(&subscription.vatly_id).await.unwrap().unwrap();
    let handle = handle.swap_without_charge(&pro_plus).await.unwrap();
    assert_eq!(handle.record().plan_id, pro_plus);
    let request = app.mock.requests().into_iter().rev().find(|r| r.method == "PATCH").unwrap();
    assert_eq!(
        request.body.unwrap(),
        serde_json::json!({"subscriptionPlanId": pro_plus, "prorationCharge": false, "applyImmediately": true})
    );
    assert_eq!(app.subscriptions.find_by_vatly_id(&subscription.vatly_id).await.unwrap().unwrap().name, "Pro Plus");

    // Cancel with a grace period: the webhook sets a future end date; resume clears it.
    handle.cancel().await.unwrap();
    let canceled = app.subscriptions.find_by_vatly_id(&subscription.vatly_id).await.unwrap().unwrap();
    assert!(canceled.is_on_grace_period() && canceled.is_valid() && !canceled.is_recurring());
    assert_eq!(handle.live().await.unwrap().status, SubscriptionStatus::OnGracePeriod);
    let resumed = app.vatly.subscription(canceled).resume().await.unwrap();
    assert!(resumed.record().is_active());

    // A full refund lands in the reversal store.
    app.vatly.api().orders().create_full_refund(&order_id, &Default::default()).await.unwrap();
    let reversal = app.reversals.all().pop().unwrap();
    assert_eq!((reversal.kind.as_str(), reversal.total, reversal.status.as_str()), ("refund", -1634, "refunded"));
    let order_line = &app.vatly.api().orders().get(&order_id).await.unwrap().lines[0];
    let refund_line = &reversal.lines[0];
    assert_eq!(reversal.lines.len(), 1);
    assert_eq!(refund_line.original_order_line_id.as_deref(), Some(order_line.id.as_str()));
    assert_eq!(
        (&refund_line.product_type, &refund_line.product_id),
        (&order_line.product_type, &order_line.product_id)
    );
    assert!(app.vatly.order(app.orders.all()[0].clone()).is_reversed().await.unwrap());
}

#[tokio::test]
async fn an_anonymous_checkout_is_claimed_and_redelivery_is_idempotent() {
    let app = app().await;
    let product = app.mock.add_product("Ebook", 900, true);
    let checkout = app
        .vatly
        .checkout_builder(CustomerProfile::anonymous())
        .with_item(vatly_api::types::CheckoutProduct::new(&product))
        .create()
        .await
        .unwrap();
    assert!(!app.vatly.claim_customer_from_checkout(&checkout.id, "user-7").await.unwrap());

    app.mock.pay_checkout(&checkout.id, "guest@example.test").await.unwrap();
    let order = app.orders.all().pop().unwrap();
    assert_eq!(order.host_customer_id, None);
    assert_eq!(app.bindings.recorded(), std::slice::from_ref(&order.customer_id));

    assert!(app.vatly.claim_customer_from_checkout(&checkout.id, "user-7").await.unwrap());
    assert_eq!(
        app.vatly.customers().host_customer_id_for(&order.customer_id).await.unwrap().as_deref(),
        Some("user-7")
    );

    // The same delivery twice keeps one order.
    let live = app.vatly.api().orders().get(&order.vatly_id).await.unwrap();
    let body = serde_json::json!({
        "id": "webhook_event_dup", "resource": "webhook_event", "eventName": "order.paid", "entityType": "order",
        "entityId": live.id, "createdAt": "2026-11-30T10:00:00+00:00", "testmode": true, "object": live,
    })
    .to_string();
    let processor = app.vatly.webhook_processor();
    for _ in 0..2 {
        let signature = vatly_api::webhooks::signature_header(&body, SECRET, jiff::Timestamp::now().as_second());
        processor.handle(body.as_bytes(), &signature).await.unwrap();
    }
    assert_eq!(app.orders.all().len(), 1);
}

#[tokio::test]
async fn bad_deliveries_are_refused_with_the_right_error() {
    let app = app().await;
    let processor = app.vatly.webhook_processor();
    let live_body = r#"{"id":"e","resource":"webhook_event","eventName":"webhook.setup","entityType":"webhook","entityId":"w","createdAt":"2026-11-30T10:00:00+00:00","testmode":false,"object":{}}"#;
    let now = jiff::Timestamp::now().as_second();

    let err =
        processor.handle(live_body.as_bytes(), &vatly_api::webhooks::signature_header(live_body, SECRET, now)).await;
    assert_eq!(status_for(&err), StatusCode::FORBIDDEN);
    assert!(matches!(err, Err(Error::WebhookModeMismatch { testmode: false })));
    let err =
        processor.handle(live_body.as_bytes(), &vatly_api::webhooks::signature_header(live_body, "wrong", now)).await;
    assert!(matches!(err, Err(Error::InvalidWebhookSignature)));
    assert!(matches!(processor.handle(live_body.as_bytes(), "").await, Err(Error::InvalidWebhookSignature)));

    let unconfigured = Vatly::api_only(KEY).unwrap().webhook_processor();
    assert_eq!(
        status_for(&unconfigured.handle(live_body.as_bytes(), "t=1,v1=x").await),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert!(app.calls.all().is_empty());
}
