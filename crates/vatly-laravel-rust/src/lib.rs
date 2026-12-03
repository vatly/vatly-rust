//! [Vatly](https://vatly.com) billing for [Laravel for Rust](https://laravel.com/rust).
//!
//! The Rust counterpart of `vatly/vatly-laravel`. Add [`VatlyServiceProvider`] and the
//! application gets:
//!
//! - a shared [`Vatly`] service (from `vatly-fluent`) built from `VATLY_*` environment variables,
//!   which handlers receive with `Inject<Vatly>`;
//! - migrations for `vatly_customers`, `vatly_subscriptions`, `vatly_orders`,
//!   `vatly_order_lines`, `vatly_refunds`, `vatly_refund_lines`, `vatly_chargebacks` and
//!   `vatly_webhook_calls`, which
//!   run with the application's own;
//! - `POST /webhooks/vatly`, which verifies each delivery's signature, records it, and keeps those
//!   tables in step, outside the CSRF-protected `web` group;
//! - typed application events, [`WebhookReceived`], [`OrderCreated`] and [`SubscriptionCreated`],
//!   for your listeners;
//! - a daily `vatly:prune-webhook-calls` task that keeps `VATLY_WEBHOOK_CALLS_RETENTION_DAYS`;
//! - the [`Billable`] trait, which gives your user or team checkout and subscription methods.
//!
//! ```no_run
//! use std::process::ExitCode;
//! use laravel::prelude::*;
//! use vatly_laravel::VatlyServiceProvider;
//!
//! fn main() -> ExitCode {
//!     Application::configure()
//!         .with_providers(|providers| {
//!             providers.add(VatlyServiceProvider);
//!         })
//!         .run()
//! }
//! ```
//!
//! Pick your database driver with the `database-sqlite`, `database-postgres` or
//! `database-mysql` feature. This crate is alpha: every release may include breaking changes.

#[cfg(not(any(feature = "database-sqlite", feature = "database-postgres", feature = "database-mysql")))]
compile_error!(
    "vatly-laravel-rust stores billing records: enable `database-sqlite`, `database-postgres` or `database-mysql`."
);

mod billable;
mod config;
mod events;
mod provider;
pub mod repositories;
mod webhook;

pub use billable::Billable;
pub use config::VatlyConfig;
pub use events::{OrderCreated, SubscriptionCreated, WebhookReceived};
pub use provider::VatlyServiceProvider;
pub use vatly_fluent::{self as fluent, CustomerProfile, Vatly};
pub use webhook::{WEBHOOK_PATH, handle_webhook};
