//! The storage your application implements, and the records Fluent reads and writes through it.
//!
//! Fluent ships no database driver. Implement these traits on your own tables, or use the
//! in-memory versions in [`crate::memory`] for tests. Enforce unique Vatly IDs in storage and
//! binding uniqueness in both directions, and return an error on a storage failure so a webhook
//! delivery can retry. Amounts are integer cents with a separate currency.

use std::sync::Arc;

use async_trait::async_trait;
use jiff::Timestamp;
use vatly_api::types::{CancellationReason, Mandate, Metadata, OrderLine, RefundLine, TaxSummaryItem};

use crate::Result;

/// A locally stored subscription.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionRecord {
    pub vatly_id: String,
    pub customer_id: String,
    pub host_customer_id: Option<String>,
    /// The subscription's name in your app; `default` unless you use several.
    pub kind: String,
    pub plan_id: String,
    pub name: String,
    pub quantity: u32,
    pub testmode: bool,
    /// When access ends: `None` while active, in the future on a grace period, past once ended.
    pub ends_at: Option<Timestamp>,
    pub cancellation_reason: Option<CancellationReason>,
    pub mandate: Option<Mandate>,
}

impl SubscriptionRecord {
    /// Canceled at some point, whether or not it has ended yet.
    pub fn is_cancelled(&self) -> bool {
        self.ends_at.is_some()
    }

    /// Canceled, but paid until a future date.
    pub fn is_on_grace_period(&self) -> bool {
        self.ends_at.is_some_and(|ends_at| ends_at > Timestamp::now())
    }

    /// Not canceled.
    pub fn is_active(&self) -> bool {
        self.ends_at.is_none()
    }

    /// Active or on its grace period: the customer still has access.
    pub fn is_valid(&self) -> bool {
        self.is_active() || self.is_on_grace_period()
    }

    /// Active and not on a grace period; it will renew.
    pub fn is_recurring(&self) -> bool {
        self.is_active()
    }

    /// Canceled and past its end date.
    pub fn is_ended(&self) -> bool {
        self.is_cancelled() && !self.is_on_grace_period()
    }
}

/// A locally stored order.
#[derive(Debug, Clone, PartialEq)]
pub struct OrderRecord {
    pub vatly_id: String,
    pub customer_id: String,
    pub host_customer_id: Option<String>,
    pub status: String,
    pub total: i64,
    pub subtotal: i64,
    pub currency: String,
    pub invoice_number: Option<String>,
    pub payment_method: Option<String>,
    pub cancellation_reason: Option<CancellationReason>,
    pub testmode: bool,
    pub metadata: Option<Metadata>,
    pub tax_summary: Vec<TaxSummaryItem>,
}

impl OrderRecord {
    pub fn is_paid(&self) -> bool {
        self.status == "paid"
    }
}

/// A new subscription from `subscription.started`.
#[derive(Debug, Clone, PartialEq)]
pub struct StoreSubscription {
    pub vatly_id: String,
    pub customer_id: String,
    /// Your customer, when the Vatly customer is bound to one.
    pub host_customer_id: Option<String>,
    pub kind: String,
    pub plan_id: String,
    pub name: String,
    pub quantity: u32,
    pub testmode: bool,
    pub mandate: Option<Mandate>,
}

/// A partial subscription update. `None` leaves the stored value alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateSubscription {
    pub plan_id: Option<String>,
    pub name: Option<String>,
    pub quantity: Option<u32>,
    pub ends_at: Option<Timestamp>,
    /// Clear `ends_at`, as a resume does.
    pub clear_ends_at: bool,
    pub cancellation_reason: Option<CancellationReason>,
    /// Replaces both the method and the masked identifier.
    pub mandate: Option<Mandate>,
}

/// A new order from `order.paid` or `order.payment_failed`.
#[derive(Debug, Clone, PartialEq)]
pub struct StoreOrder {
    pub vatly_id: String,
    pub customer_id: String,
    pub host_customer_id: Option<String>,
    pub status: String,
    pub total: i64,
    pub subtotal: i64,
    pub currency: String,
    pub invoice_number: Option<String>,
    pub payment_method: Option<String>,
    pub testmode: bool,
    pub metadata: Option<Metadata>,
    pub tax_summary: Vec<TaxSummaryItem>,
    /// The order's lines, for a writer that keeps them.
    pub lines: Vec<OrderLine>,
}

