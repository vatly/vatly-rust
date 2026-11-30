//! In-memory storage, for tests and for applications that keep no local billing records.

use std::collections::HashMap;
use std::sync::Mutex;

use async_trait::async_trait;

use crate::Result;
use crate::storage::*;

#[derive(Default)]
pub struct MemorySubscriptions(Mutex<HashMap<String, SubscriptionRecord>>);

impl MemorySubscriptions {
    pub fn all(&self) -> Vec<SubscriptionRecord> {
        self.0.lock().unwrap().values().cloned().collect()
    }
}

#[async_trait]
impl SubscriptionRepository for MemorySubscriptions {
    async fn find_by_vatly_id(&self, vatly_id: &str) -> Result<Option<SubscriptionRecord>> {
        Ok(self.0.lock().unwrap().get(vatly_id).cloned())
    }

    async fn store(&self, data: StoreSubscription) -> Result<Option<SubscriptionRecord>> {
        let record = SubscriptionRecord {
            vatly_id: data.vatly_id,
            customer_id: data.customer_id,
            host_customer_id: data.host_customer_id,
            kind: data.kind,
            plan_id: data.plan_id,
            name: data.name,
            quantity: data.quantity,
            testmode: data.testmode,
            ends_at: None,
            cancellation_reason: None,
            mandate: data.mandate,
        };
        self.0.lock().unwrap().insert(record.vatly_id.clone(), record.clone());
        Ok(Some(record))
    }

    async fn update(&self, subscription: &SubscriptionRecord, data: UpdateSubscription) -> Result<SubscriptionRecord> {
        let mut map = self.0.lock().unwrap();
        let record = map.entry(subscription.vatly_id.clone()).or_insert_with(|| subscription.clone());
        apply_subscription_update(record, data);
        Ok(record.clone())
    }
}

/// Apply a partial update the way Fluent expects: `None` keeps the stored value.
pub fn apply_subscription_update(record: &mut SubscriptionRecord, data: UpdateSubscription) {
    if let Some(plan_id) = data.plan_id {
        record.plan_id = plan_id;
    }
    if let Some(name) = data.name {
        record.name = name;
    }
    if let Some(quantity) = data.quantity {
        record.quantity = quantity;
    }
    if data.clear_ends_at {
        record.ends_at = None;
        record.cancellation_reason = None;
    } else if let Some(ends_at) = data.ends_at {
        record.ends_at = Some(ends_at);
    }
    if let Some(reason) = data.cancellation_reason {
        record.cancellation_reason = Some(reason);
    }
    if let Some(mandate) = data.mandate {
        record.mandate = Some(mandate);
    }
}

/// Apply a partial update the way Fluent expects: `None` keeps the stored value.
pub fn apply_order_update(record: &mut OrderRecord, data: UpdateOrder) {
    if let Some(v) = data.status {
        record.status = v;
    }
    if let Some(v) = data.total {
        record.total = v;
    }
    if let Some(v) = data.subtotal {
        record.subtotal = v;
    }
    if let Some(v) = data.currency {
        record.currency = v;
    }
    if let Some(v) = data.invoice_number {
        record.invoice_number = Some(v);
    }
    if let Some(v) = data.payment_method {
        record.payment_method = Some(v);
    }
    if let Some(v) = data.metadata {
        record.metadata = Some(v);
    }
    if let Some(v) = data.tax_summary {
        record.tax_summary = v;
    }
    if let Some(v) = data.cancellation_reason {
        record.cancellation_reason = Some(v);
    }
}

#[derive(Default)]
pub struct MemoryOrders(Mutex<HashMap<String, OrderRecord>>);

impl MemoryOrders {
    pub fn all(&self) -> Vec<OrderRecord> {
        self.0.lock().unwrap().values().cloned().collect()
    }
}

#[async_trait]
impl OrderRepository for MemoryOrders {
    async fn find_by_vatly_id(&self, vatly_id: &str) -> Result<Option<OrderRecord>> {
        Ok(self.0.lock().unwrap().get(vatly_id).cloned())
    }

