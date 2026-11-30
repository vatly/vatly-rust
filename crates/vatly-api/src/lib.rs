//! Typed async client for the [Vatly](https://vatly.com) API.
//!
//! Vatly is the European Merchant of Record for AI, software and digital products. This crate is
//! the raw API client, the Rust counterpart of `vatly/vatly-api-php`. For billing flows with local
//! storage, use `vatly-fluent`; in a Laravel for Rust application, use `vatly-laravel-rust`.
//!
//! ```no_run
//! # async fn example() -> Result<(), vatly_api::Error> {
//! use vatly_api::{Client, types::{CreateCheckout, CheckoutProduct}};
//!
//! let vatly = Client::new("test_your_api_key_here_123456")?;
//! let checkout = vatly
//!     .checkouts()
//!     .create(&CreateCheckout::new(
//!         vec![CheckoutProduct::new("subscription_plan_abc123")],
//!         "https://app.example.com/success",
//!         "https://app.example.com/canceled",
//!     ))
//!     .await?;
//! println!("{}", checkout.links.checkout_url.href);
//! # Ok(()) }
//! ```
//!
//! The complete schema of every request and response is the
//! [OpenAPI spec](https://docs.vatly.com/openapi.yaml). This crate is alpha: every release may
//! include breaking changes.

mod client;
pub mod endpoints;
mod error;
pub mod types;
pub mod webhooks;

pub use client::{Client, ClientBuilder, IdempotencyKeyGenerator, RequestOptions};
pub use error::{ApiError, ApiErrorKind, Error, Result};
pub use types::Money;
