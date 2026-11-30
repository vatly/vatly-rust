# vatly-api

Typed async Rust client for the [Vatly](https://vatly.com) API. Vatly is the European Merchant of Record for AI, software and digital products.

> **Alpha.** Every alpha release may include breaking changes. Lock the version you install.

This is the raw API client, the Rust counterpart of `vatly/vatly-api-php`. For billing flows with local storage use [`vatly-fluent`](https://crates.io/crates/vatly-fluent); in a Laravel for Rust app use [`vatly-laravel-rust`](https://crates.io/crates/vatly-laravel-rust).

```toml
[dependencies]
vatly-api = "*" # pin the alpha you tested with
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

## Usage

```rust
use vatly_api::{Client, types::{CheckoutDiscount, CheckoutProduct, CreateCheckout}};

let vatly = Client::new(std::env::var("VATLY_KEY")?)?;

let mut body = CreateCheckout::new(
    vec![CheckoutProduct::new("subscription_plan_abc123").quantity(1)],
    "https://yourapp.com/success",
    "https://yourapp.com/canceled",
);
body.discounts = Some(vec![CheckoutDiscount::percentage(20).description("Black Friday")]);

let checkout = vatly.checkouts().create(&body).await?;
// Redirect the customer to checkout.links.checkout_url.href.
```

Every endpoint in the [OpenAPI spec](https://docs.vatly.com/openapi.yaml) has a method: `checkouts`, `customers` (with portal sessions and their subscriptions), `one_off_products`, `subscription_plans`, `orders` (with refunds and chargebacks), `refunds`, `chargebacks`, `subscriptions`, `webhook_endpoints`, `webhook_events` and `test_helpers`. Lists return a `Page<T>`; pass `page.next_cursor()` to `ListParams::starting_after` for the next one.

The key's prefix decides the mode: `test_` keys only see test-mode resources.

## Errors

API errors are `Error::Api`, with the status, a typed `ApiErrorKind` (authentication, forbidden, not found, conflict, validation, rate limit), `validation_errors()` for `422`, and `retry_after()` for `429`. A request whose connection could not be made is retried up to five times; one that reached Vatly is not.

## Idempotency

Every `POST`, `PATCH` and `DELETE` sends an `Idempotency-Key`, the same one on each connection retry. To set your own for a logical operation:

```rust
vatly.subscriptions().idempotency_key("cancel-sub_123").cancel("subscription_123", false).await?;
```

Replace the generator with `Client::builder(key).idempotency_keys(|| my_key())`, or turn it off with `.without_idempotency_keys()`.

## Webhooks

```rust
use vatly_api::webhooks::{Event, Webhook};

let webhook = Webhook::parse(raw_body, signature_header, webhook_secret)?;
match webhook.event {
    Event::OrderPaid(order) => { /* order.total.to_cents(), order.lines, order.discounts */ }
    Event::SubscriptionCanceledWithGracePeriod(ending) => { /* ending.ends_at */ }
    Event::Unsupported => { /* a newer event; read webhook.object */ }
    _ => {}
}
```

`parse` checks the `Vatly-Signature` header (HMAC-SHA256 of `"{t}.{body}"`, five minutes of tolerance) against the raw body, so verify the bytes exactly as received. With an empty secret it returns `Error::WebhookSecretNotConfigured`: answer `503` so Vatly retries once the secret is set. Deliveries carry the full resource, so no follow-up API call is needed. `signature_header()` signs a payload for your own tests.

Money is a decimal string with its currency; `Money::to_cents()` converts without floating point.

## License

MIT
