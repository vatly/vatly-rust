//! The provider inside a real Laravel for Rust application: SQLite in memory, migrations run by
//! `migrate`, the API mocked, and signed deliveries posted through the framework's router.

use laravel::Application;
use laravel::config::Env;
use laravel::config::database::ConnectionConfig;
use laravel::db::DatabaseManager;
use laravel::testing::{MakesConsoleRequests, MakesHttpRequests};
use serde_json::{Value, json};
use vatly_laravel::{Vatly, VatlyServiceProvider};
use vatly_mock::MockVatly;

const KEY: &str = "test_laravel_key_abcdefghijklm";
const SECRET: &str = "whsec_laravel_e2e";

fn application(mock: &MockVatly, secret: &str) -> Application {
    let mut memory = ConnectionConfig::new("sqlite::memory:");
    memory.max_connections = 1;
    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "testing"),
            ("VATLY_KEY", KEY),
            ("VATLY_API_URL", mock.url.as_str()),
            ("VATLY_WEBHOOK_SECRET", secret),
            ("VATLY_REDIRECT_URL_SUCCESS", "https://app.test/ok"),
            ("VATLY_REDIRECT_URL_CANCELED", "https://app.test/no"),
        ]))
        .with_config(move |config, _| {
            config.database.default = "primary".into();
            config.database.connections.insert("primary".into(), memory);
        })
        .with_providers(|providers| {
            providers.add(VatlyServiceProvider);
        })
        .create()
}

fn delivery(event_name: &str, entity_type: &str, object: &Value, testmode: bool) -> (String, String) {
    let body = json!({
        "id": format!("webhook_event_{}", object["id"].as_str().unwrap_or("x")), "resource": "webhook_event",
        "eventName": event_name, "reason": null, "entityType": entity_type,
        "entityId": object["id"], "object": object, "createdAt": "2026-11-30T10:00:00+00:00", "testmode": testmode,
    })
    .to_string();
    let signature = vatly_api::webhooks::signature_header(&body, SECRET, jiff::Timestamp::now().as_second());
    (body, signature)
}

async fn post(app: &Application, (body, signature): (String, String)) -> u16 {
    app.post("/webhooks/vatly")
        .header("content-type", "application/json")
        .header("Vatly-Signature", signature)
        .body(body)
        .await
        .status()
        .as_u16()
}

async fn count(app: &Application, sql: &'static str) -> i64 {
    count_with(app, sql, None).await
}

async fn count_with(app: &Application, sql: &'static str, bind: Option<&str>) -> i64 {
    let mut query = app.resolve::<DatabaseManager>().await.connection("primary").unwrap().query(sql);
    if let Some(value) = bind {
        query = query.bind(value.to_owned());
    }
    let rows = query.select().await.unwrap();
    rows[0].try_get(0usize).unwrap()
}