    async fn store(&self, data: StoreOrder) -> Result<Option<OrderRecord>> {
        let record = OrderRecord {
            vatly_id: data.vatly_id,
            customer_id: data.customer_id,
            host_customer_id: data.host_customer_id,
            status: data.status,
            total: data.total,
            subtotal: data.subtotal,
            currency: data.currency,
            invoice_number: data.invoice_number,
            payment_method: data.payment_method,
            cancellation_reason: None,
            testmode: data.testmode,
            metadata: data.metadata,
            tax_summary: data.tax_summary,
        };
        self.0.lock().unwrap().insert(record.vatly_id.clone(), record.clone());
        Ok(Some(record))
    }

    async fn update(&self, order: &OrderRecord, data: UpdateOrder) -> Result<OrderRecord> {
        let mut map = self.0.lock().unwrap();
        let record = map.entry(order.vatly_id.clone()).or_insert_with(|| order.clone());
        apply_order_update(record, data);
        Ok(record.clone())
    }
}

#[derive(Default)]
pub struct MemoryReversals(Mutex<HashMap<String, ReversalRecord>>);

impl MemoryReversals {
    pub fn all(&self) -> Vec<ReversalRecord> {
        self.0.lock().unwrap().values().cloned().collect()
    }
}

#[async_trait]
impl ReversalRepository for MemoryReversals {
    async fn upsert(&self, reversal: ReversalRecord) -> Result<()> {
        self.0.lock().unwrap().insert(reversal.vatly_id.clone(), reversal);
        Ok(())
    }
}

#[derive(Default)]
pub struct MemoryCustomerBindings {
    bound: Mutex<HashMap<String, String>>,
    recorded: Mutex<Vec<String>>,
}

impl MemoryCustomerBindings {
    /// Vatly customers seen without a binding.
    pub fn recorded(&self) -> Vec<String> {
        self.recorded.lock().unwrap().clone()
    }
}

#[async_trait]
impl CustomerBindingRepository for MemoryCustomerBindings {
    async fn bind(&self, vatly_customer_id: &str, host_customer_id: &str) -> Result<()> {
        let mut bound = self.bound.lock().unwrap();
        bound.retain(|_, host| host != host_customer_id);
        bound.insert(vatly_customer_id.into(), host_customer_id.into());
        Ok(())
    }

    async fn record(&self, vatly_customer_id: &str) -> Result<()> {
        let mut recorded = self.recorded.lock().unwrap();
        if !recorded.iter().any(|id| id == vatly_customer_id) {
            recorded.push(vatly_customer_id.into());
        }
        Ok(())
    }

    async fn host_customer_id_for(&self, vatly_customer_id: &str) -> Result<Option<String>> {
        Ok(self.bound.lock().unwrap().get(vatly_customer_id).cloned())
    }

    async fn vatly_customer_id_for(&self, host_customer_id: &str) -> Result<Option<String>> {
        Ok(self.bound.lock().unwrap().iter().find(|(_, host)| *host == host_customer_id).map(|(id, _)| id.clone()))
    }
}

#[derive(Default)]
pub struct MemoryWebhookCalls(Mutex<Vec<WebhookCall>>);

impl MemoryWebhookCalls {
    pub fn all(&self) -> Vec<WebhookCall> {
        self.0.lock().unwrap().clone()
    }
}

#[async_trait]
impl WebhookCallRepository for MemoryWebhookCalls {
    async fn record(&self, call: WebhookCall) -> Result<()> {
        self.0.lock().unwrap().push(call);
        Ok(())
    }
}

/// Collects dispatched events, for assertions.
#[derive(Default)]
pub struct MemoryEvents(Mutex<Vec<FluentEvent>>);

impl MemoryEvents {
    pub fn all(&self) -> Vec<FluentEvent> {
        self.0.lock().unwrap().clone()
    }
}

#[async_trait]
impl EventDispatcher for MemoryEvents {
    async fn dispatch(&self, event: FluentEvent) -> Result<()> {
        self.0.lock().unwrap().push(event);
        Ok(())
    }
}
