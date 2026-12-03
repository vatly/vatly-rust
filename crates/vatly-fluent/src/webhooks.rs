//! Verify webhooks, record them, and apply them to your storage.
//!
//! [`WebhookProcessor::handle`] takes the raw body and the `Vatly-Signature` header. It checks the
//! signature, refuses a delivery for the other mode, records the delivery with personal data
//! redacted, runs the built-in reactions below, and dispatches the typed webhook to your
//! [`EventDispatcher`](crate::storage::EventDispatcher). Answer by its result:
//!
//! | Result | Answer |
//! | --- | --- |
//! | `Ok` | `2xx` |
//! | [`Error::WebhookSecretNotConfigured`] | `503`, so Vatly retries once the secret is set |
//! | [`Error::InvalidWebhookSignature`], [`Error::WebhookModeMismatch`] | `403` |
//! | any other error, such as storage | `5xx`, so Vatly retries |
//!
//! Built-in reactions:
//!
//! | Event | Storage |
//! | --- | --- |
//! | `order.paid`, `order.payment_failed` | store a new order, or update the existing one |
//! | `order.canceled` | update an existing order's status and reason |
//! | `subscription.started` | store a new subscription, or update the existing one |
//! | `subscription.updated`, `subscription.billing_updated` | update an existing subscription |
//! | `subscription.resumed` | clear an existing subscription's end date |
//! | `subscription.canceled_*`, `subscription.cancellation_grace_period_completed` | set the end date and reason |
//! | `refund.*`, `order.chargeback_*` | upsert, only when a reversal repository is wired |
//!
//! Redelivery is safe: every reaction looks up by Vatly ID first.

use vatly_api::types::{Chargeback, Order, Refund, Subscription};
use vatly_api::webhooks::{Event, SubscriptionEnding, Webhook};

use crate::storage::*;
use crate::{Error, Result, Wiring};

/// Fields with a customer's personal data, replaced by `[redacted]` in the audit log.
pub const PERSONAL_FIELDS: &[&str] = &["customerDetails", "billingAddress", "shippingAddress", "mandate"];
pub const REDACTED: &str = "[redacted]";

/// Redact personal data from a delivery's object, keeping its keys and nesting.
pub fn redact(mut object: serde_json::Map<String, serde_json::Value>) -> serde_json::Map<String, serde_json::Value> {
    fn redact_value(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::String(text) => *text = REDACTED.to_owned(),
            serde_json::Value::Array(items) => items.iter_mut().for_each(redact_value),
            serde_json::Value::Object(map) => map.values_mut().for_each(redact_value),
            _ => {}
        }
    }
    for field in PERSONAL_FIELDS {
        if let Some(value) = object.get_mut(*field) {
            redact_value(value);
        }
    }
    object
}

/// Verifies, records and applies webhook deliveries.
#[derive(Clone)]
pub struct WebhookProcessor {
    wiring: Wiring,
}

impl WebhookProcessor {
    pub(crate) fn new(wiring: Wiring) -> Self {
        Self { wiring }
    }

    /// Handle one delivery. Returns the verified, typed webhook.
    pub async fn handle(&self, payload: &[u8], signature: &str) -> Result<Webhook> {
        let secret = self.wiring.config.webhook_secret.as_deref().unwrap_or_default();
        if secret.trim().is_empty() {
            return Err(Error::WebhookSecretNotConfigured);
        }
        if signature.is_empty() {
            return Err(Error::InvalidWebhookSignature);
        }
        let webhook = Webhook::parse(payload, signature, secret).map_err(|_| Error::InvalidWebhookSignature)?;
        if webhook.testmode != self.wiring.config.is_testmode() {
            return Err(Error::WebhookModeMismatch { testmode: webhook.testmode });
        }

        self.wiring
            .webhook_calls
            .record(WebhookCall {
                id: webhook.id.clone(),
                resource: webhook.resource.clone(),
                event_name: webhook.event_name.clone(),
                entity_type: webhook.entity_type.clone(),
                entity_id: webhook.entity_id.clone(),
                testmode: webhook.testmode,
                created_at: webhook.created_at,
                object: redact(webhook.object.clone()),
                vatly_customer_id: webhook.customer_id().map(str::to_owned),
            })
            .await?;

        self.react(&webhook.event).await?;
        self.wiring.events.dispatch(FluentEvent::Webhook(Box::new(webhook.clone()))).await?;
        Ok(webhook)
    }

