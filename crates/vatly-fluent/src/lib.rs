//! Fluent billing flows on [Vatly](https://vatly.com), the European Merchant of Record for AI,
//! software and digital products.
//!
//! This is the Rust counterpart of `vatly/vatly-fluent-php`. It builds on `vatly-api` and keeps
//! your framework and your database: you implement the storage traits in [`storage`], hand them
//! to [`Wiring`], and Fluent creates checkouts, changes subscriptions, binds Vatly customers to
//! your own users, and syncs orders and subscriptions from verified webhooks. In a Laravel for
//! Rust application, `vatly-laravel-rust` does this wiring for you.
//!
//! ```no_run
//! # async fn example() -> Result<(), vatly_fluent::Error> {
//! use vatly_fluent::{CustomerProfile, Vatly};
//!
//! let vatly = Vatly::api_only("test_your_api_key_here_123456")?;
//! let checkout = vatly
//!     .subscription_builder(CustomerProfile::vatly_id("customer_abc"))
//!     .to_plan("subscription_plan_abc")
//!     .with_percentage_discount(20, Some("Launch"))
//!     .with_redirect_url_success("https://app.example.com/billing/return")
//!     .with_redirect_url_canceled("https://app.example.com/billing/canceled")
//!     .create()
//!     .await?;
//! println!("{}", checkout.links.checkout_url.href);
//! # Ok(()) }
//! ```
//!
//! Confirm payment with webhooks, not the return page. This crate is alpha: every release may
//! include breaking changes.

mod builders;
mod customers;
mod error;
mod handles;
pub mod memory;
pub mod storage;
mod vatly;
pub mod webhooks;

pub use builders::{CheckoutBuilder, SubscriptionBuilder};
pub use customers::{CustomerProfile, CustomerService};
pub use error::{Error, Result};
pub use handles::{OrderHandle, SubscriptionHandle};
pub use vatly::{Config, Vatly, Wiring};
pub use vatly_api as api;
