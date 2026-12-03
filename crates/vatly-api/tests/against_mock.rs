//! The client end to end against the spec-shaped mock API: real HTTP, real JSON.

use std::time::Duration;

use serde_json::json;
use vatly_api::types::*;
use vatly_api::{ApiErrorKind, Client, Error};
use vatly_mock::MockVatly;

const TEST_KEY: &str = "test_mock_key_abcdefghijklmnop";
const LIVE_KEY: &str = "live_mock_key_abcdefghijklmnop";

fn client(mock: &MockVatly, key: &str) -> Client {
    Client::builder(key).api_endpoint(&mock.url).version_string("e2e-suite/1").build().unwrap()
}

#[tokio::test]
async fn requests_carry_auth_agent_and_idempotency_headers() {
    let mock = MockVatly::start().await;
    let vatly = client(&mock, TEST_KEY);

    vatly.customers().create(&CreateCustomer { email: "a@example.test".into(), ..Default::default() }).await.unwrap();
    vatly.customers().list(&ListParams::limit(5)).await.unwrap();
    vatly
        .customers()
        .idempotency_key("my-key-1")
        .create(&CreateCustomer { email: "b@example.test".into(), ..Default::default() })
        .await
        .unwrap();

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    let (post, get, keyed) = (&requests[0], &requests[1], &requests[2]);
    assert_eq!(post.header("authorization"), Some(format!("Bearer {TEST_KEY}").as_str()));
    assert!(post.header("user-agent").unwrap().starts_with("vatly/vatly-api-rust/"));
    assert!(post.header("user-agent").unwrap().ends_with("e2e-suite/1"));
    assert_eq!(post.header("content-type"), Some("application/json"));
    assert_eq!(post.header("idempotency-key").map(str::len), Some(16));
    assert_eq!(post.body, Some(json!({"email": "a@example.test"})));
    assert_eq!(get.method, "GET");
    assert_eq!(get.path, "/v1/customers?limit=5");
    assert_eq!(get.header("idempotency-key"), None);
    assert_eq!(keyed.header("idempotency-key"), Some("my-key-1"));
}

#[tokio::test]
async fn a_discounted_subscription_checkout_becomes_a_paid_order() {
    let mock = MockVatly::start().await;
    let plan_id = mock.add_plan("Pro", 1000, true);
    let vatly = client(&mock, TEST_KEY);

    let customer = vatly
        .customers()
        .create(&CreateCustomer { email: "buyer@example.test".into(), name: Some("Ada".into()), ..Default::default() })
        .await
        .unwrap();
    let mut body = CreateCheckout::new(
        vec![CheckoutProduct::new(&plan_id).quantity(2)],
        "https://app.test/ok",
        "https://app.test/no",
    );
    body.customer_id = Some(customer.id.clone());
    body.discounts = Some(vec![CheckoutDiscount::percentage(20).description("Launch")]);
    let checkout = vatly.checkouts().create(&body).await.unwrap();
    assert_eq!(checkout.status, CheckoutStatus::Created);
    assert!(checkout.testmode);
    assert!(checkout.links.checkout_url.href.contains(&checkout.id));

    let order_id = mock.pay_checkout(&checkout.id, "ignored@example.test").await.unwrap();
    let checkout = vatly.checkouts().get(&checkout.id).await.unwrap();
    assert_eq!((checkout.status, checkout.order_id.as_deref()), (CheckoutStatus::Paid, Some(order_id.as_str())));

    let order = vatly.orders().get(&order_id).await.unwrap();
    assert_eq!(order.status, OrderStatus::Paid);
    // 2 × €10.00 = €20.00, 20% off = €16.00, 21% VAT = €3.36.
    assert_eq!(order.subtotal.to_cents(), 1600);
    assert_eq!(order.total.to_cents(), 1936);
    assert_eq!(order.discounts.len(), 1);
    assert_eq!(order.discounts[0].amount, Money::eur("4.00"));
    assert_eq!(order.discounts[0].description.as_deref(), Some("Launch"));
    assert_eq!(order.customer_details.email.as_deref(), Some("buyer@example.test"));
    let subscription_id = order.lines[0].related_resources.as_ref().unwrap().subscription_id.clone().unwrap();

    let subscriptions = vatly.customers().list_subscriptions(&customer.id, &ListParams::default()).await.unwrap();
    assert_eq!(subscriptions.data.len(), 1);
    assert_eq!(subscriptions.data[0].id, subscription_id);
    assert_eq!(subscriptions.data[0].mandate.as_ref().unwrap().method, MandateMethod::Card);
}