    async fn react(&self, event: &Event) -> Result<()> {
        match event {
            Event::OrderPaid(order) | Event::OrderPaymentFailed(order) => self.store_order(order).await,
            Event::OrderCanceled(canceled) => {
                if let Some(order) = self.wiring.orders.find_by_vatly_id(&canceled.order_id).await? {
                    let data = UpdateOrder {
                        status: Some(canceled.status.to_string()),
                        cancellation_reason: canceled.cancellation_reason.clone(),
                        ..UpdateOrder::default()
                    };
                    self.wiring.orders.update(&order, data).await?;
                }
                Ok(())
            }
            Event::SubscriptionStarted(subscription) => self.store_subscription(subscription).await,
            Event::SubscriptionUpdated(subscription) => {
                self.update_subscription(
                    &subscription.id,
                    UpdateSubscription {
                        plan_id: Some(subscription.subscription_plan_id.clone()),
                        name: Some(subscription.name.clone()),
                        quantity: Some(subscription.quantity),
                        ..UpdateSubscription::default()
                    },
                )
                .await
            }
            Event::SubscriptionBillingUpdated(subscription) => {
                self.update_subscription(
                    &subscription.id,
                    UpdateSubscription {
                        plan_id: Some(subscription.subscription_plan_id.clone()),
                        name: Some(subscription.name.clone()),
                        quantity: Some(subscription.quantity),
                        mandate: subscription.mandate.clone(),
                        ..UpdateSubscription::default()
                    },
                )
                .await
            }
            Event::SubscriptionResumed(resumed) => {
                self.update_subscription(
                    &resumed.subscription_id,
                    UpdateSubscription { clear_ends_at: true, ..UpdateSubscription::default() },
                )
                .await
            }
            Event::SubscriptionCanceledImmediately(ending)
            | Event::SubscriptionCanceledWithGracePeriod(ending)
            | Event::SubscriptionCanceledForNonpayment(ending) => self.end_subscription(ending, true).await,
            Event::SubscriptionCancellationGracePeriodCompleted(ending) => self.end_subscription(ending, false).await,
            Event::RefundCompleted(refund) | Event::RefundFailed(refund) | Event::RefundCanceled(refund) => {
                self.store_refund(refund).await
            }
            Event::OrderChargebackReceived(chargeback) | Event::OrderChargebackReversed(chargeback) => {
                self.store_chargeback(chargeback).await
            }
            _ => Ok(()),
        }
    }

    async fn host_customer_for(&self, vatly_customer_id: &str) -> Result<Option<String>> {
        if vatly_customer_id.is_empty() {
            return Ok(None);
        }
        let bindings = &self.wiring.customer_bindings;
        let host = bindings.host_customer_id_for(vatly_customer_id).await?;
        bindings.record(vatly_customer_id).await?;
        Ok(host)
    }

    async fn store_order(&self, order: &Order) -> Result<()> {
        let orders = &self.wiring.orders;
        if let Some(existing) = orders.find_by_vatly_id(&order.id).await? {
            let data = UpdateOrder {
                status: Some(order.status.to_string()),
                total: Some(order.total.to_cents()),
                subtotal: Some(order.subtotal.to_cents()),
                currency: Some(order.total.currency.clone()),
                invoice_number: order.invoice_number.clone(),
                payment_method: order.payment_method.clone(),
                metadata: order.metadata.clone(),
                tax_summary: Some(order.tax_summary.clone()),
                cancellation_reason: None,
            };
            orders.update(&existing, data).await?;
            return Ok(());
        }
        let customer_id = order.customer_id.clone().unwrap_or_default();
        let stored = orders
            .store(StoreOrder {
                vatly_id: order.id.clone(),
                host_customer_id: self.host_customer_for(&customer_id).await?,
                customer_id,
                status: order.status.to_string(),
                total: order.total.to_cents(),
                subtotal: order.subtotal.to_cents(),
                currency: order.total.currency.clone(),
                invoice_number: order.invoice_number.clone(),
                payment_method: order.payment_method.clone(),
                testmode: order.testmode,
                metadata: order.metadata.clone(),
                tax_summary: order.tax_summary.clone(),
                lines: order.lines.clone(),
            })
            .await?;
        if let Some(stored) = stored {
            self.wiring.events.dispatch(FluentEvent::OrderCreatedFromWebhook(Box::new(stored))).await?;
        }
        Ok(())
    }

