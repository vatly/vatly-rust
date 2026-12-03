# vatly-laravel-rust

[Vatly](https://vatly.com) billing for [Laravel for Rust](https://laravel.com/rust) (`laravel-rust`). Vatly is the European Merchant of Record for AI, software and digital products.

> **Alpha.** Every alpha release may include breaking changes. Lock the version you install.

The Rust counterpart of `vatly/vatly-laravel`, built on [`vatly-fluent`](https://crates.io/crates/vatly-fluent). Imported as `vatly_laravel`.

## Install

```toml
[dependencies]
laravel = { package = "laravel-rust", version = "0.1", features = ["database-sqlite"] }
vatly-laravel-rust = { version = "=0.1.0-alpha.2", features = ["database-sqlite"] }
```

Name the exact alpha: Cargo never picks a pre-release for `"*"` or `"0.1"`, and `=` keeps a later, possibly breaking alpha out. Use the same database feature as `laravel-rust`: `database-sqlite`, `database-postgres` or `database-mysql`.

```rust
use vatly_laravel::VatlyServiceProvider;

Application::configure()
    .with_providers(|providers| {
        providers.add(VatlyServiceProvider);
    })
    // ...
    .run()
```

```sh
VATLY_KEY=test_...            # test_ or live_; the prefix decides the mode
VATLY_WEBHOOK_SECRET=...      # webhooks answer 503 until it is set
VATLY_REDIRECT_URL_SUCCESS=https://yourapp.com/billing/return   # optional defaults
VATLY_REDIRECT_URL_CANCELED=https://yourapp.com/billing/canceled
VATLY_WEBHOOK_CALLS_RETENTION_DAYS=30                            # 0 keeps every delivery
VATLY_API_URL=https://api.vatly.com
```

Then run `migrate`: the package's migrations run with yours. In your Vatly dashboard, point a webhook endpoint at `https://yourapp.com/webhooks/vatly`.

## What the provider adds

- **`Vatly` service.** Handlers take `Inject<Vatly>`, or call `laravel::resolve::<Vatly>()`.
- **Tables.** `vatly_customers`, `vatly_subscriptions`, `vatly_orders`, `vatly_order_lines`, `vatly_refunds`, `vatly_refund_lines`, `vatly_chargebacks` and `vatly_webhook_calls`. Each refund line names the order line it reverses (`original_order_line_id`) and that line's `product_type` and `product_id`, so you can tell which product a partial refund was for.
- **`POST /webhooks/vatly`.** Outside the CSRF-protected `web` group. It answers `201` when handled, `503` when the key or secret is missing, `403` for a bad signature or the other mode's delivery, and `500` when storage fails, so Vatly retries. To mount it elsewhere, set `register_routes = false` on `VatlyConfig` and route `vatly_laravel::handle_webhook`.
- **Events.** `WebhookReceived`, `OrderCreated` and `SubscriptionCreated`, dispatched after the tables are updated:

  ```rust
  .with_events(|events, _| {
      events.listen(async |event: Event<vatly_laravel::OrderCreated>| { /* send a receipt */ });
  })
  ```

- **Pruning.** A daily `vatly:prune-webhook-calls` scheduled task.

## Billable

```rust
use vatly_laravel::Billable;

impl Billable for User {
    fn billable_id(&self) -> String { self.id.to_string() }
    fn billable_email(&self) -> Option<String> { Some(self.email.clone()) }
}

let checkout = user.new_subscription("subscription_plan_abc").await?
    .with_percentage_discount(20, Some("Launch"))
    .create().await?;
user.subscribed(None).await?;            // a valid subscription?
user.subscription().await?;              // a handle to swap, cancel or resume it
user.billing_portal_url(None).await?;    // the Vatly customer portal
```

## License

MIT