#[tokio::test]
async fn subscriptions_cancel_with_a_grace_period_and_resume() {
    let mock = MockVatly::start().await;
    let plan_id = mock.add_plan("Starter", 500, true);
    let pro_id = mock.add_plan("Pro", 2500, true);
    let vatly = client(&mock, TEST_KEY);
    let checkout = vatly
        .checkouts()
        .create(&CreateCheckout::new(vec![CheckoutProduct::new(&plan_id)], "https://a.test/s", "https://a.test/c"))
        .await
        .unwrap();
    let order = vatly.orders().get(&mock.pay_checkout(&checkout.id, "c@example.test").await.unwrap()).await.unwrap();
    let id = order.lines[0].related_resources.clone().unwrap().subscription_id.unwrap();

    vatly.subscriptions().cancel(&id, false).await.unwrap();
    assert!(mock.requests().last().unwrap().path.ends_with("?immediately=false"));
    assert_eq!(vatly.subscriptions().get(&id).await.unwrap().status, SubscriptionStatus::OnGracePeriod);

    let resumed = vatly.subscriptions().resume(&id).await.unwrap();
    assert_eq!((resumed.status, resumed.cancellation_reason), (SubscriptionStatus::Active, None));
    let again = vatly.subscriptions().resume(&id).await.unwrap_err();
    assert!(again.is(ApiErrorKind::Validation));

    let scheduled = vatly
        .subscriptions()
        .update(&id, &UpdateSubscription { subscription_plan_id: Some(pro_id.clone()), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(scheduled.subscription_plan_id, plan_id);
    assert_eq!(scheduled.scheduled_update.unwrap().subscription_plan_id, pro_id);

    let swapped = vatly
        .subscriptions()
        .update(
            &id,
            &UpdateSubscription {
                subscription_plan_id: Some(pro_id.clone()),
                apply_immediately: Some(true),
                quantity: Some(3),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        (swapped.subscription_plan_id.as_str(), swapped.quantity, swapped.scheduled_update),
        (pro_id.as_str(), 3, None)
    );

    let link = vatly
        .subscriptions()
        .billing_update_link(
            &id,
            &UpdateSubscriptionBilling {
                redirect_url_success: "https://a.test/s".into(),
                redirect_url_canceled: "https://a.test/c".into(),
                billing_address: None,
            },
        )
        .await
        .unwrap();
    assert!(link.href.contains(&id));

    let refund = vatly.orders().create_full_refund(&order.id, &CreateFullRefund::default()).await.unwrap();
    assert_eq!((refund.status, refund.subtotal.to_cents()), (RefundStatus::Refunded, -500));
    let (refund_line, order_line) = (&refund.lines[0], &order.lines[0]);
    assert_eq!(refund_line.original_order_line_id.as_deref(), Some(order_line.id.as_str()));
    assert_eq!(
        (&refund_line.product_type, &refund_line.product_id),
        (&order_line.product_type, &order_line.product_id)
    );
    assert_eq!(vatly.orders().get(&order.id).await.unwrap().refundable_subtotal.to_cents(), 0);
}

#[tokio::test]
async fn pages_follow_their_cursor() {
    let mock = MockVatly::start().await;
    for name in ["A", "B", "C"] {
        mock.add_plan(name, 100, true);
    }
    mock.add_plan("Live only", 100, false);
    let vatly = client(&mock, TEST_KEY);

    let first = vatly
        .subscription_plans()
        .list(&CatalogueListParams { page: ListParams::limit(2), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(first.data.len(), 2);
    let cursor = first.next_cursor().unwrap().to_owned();
    let second = vatly
        .subscription_plans()
        .list(&CatalogueListParams { page: ListParams::limit(2).starting_after(cursor), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(second.data.len(), 1);
    assert_eq!(second.next_cursor(), None);
    let mut names: Vec<_> = first.data.iter().chain(&second.data).map(|p| p.name.clone()).collect();
    names.sort();
    assert_eq!(names, ["A", "B", "C"]);
}

#[tokio::test]
async fn error_responses_become_typed_errors() {
    let mock = MockVatly::start().await;
    let test_plan = mock.add_plan("Test plan", 100, true);
    let vatly = client(&mock, TEST_KEY);

    let err = vatly
        .checkouts()
        .create(&CreateCheckout::new(
            vec![CheckoutProduct::new("subscription_plan_nope")],
            "https://a.test",
            "https://a.test",
        ))
        .await
        .unwrap_err();
    assert_eq!((err.kind(), err.status()), (Some(ApiErrorKind::Validation), Some(422)));
    assert_eq!(err.validation_errors().unwrap()["products.0.id"], ["The selected product is invalid."]);

    let mut two = CreateCheckout::new(vec![CheckoutProduct::new(&test_plan)], "https://a.test", "https://a.test");
    two.discounts = Some(vec![CheckoutDiscount::percentage(10), CheckoutDiscount::percentage(5)]);
    assert!(vatly.checkouts().create(&two).await.unwrap_err().validation_errors().unwrap().contains_key("discounts"));

    // A live key does not see test-mode resources.
    let live = client(&mock, LIVE_KEY);
    assert!(live.subscription_plans().get(&test_plan).await.unwrap_err().is(ApiErrorKind::NotFound));

    mock.fail_next(429, json!({"message": "Slow down."}), Some(7));
    let err = vatly.orders().list(&ListParams::default()).await.unwrap_err();
    assert_eq!(
        (err.kind(), err.retry_after(), err.to_string()),
        (Some(ApiErrorKind::RateLimit), Some(7), "Slow down.".into())
    );

    mock.fail_next(503, json!({}), None);
    let err = vatly.orders().list(&ListParams::default()).await.unwrap_err();
    assert_eq!(err.to_string(), "The Vatly API responded with HTTP status 503.");

    // A 503 is answered before processing: retry the same request and key after Retry-After.
    mock.fail_next(503, json!({"message": "Try again shortly.", "code": "service_unavailable"}), Some(30));
    let err =
        vatly.customers().create(&CreateCustomer { email: "a@b.test".into(), ..Default::default() }).await.unwrap_err();
    assert_eq!(
        (err.kind(), err.code(), err.retry_after(), err.is_retryable()),
        (Some(ApiErrorKind::ServiceUnavailable), Some("service_unavailable"), Some(30), true)
    );
    mock.fail_next(409, json!({"message": "In progress.", "details": {"idempotency_outcome": "in_progress"}}), Some(2));
    assert!(vatly.orders().list(&ListParams::default()).await.unwrap_err().is_retryable());
    mock.fail_next(409, json!({"message": "Unknown.", "details": {"idempotency_outcome": "unknown"}}), None);
    assert!(!vatly.orders().list(&ListParams::default()).await.unwrap_err().is_retryable());
    mock.fail_next(500, json!({"message": "Oops.", "code": "something_new"}), None);
    let err = vatly.orders().list(&ListParams::default()).await.unwrap_err();
    assert_eq!((err.code(), err.is_retryable()), (Some("something_new"), false));

    mock.fail_next(200, json!({"error": {"message": "Embedded failure"}}), None);
    assert_eq!(vatly.orders().list(&ListParams::default()).await.unwrap_err().to_string(), "Embedded failure");

    mock.fail_next(200, json!({"unexpected": true}), None);
    assert!(matches!(vatly.orders().get("order_1").await.unwrap_err(), Error::Decode { status: 200, .. }));

    assert!(matches!(vatly.orders().get("").await.unwrap_err(), Error::Config(_)));
}

#[tokio::test]
async fn an_idempotency_key_replays_the_first_response_and_rejects_another_body() {
    let mock = MockVatly::start().await;
    let vatly = client(&mock, TEST_KEY);
    let body = CreateCustomer { email: "once@example.test".into(), ..Default::default() };

    let first = vatly.customers().idempotency_key("k-1").create(&body).await.unwrap();
    let replay = vatly.customers().idempotency_key("k-1").create(&body).await.unwrap();
    assert_eq!(first, replay);
    assert_eq!(vatly.customers().list(&ListParams::default()).await.unwrap().count, 1);

    let other = CreateCustomer { email: "twice@example.test".into(), ..Default::default() };
    assert!(vatly.customers().idempotency_key("k-1").create(&other).await.unwrap_err().is(ApiErrorKind::Conflict));
}

#[tokio::test]
async fn an_unreachable_api_is_retried_then_reported() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let vatly =
        Client::builder(TEST_KEY).api_endpoint(url).connect_retries(2, Duration::from_millis(20)).build().unwrap();

    let started = std::time::Instant::now();
    let err = vatly.orders().list(&ListParams::default()).await.unwrap_err();
    assert!(matches!(err, Error::Transport(_)), "{err:?}");
    // Two retries wait 20 ms and 40 ms.
    assert!(started.elapsed() >= Duration::from_millis(60));
}