    async fn store_subscription(&self, subscription: &Subscription) -> Result<()> {
        let subscriptions = &self.wiring.subscriptions;
        if let Some(existing) = subscriptions.find_by_vatly_id(&subscription.id).await? {
            let data = UpdateSubscription {
                plan_id: Some(subscription.subscription_plan_id.clone()),
                name: Some(subscription.name.clone()),
                quantity: Some(subscription.quantity),
                mandate: subscription.mandate.clone(),
                ..UpdateSubscription::default()
            };
            subscriptions.update(&existing, data).await?;
            return Ok(());
        }
        let stored = subscriptions
            .store(StoreSubscription {
                vatly_id: subscription.id.clone(),
                host_customer_id: self.host_customer_for(&subscription.customer_id).await?,
                customer_id: subscription.customer_id.clone(),
                kind: "default".into(),
                plan_id: subscription.subscription_plan_id.clone(),
                name: subscription.name.clone(),
                quantity: subscription.quantity,
                testmode: subscription.testmode,
                mandate: subscription.mandate.clone(),
            })
            .await?;
        if let Some(stored) = stored {
            self.wiring.events.dispatch(FluentEvent::SubscriptionCreatedFromWebhook(Box::new(stored))).await?;
        }
        Ok(())
    }

    async fn update_subscription(&self, vatly_id: &str, data: UpdateSubscription) -> Result<()> {
        if let Some(existing) = self.wiring.subscriptions.find_by_vatly_id(vatly_id).await? {
            self.wiring.subscriptions.update(&existing, data).await?;
        }
        Ok(())
    }

    async fn end_subscription(&self, ending: &SubscriptionEnding, with_reason: bool) -> Result<()> {
        self.update_subscription(
            &ending.subscription_id,
            UpdateSubscription {
                ends_at: Some(ending.ends_at),
                cancellation_reason: if with_reason { ending.cancellation_reason.clone() } else { None },
                ..UpdateSubscription::default()
            },
        )
        .await
    }

    async fn store_refund(&self, refund: &Refund) -> Result<()> {
        let Some(reversals) = &self.wiring.reversals else { return Ok(()) };
        reversals
            .upsert(ReversalRecord {
                vatly_id: refund.id.clone(),
                kind: "refund".into(),
                original_order_id: refund.original_order_id.clone(),
                customer_id: refund.customer_id.clone(),
                status: refund.status.to_string(),
                total: refund.total.to_cents(),
                currency: refund.total.currency.clone(),
                testmode: refund.testmode,
                metadata: refund.metadata.clone(),
                lines: refund.lines.clone(),
            })
            .await
    }

    async fn store_chargeback(&self, chargeback: &Chargeback) -> Result<()> {
        let Some(reversals) = &self.wiring.reversals else { return Ok(()) };
        reversals
            .upsert(ReversalRecord {
                vatly_id: chargeback.id.clone(),
                kind: "chargeback".into(),
                original_order_id: chargeback.original_order_id.clone(),
                customer_id: chargeback.customer_id.clone(),
                status: chargeback.status.to_string(),
                total: chargeback.total.to_cents(),
                currency: chargeback.total.currency.clone(),
                testmode: chargeback.testmode,
                metadata: None,
                lines: Vec::new(),
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_keeps_keys_and_nesting() {
        let object = serde_json::json!({
            "id": "order_1",
            "customerDetails": {"email": "a@b.test", "fullName": "Ada", "country": null},
            "mandate": {"method": "card", "maskedIdentifier": "4242"},
            "lines": [{"description": "Pro"}],
        });
        let redacted = redact(object.as_object().unwrap().clone());
        assert_eq!(
            serde_json::Value::Object(redacted),
            serde_json::json!({
                "id": "order_1",
                "customerDetails": {"email": REDACTED, "fullName": REDACTED, "country": null},
                "mandate": {"method": REDACTED, "maskedIdentifier": REDACTED},
                "lines": [{"description": "Pro"}],
            })
        );
    }
}