/// A partial order update. `None` leaves the stored value alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UpdateOrder {
    pub status: Option<String>,
    pub total: Option<i64>,
    pub subtotal: Option<i64>,
    pub currency: Option<String>,
    pub invoice_number: Option<String>,
    pub payment_method: Option<String>,
    pub metadata: Option<Metadata>,
    pub tax_summary: Option<Vec<TaxSummaryItem>>,
    pub cancellation_reason: Option<CancellationReason>,
}

/// A refund or chargeback, stored when you wire a [`ReversalRepository`].
#[derive(Debug, Clone, PartialEq)]
pub struct ReversalRecord {
    pub vatly_id: String,
    /// `refund` or `chargeback`.
    pub kind: String,
    pub original_order_id: String,
    pub customer_id: String,
    pub status: String,
    pub total: i64,
    pub currency: String,
    pub testmode: bool,
    pub metadata: Option<Metadata>,
    /// A refund's lines, each naming the original order line (`original_order_line_id`) and
    /// its product, so you can tell what a partial refund was for. Empty for a chargeback.
    pub lines: Vec<RefundLine>,
}

/// A received webhook delivery, for the audit log. Personal data in `object` is redacted.
#[derive(Debug, Clone, PartialEq)]
pub struct WebhookCall {
    pub id: String,
    pub resource: String,
    pub event_name: String,
    pub entity_type: String,
    pub entity_id: String,
    pub testmode: bool,
    pub created_at: Timestamp,
    pub object: serde_json::Map<String, serde_json::Value>,
    pub vatly_customer_id: Option<String>,
}

#[async_trait]
pub trait SubscriptionRepository: Send + Sync {
    async fn find_by_vatly_id(&self, vatly_id: &str) -> Result<Option<SubscriptionRecord>>;
    /// Return `None` when the subscription does not belong to your application.
    async fn store(&self, data: StoreSubscription) -> Result<Option<SubscriptionRecord>>;
    async fn update(&self, subscription: &SubscriptionRecord, data: UpdateSubscription) -> Result<SubscriptionRecord>;
}

#[async_trait]
pub trait OrderRepository: Send + Sync {
    async fn find_by_vatly_id(&self, vatly_id: &str) -> Result<Option<OrderRecord>>;
    /// Return `None` when the order does not belong to your application.
    async fn store(&self, data: StoreOrder) -> Result<Option<OrderRecord>>;
    async fn update(&self, order: &OrderRecord, data: UpdateOrder) -> Result<OrderRecord>;
}

/// Refunds and chargebacks. Optional: without it, their events are still dispatched.
#[async_trait]
pub trait ReversalRepository: Send + Sync {
    /// Insert or replace the record with this Vatly ID.
    async fn upsert(&self, reversal: ReversalRecord) -> Result<()>;
}

/// Maps your customer IDs to Vatly customer IDs, in both directions.
#[async_trait]
pub trait CustomerBindingRepository: Send + Sync {
    async fn bind(&self, vatly_customer_id: &str, host_customer_id: &str) -> Result<()>;
    /// Note a Vatly customer that is not bound to a host customer yet.
    async fn record(&self, vatly_customer_id: &str) -> Result<()>;
    async fn host_customer_id_for(&self, vatly_customer_id: &str) -> Result<Option<String>>;
    async fn vatly_customer_id_for(&self, host_customer_id: &str) -> Result<Option<String>>;
}

/// The audit log of received deliveries. It does not deduplicate processing.
#[async_trait]
pub trait WebhookCallRepository: Send + Sync {
    async fn record(&self, call: WebhookCall) -> Result<()>;
}

/// What Fluent tells your application after its own reactions ran.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum FluentEvent {
    /// A verified webhook, typed.
    Webhook(Box<vatly_api::webhooks::Webhook>),
    /// A paid or failed order was stored for the first time.
    OrderCreatedFromWebhook(Box<OrderRecord>),
    /// A started subscription was stored for the first time.
    SubscriptionCreatedFromWebhook(Box<SubscriptionRecord>),
}

/// Delivers [`FluentEvent`]s to your listeners.
#[async_trait]
pub trait EventDispatcher: Send + Sync {
    async fn dispatch(&self, event: FluentEvent) -> Result<()>;
}

/// Dispatches nowhere.
pub struct NullEventDispatcher;

#[async_trait]
impl EventDispatcher for NullEventDispatcher {
    async fn dispatch(&self, _event: FluentEvent) -> Result<()> {
        Ok(())
    }
}

#[async_trait]
impl<F> EventDispatcher for F
where
    F: Fn(FluentEvent) -> Result<()> + Send + Sync,
{
    async fn dispatch(&self, event: FluentEvent) -> Result<()> {
        self(event)
    }
}

/// Shared handles to the storage.
pub type Shared<T> = Arc<T>;
