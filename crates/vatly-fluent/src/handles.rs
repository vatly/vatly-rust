use vatly_api::types::{
    Chargeback, ListParams, Order, Refund, ScheduledSubscriptionUpdate, Subscription, UpdateSubscription as ApiUpdate,
    UpdateSubscriptionBilling,
};

use crate::storage::{OrderRecord, SubscriptionRecord, UpdateSubscription};
use crate::{Result, Vatly};

/// Changes a subscription through the API and keeps the local record in step.
///
/// Cancellation is the exception: the local end date is set by the confirming webhook, because
/// only Vatly knows when the paid period ends.
#[derive(Clone)]
pub struct SubscriptionHandle {
    vatly: Vatly,
    subscription: SubscriptionRecord,
}

impl SubscriptionHandle {
    pub(crate) fn new(vatly: Vatly, subscription: SubscriptionRecord) -> Self {
        Self { vatly, subscription }
    }

    /// The local record, as of the last change.
    pub fn record(&self) -> &SubscriptionRecord {
        &self.subscription
    }

    pub fn into_record(self) -> SubscriptionRecord {
        self.subscription
    }

    /// Change the plan. Without options the change is scheduled for the next billing cycle,
    /// like the API's default; see [`swap_and_invoice`](Self::swap_and_invoice) and
    /// [`swap_without_charge`](Self::swap_without_charge) for immediate swaps.
    pub async fn swap(self, plan_id: &str, mut options: ApiUpdate) -> Result<Self> {
        options.subscription_plan_id = Some(plan_id.to_owned());
        let response = self.vatly.api().subscriptions().update(&self.subscription.vatly_id, &options).await?;
        self.apply(&response).await
    }

    /// Swap now and charge the prorated difference right away.
    pub async fn swap_and_invoice(self, plan_id: &str) -> Result<Self> {
        let options =
            ApiUpdate { apply_immediately: Some(true), invoice_immediately: Some(true), ..ApiUpdate::default() };
        self.swap(plan_id, options).await
    }

    /// Swap now without a charge; the next renewal bills the new price.
    pub async fn swap_without_charge(self, plan_id: &str) -> Result<Self> {
        let options =
            ApiUpdate { apply_immediately: Some(true), proration_charge: Some(false), ..ApiUpdate::default() };
        self.swap(plan_id, options).await
    }

    /// Change the quantity now.
    pub async fn update_quantity(self, quantity: u32) -> Result<Self> {
        let options = ApiUpdate { quantity: Some(quantity), apply_immediately: Some(true), ..ApiUpdate::default() };
        let response = self.vatly.api().subscriptions().update(&self.subscription.vatly_id, &options).await?;
        self.apply(&response).await
    }

    /// Undo a cancellation during its grace period.
    pub async fn resume(self) -> Result<Self> {
        let response = self.vatly.api().subscriptions().resume(&self.subscription.vatly_id).await?;
        let updated = UpdateSubscription {
            plan_id: Some(response.subscription_plan_id.clone()),
            quantity: Some(response.quantity),
            clear_ends_at: true,
            ..UpdateSubscription::default()
        };
        self.store(updated).await
    }

    /// Cancel at the end of the paid period. The `subscription.canceled_with_grace_period`
    /// webhook then stores the end date.
    pub async fn cancel(&self) -> Result<()> {
        Ok(self.vatly.api().subscriptions().cancel(&self.subscription.vatly_id, false).await?)
    }

    /// Cancel now. The `subscription.canceled_immediately` webhook then stores the end date.
    pub async fn cancel_now(&self) -> Result<()> {
        Ok(self.vatly.api().subscriptions().cancel(&self.subscription.vatly_id, true).await?)
    }

    /// A hosted page where the customer replaces their payment method. Returns its URL.
    pub async fn update_billing_url(&self, redirect_url_success: &str, redirect_url_canceled: &str) -> Result<String> {
        let body = UpdateSubscriptionBilling {
            redirect_url_success: redirect_url_success.into(),
            redirect_url_canceled: redirect_url_canceled.into(),
            billing_address: None,
        };
        Ok(self.vatly.api().subscriptions().billing_update_link(&self.subscription.vatly_id, &body).await?.href)
    }

    /// The subscription as Vatly has it now.
    pub async fn live(&self) -> Result<Subscription> {
        Ok(self.vatly.api().subscriptions().get(&self.subscription.vatly_id).await?)
    }

    /// The change scheduled for the next billing cycle, read live.
    pub async fn scheduled_update(&self) -> Result<Option<ScheduledSubscriptionUpdate>> {
        Ok(self.live().await?.scheduled_update)
    }

    /// Copy the plan, name and quantity Vatly has now into the local record.
    pub async fn sync(self) -> Result<Self> {
        let live = self.live().await?;
        self.apply(&live).await
    }

    async fn apply(self, response: &Subscription) -> Result<Self> {
        self.store(UpdateSubscription {
            plan_id: Some(response.subscription_plan_id.clone()),
            name: Some(response.name.clone()),
            quantity: Some(response.quantity),
            ..UpdateSubscription::default()
        })
        .await
    }

    async fn store(mut self, data: UpdateSubscription) -> Result<Self> {
        self.subscription = self.vatly.wiring().subscriptions.update(&self.subscription, data).await?;
        Ok(self)
    }
}

/// Live reads of a locally stored order: reversals are read from Vatly, not stored as statuses.
#[derive(Clone)]
pub struct OrderHandle {
    vatly: Vatly,
    order: OrderRecord,
}

impl OrderHandle {
    pub(crate) fn new(vatly: Vatly, order: OrderRecord) -> Self {
        Self { vatly, order }
    }

    pub fn record(&self) -> &OrderRecord {
        &self.order
    }

    /// The order as Vatly has it now, with `reversed_subtotal` and `refundable_subtotal`.
    pub async fn live(&self) -> Result<Order> {
        Ok(self.vatly.api().orders().get(&self.order.vatly_id).await?)
    }

    /// The hosted invoice page.
    pub async fn invoice_url(&self) -> Result<String> {
        Ok(self.live().await?.links.customer_invoice.href)
    }

    /// Whether any part of the order was refunded or charged back.
    pub async fn is_reversed(&self) -> Result<bool> {
        Ok(self.live().await?.reversed_subtotal.to_cents() > 0)
    }

    pub async fn refunds(&self) -> Result<Vec<Refund>> {
        Ok(self.vatly.api().orders().list_refunds(&self.order.vatly_id, &ListParams::limit(100)).await?.data)
    }

    pub async fn chargebacks(&self) -> Result<Vec<Chargeback>> {
        Ok(self.vatly.api().orders().list_chargebacks(&self.order.vatly_id, &ListParams::limit(100)).await?.data)
    }
}
