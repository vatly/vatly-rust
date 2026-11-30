//! Run the Vatly mock on its own, for a sample application.
//!
//! `VATLY_MOCK_PORT` (default 8787) picks the port. `VATLY_MOCK_WEBHOOK_URL` and
//! `VATLY_MOCK_WEBHOOK_SECRET` enable signed webhooks. It seeds two test-mode subscription plans
//! and a one-off product.

#[tokio::main]
async fn main() {
    let port: u16 = std::env::var("VATLY_MOCK_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8787);
    let mock = vatly_mock::MockVatly::start_on(([127, 0, 0, 1], port).into()).await;
    if let (Ok(url), Ok(secret)) = (std::env::var("VATLY_MOCK_WEBHOOK_URL"), std::env::var("VATLY_MOCK_WEBHOOK_SECRET"))
    {
        println!("Delivering webhooks to {url}");
        mock.webhooks_to(url, secret);
    }
    for (name, cents) in [("Starter", 1000), ("Pro", 2500)] {
        println!("Plan {name}: {}", mock.add_plan(name, cents, true));
    }
    println!("Product: {}", mock.add_product("Rust for Billing (ebook)", 1900, true));
    println!("Vatly mock listening on {}", mock.url);
    tokio::signal::ctrl_c().await.ok();
}
