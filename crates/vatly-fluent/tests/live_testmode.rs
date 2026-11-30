//! Against the real Vatly API in test mode. Runs only when `VATLY_TEST_API_KEY` holds a `test_`
//! key: `VATLY_TEST_API_KEY=test_... cargo test -p vatly-fluent --test live_testmode -- --nocapture`.

use vatly_api::types::*;
use vatly_fluent::{CustomerProfile, Vatly};

fn vatly() -> Option<Vatly> {
    let key = std::env::var("VATLY_TEST_API_KEY").ok().filter(|key| key.starts_with("test_"))?;
    Some(Vatly::api_only(key).unwrap())
}

#[tokio::test]
async fn a_discounted_subscription_checkout_in_test_mode() {
    let Some(vatly) = vatly() else {
        eprintln!("VATLY_TEST_API_KEY is not set; skipping the live test-mode run");
        return;
    };
    let api = vatly.api();

    let plans = api
        .subscription_plans()
        .list(&CatalogueListParams { page: ListParams::limit(10), ..Default::default() })
        .await
        .unwrap();
    let plan = plans.data.iter().find(|p| p.status == ProductStatus::Active).expect("an active test-mode plan");
    assert!(plan.testmode);

    // Creating a customer with an existing email returns that customer.
    let profile = CustomerProfile::new("rust-sdk-e2e@example.com", Some("Rust SDK E2E"));
    let customer = vatly.customers().create_unattributed(&profile).await.unwrap();
    let again = vatly.customers().create_unattributed(&profile).await.unwrap();
    assert_eq!(customer.id, again.id);
    let found = vatly.customers().find_one_by_email("rust-sdk-e2e@example.com").await.unwrap().unwrap();
    assert_eq!(found.id, customer.id);

    let checkout = vatly
        .subscription_builder(CustomerProfile::vatly_id(&customer.id))
        .to_plan(&plan.id)
        .with_percentage_discount(20, Some("Rust SDK e2e"))
        .with_redirect_url_success("https://example.com/success")
        .with_redirect_url_canceled("https://example.com/canceled")
        .with_metadata("source", "vatly-rust e2e")
        .create()
        .await
        .unwrap();
    assert_eq!(checkout.status, CheckoutStatus::Created);
    assert!(checkout.testmode);
    assert!(checkout.links.checkout_url.href.starts_with("https://"));
    let fetched = api.checkouts().get(&checkout.id).await.unwrap();
    assert_eq!(fetched.customer_id.as_deref(), Some(customer.id.as_str()));
    eprintln!("checkout {} -> {}", checkout.id, checkout.links.checkout_url.href);

    // Two discounts are refused with a typed validation error.
    let mut two =
        CreateCheckout::new(vec![CheckoutProduct::new(&plan.id)], "https://example.com/s", "https://example.com/c");
    two.discounts = Some(vec![CheckoutDiscount::percentage(10), CheckoutDiscount::percentage(5)]);
    let err = api.checkouts().create(&two).await.unwrap_err();
    assert!(err.is(vatly_api::ApiErrorKind::Validation), "{err:?}");
    eprintln!("two discounts: {err} {:?}", err.validation_errors());

    // Every list endpoint decodes real data.
    let orders = api.orders().list(&ListParams::limit(25)).await.unwrap();
    let subscriptions = api.subscriptions().list(&ListParams::limit(25)).await.unwrap();
    let refunds = api.refunds().list(&ListParams::limit(25)).await.unwrap();
    let chargebacks = api.chargebacks().list(&ListParams::limit(25)).await.unwrap();
    let products = api.one_off_products().list(&CatalogueListParams::default()).await.unwrap();
    let endpoints = api.webhook_endpoints().list(&ListParams::default()).await.unwrap();
    let checkouts = api.checkouts().list(&ListParams::limit(25)).await.unwrap();
    eprintln!(
        "decoded {} orders, {} subscriptions, {} refunds, {} chargebacks, {} products, {} endpoints, {} checkouts",
        orders.count,
        subscriptions.count,
        refunds.count,
        chargebacks.count,
        products.count,
        endpoints.count,
        checkouts.count
    );
    if let Some(order) = orders.data.first() {
        let one = api.orders().get(&order.id).await.unwrap();
        assert_eq!(one.id, order.id);
    }

    let missing = api.orders().get("order_doesnotexist").await.unwrap_err();
    assert!(missing.is(vatly_api::ApiErrorKind::NotFound), "{missing:?}");
}
