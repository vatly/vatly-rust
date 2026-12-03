# vatly-fluent

Fluent billing flows for Rust on [Vatly](https://vatly.com), the European Merchant of Record for AI, software and digital products.

> **Alpha.** Every alpha release may include breaking changes. Lock the version you install.

The Rust counterpart of `vatly/vatly-fluent-php`. It builds on [`vatly-api`](https://crates.io/crates/vatly-api) and keeps your framework and database: create hosted checkouts, change subscriptions, bind Vatly customers to your users, and sync orders and subscriptions through verified webhooks. In a Laravel for Rust app, use [`vatly-laravel-rust`](https://crates.io/crates/vatly-laravel-rust), which wires this for you.

```toml
[dependencies]
vatly-fluent = "=0.1.0-alpha.2"
```

Name the exact alpha: Cargo never picks a pre-release for `"*"` or `"0.1"`, and `=` keeps a later, possibly breaking alpha out.

## Start a subscription checkout

```rust
use vatly_fluent::{CustomerProfile, Vatly};

let vatly = Vatly::api_only(api_key)?;
let checkout = vatly
    .subscription_builder(CustomerProfile::vatly_id(customer_id))
    .to_plan(plan_id)
    .with_trial_days(14)?
    .with_percentage_discount(20, Some("Launch"))
    .with_redirect_url_success("https://app.example.com/billing/return")
    .with_redirect_url_canceled("https://app.example.com/billing/canceled")
    .create()
    .await?;
// Redirect to checkout.links.checkout_url.href; confirm payment with webhooks.
```

## Wire your storage

Implement the traits in `vatly_fluent::storage` on your tables and hand them to `Wiring`. Anything you leave out stays in memory:

```rust
use std::sync::Arc;
use vatly_fluent::{Config, Vatly, Wiring};

let mut config = Config::new(api_key);
config.webhook_secret = Some(webhook_secret);
let vatly = Vatly::new(
    Wiring::new(config)
        .subscriptions(Arc::new(MySubscriptions))
        .orders(Arc::new(MyOrders))
        .customer_bindings(Arc::new(MyBindings))
        .webhook_calls(Arc::new(MyWebhookLog))
        .events(Arc::new(MyListeners)),
)?;
```

| Trait | Your implementation does |
| --- | --- |
| `CustomerBindingRepository` | Maps your customer IDs to Vatly customer IDs both ways, and notes unbound ones. |
| `SubscriptionRepository`, `OrderRepository` | Finds by Vatly ID, stores, and applies partial updates (`None` keeps the value). |
| `ReversalRepository` | Optional: stores refunds and chargebacks. A refund's `ReversalRecord::lines` name the order line and product each line reverses. |
| `WebhookCallRepository` | The delivery audit log, with personal data redacted. |
| `EventDispatcher` | Receives typed webhooks and created-record events after the built-in reactions. |

Enforce unique Vatly IDs and binding uniqueness in storage, and return an error on a storage failure so the delivery retries.

## Webhooks

```rust
match vatly.webhook_processor().handle(&body, signature).await {
    Ok(_) => 201,
    Err(vatly_fluent::Error::WebhookSecretNotConfigured) => 503,
    Err(vatly_fluent::Error::InvalidWebhookSignature | vatly_fluent::Error::WebhookModeMismatch { .. }) => 403,
    Err(_) => 500,
}
```

The processor verifies the signature, refuses the other mode's deliveries, records the call, stores orders, subscriptions and reversals, then dispatches. Redelivery is safe. The [module docs](https://docs.rs/vatly-fluent/latest/vatly_fluent/webhooks/) list each event's reaction.

## Change a subscription

```rust
let handle = vatly.find_subscription(&id).await?.unwrap();
let handle = handle.swap_without_charge("subscription_plan_pro").await?; // or swap_and_invoice, swap
handle.cancel().await?;          // the webhook stores the end date
let url = handle.update_billing_url(success, canceled).await?;
```

## License

MIT