#[tokio::test]
async fn webhooks_through_the_router_fill_the_billing_tables() {
    let mock = MockVatly::start().await;
    let plan = mock.add_plan("Pro", 1200, true);
    let app = application(&mock, SECRET);
    app.command("migrate").await.assert_successful();

    // A checkout through the shared service, then the mock pays it.
    let (customer_id, checkout_id) = app
        .scope(async || {
            let vatly = laravel::resolve::<Vatly>().await.unwrap();
            let customer = vatly
                .customers()
                .create_for("user-1", &vatly_laravel::CustomerProfile::new("u1@example.test", None))
                .await
                .unwrap();
            let checkout = vatly
                .subscription_builder(vatly_laravel::CustomerProfile::vatly_id(&customer.id))
                .to_plan(&plan)
                .with_percentage_discount(25, Some("Launch"))
                .create()
                .await
                .unwrap();
            (customer.id, checkout.id)
        })
        .await;
    let order_id = mock.pay_checkout(&checkout_id, "u1@example.test").await.unwrap();
    let order = mock.resource(&order_id).unwrap();
    let subscription_id = order["lines"][0]["relatedResources"]["subscriptionId"].as_str().unwrap().to_owned();
    let subscription = mock.resource(&subscription_id).unwrap();

    assert_eq!(post(&app, delivery("order.paid", "order", &order, true)).await, 201);
    assert_eq!(post(&app, delivery("subscription.started", "subscription", &subscription, true)).await, 201);
    // Redelivery stores nothing twice.
    assert_eq!(post(&app, delivery("order.paid", "order", &order, true)).await, 201);

    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM vatly_orders WHERE host_customer_id = 'user-1' AND subtotal = 900 AND status = 'paid'"
        )
        .await,
        1
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM vatly_order_lines").await, 1);
    assert_eq!(
        count(
            &app,
            "SELECT COUNT(*) FROM vatly_subscriptions WHERE host_customer_id = 'user-1' AND mandate_method = 'card'"
        )
        .await,
        1
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM vatly_webhook_calls").await, 3);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM vatly_webhook_calls WHERE payload LIKE '%u1@example.test%'").await, 0);
    assert_eq!(
        count_with(
            &app,
            "SELECT COUNT(*) FROM vatly_customers WHERE vatly_customer_id = ? AND host_customer_id = 'user-1'",
            Some(&customer_id)
        )
        .await,
        1
    );

    // Cancel with a grace period, then resume, both through the handle and the webhooks.
    app.scope(async || {
        let vatly = laravel::resolve::<Vatly>().await.unwrap();
        vatly.find_subscription(&subscription_id).await.unwrap().unwrap().cancel().await.unwrap();
    })
    .await;
    let canceled = mock.resource(&subscription_id).unwrap();
    assert_eq!(
        post(&app, delivery("subscription.canceled_with_grace_period", "subscription", &canceled, true)).await,
        201
    );
    assert_eq!(count(&app, "SELECT COUNT(*) FROM vatly_subscriptions WHERE ends_at IS NOT NULL").await, 1);
    let resumed = app
        .scope(async || {
            let vatly = laravel::resolve::<Vatly>().await.unwrap();
            let handle = vatly.find_subscription(&subscription_id).await.unwrap().unwrap();
            handle.resume().await.unwrap().record().is_active()
        })
        .await;
    assert!(resumed);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM vatly_subscriptions WHERE ends_at IS NULL").await, 1);

    // A refund keeps its lines, each naming the order line and product it reverses.
    let refund_id = app
        .scope(async || {
            let vatly = laravel::resolve::<Vatly>().await.unwrap();
            vatly.api().orders().create_full_refund(&order_id, &Default::default()).await.unwrap().id
        })
        .await;
    let refund = mock.resource(&refund_id).unwrap();
    assert_eq!(post(&app, delivery("refund.completed", "refund", &refund, true)).await, 201);
    assert_eq!(post(&app, delivery("refund.completed", "refund", &refund, true)).await, 201);
    let order_line_id = order["lines"][0]["id"].as_str().unwrap();
    assert_eq!(count(&app, "SELECT COUNT(*) FROM vatly_refunds").await, 1);
    assert_eq!(count(&app, "SELECT COUNT(*) FROM vatly_refund_lines").await, 1);
    assert_eq!(
        count_with(
            &app,
            "SELECT COUNT(*) FROM vatly_refund_lines WHERE original_order_line_id = ? AND product_type = 'subscription_plan' AND subtotal = -900",
            Some(order_line_id)
        )
        .await,
        1
    );
    assert_eq!(count_with(&app, "SELECT COUNT(*) FROM vatly_refund_lines WHERE product_id = ?", Some(&plan)).await, 1);
}

#[tokio::test]
async fn bad_deliveries_get_the_documented_status() {
    let mock = MockVatly::start().await;
    let app = application(&mock, SECRET);
    app.command("migrate").await.assert_successful();
    let object = json!({"id": "webhook_1"});

    let (body, _) = delivery("webhook.setup", "webhook", &object, true);
    assert_eq!(post(&app, (body.clone(), "t=1,v1=bad".into())).await, 403);
    assert_eq!(post(&app, delivery("webhook.setup", "webhook", &object, false)).await, 403);
    assert_eq!(post(&app, delivery("webhook.setup", "webhook", &object, true)).await, 201);

    let unconfigured = application(&mock, "");
    unconfigured.command("migrate").await.assert_successful();
    assert_eq!(post(&unconfigured, delivery("webhook.setup", "webhook", &object, true)).await, 503);
}
