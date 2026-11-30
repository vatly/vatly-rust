//! Verify, parse and type incoming Vatly webhooks.
//!
//! Vatly signs every delivery with the endpoint's secret in a `Vatly-Signature: t=<unix>,v1=<hex>`
//! header: an HMAC-SHA256 of `"{t}.{raw body}"`. [`Webhook::parse`] checks the signature and its
//! timestamp, then types the delivery. Deliveries are "fat": `object` is the same JSON a `GET` of
//! the resource returns, so no follow-up API call is needed.
//!
//! ```
//! use vatly_api::webhooks::{Event, Webhook, signature_header};
//!
//! let body = r#"{"id":"webhook_event_1","resource":"webhook_event","eventName":"webhook.setup",
//!     "entityType":"webhook","entityId":"webhook_1","createdAt":"2026-11-30T10:00:00+00:00",
//!     "testmode":true,"object":{}}"#;
//! let header = signature_header(body, "whsec_test", jiff::Timestamp::now().as_second());
//!
//! let webhook = Webhook::parse(body, &header, "whsec_test").unwrap();
//! assert!(matches!(webhook.event, Event::WebhookSetup));
//! ```
//!
//! Verify the raw body exactly as received: re-serialized JSON has a different signature.

use hmac::{KeyInit, Mac};
use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use subtle::ConstantTimeEq;

use crate::error::{Error, Result};
use crate::types::*;

/// The header that carries the signature.
pub const SIGNATURE_HEADER: &str = "Vatly-Signature";
/// The header that carries the event ID.
pub const EVENT_ID_HEADER: &str = "Vatly-Event-Id";
/// How far a signature's timestamp may be from now, in seconds.
pub const DEFAULT_TOLERANCE_SECONDS: i64 = 300;

type HmacSha256 = hmac::Hmac<sha2::Sha256>;

fn calculate(payload: &[u8], timestamp: i64, secret: &str) -> String {
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC takes keys of any length");
    mac.update(timestamp.to_string().as_bytes());
    mac.update(b".");
    mac.update(payload);
    hex::encode(mac.finalize().into_bytes())
}

/// The `Vatly-Signature` header Vatly would send for `payload` at `timestamp`. Use it to test
/// your webhook handler.
pub fn signature_header(payload: impl AsRef<[u8]>, secret: &str, timestamp: i64) -> String {
    format!("t={timestamp},v1={}", calculate(payload.as_ref(), timestamp, secret))
}

fn parse_header(header: &str) -> Option<(i64, &str)> {
    let mut timestamp = None;
    let mut signature = None;
    for part in header.split(',') {
        let Some((key, value)) = part.split_once('=') else { continue };
        let (key, value) = (key.trim(), value.trim());
        if key == "t" && !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
            timestamp = value.parse().ok();
        } else if key == "v1" && !value.is_empty() {
            signature = Some(value);
        }
    }
    Some((timestamp?, signature?))
}

/// Check a delivery's signature with the default tolerance.
pub fn verify(payload: impl AsRef<[u8]>, header: &str, secret: &str) -> Result<()> {
    verify_with_tolerance(payload, header, secret, DEFAULT_TOLERANCE_SECONDS)
}

/// Check a delivery's signature, allowing its timestamp to be `tolerance` seconds from now.
pub fn verify_with_tolerance(payload: impl AsRef<[u8]>, header: &str, secret: &str, tolerance: i64) -> Result<()> {
    if secret.trim().is_empty() {
        return Err(Error::WebhookSecretNotConfigured);
    }
    let (timestamp, signature) = parse_header(header).ok_or(Error::InvalidSignature("malformed signature header"))?;
    if (Timestamp::now().as_second() - timestamp).abs() > tolerance {
        return Err(Error::InvalidSignature("signature timestamp outside the tolerance window"));
    }
    let expected = calculate(payload.as_ref(), timestamp, secret);
    if bool::from(expected.as_bytes().ct_eq(signature.as_bytes())) {
        Ok(())
    } else {
        Err(Error::InvalidSignature("signature does not match"))
    }
}

/// A verified delivery: its envelope, the raw `object`, and the typed [`Event`].
#[derive(Debug, Clone, PartialEq)]
pub struct Webhook {
    pub id: String,
    pub resource: String,
    pub event_name: String,
    pub entity_type: String,
    pub entity_id: String,
    pub testmode: bool,
    pub created_at: Timestamp,
    /// The resource snapshot, as `GET` returns it. Empty for `webhook.setup`.
    pub object: Map<String, Value>,
    pub event: Event,
}

impl Webhook {
    /// Verify `payload` against `signature_header` and `secret`, then type it.
    pub fn parse(payload: impl AsRef<[u8]>, signature_header: &str, secret: &str) -> Result<Self> {
        let payload = payload.as_ref();
        verify(payload, signature_header, secret)?;
        Self::from_verified(payload)
    }

    /// Type a delivery whose signature you already checked.
    pub fn from_verified(payload: &[u8]) -> Result<Self> {
        let decoded: Value =
            serde_json::from_slice(payload).map_err(|e| Error::InvalidPayload(format!("not valid JSON: {e}")))?;
        let Value::Object(mut envelope) = decoded else {
            return Err(Error::InvalidPayload("the payload is not a JSON object".into()));
        };

        let text = |field: &str| match envelope.get(field) {
            Some(Value::String(value)) => Ok(value.clone()),
            _ => Err(Error::InvalidPayload(format!("missing required field: {field}"))),
        };
        let (id, resource, event_name, entity_type, entity_id, created_at) = (
            text("id")?,
            text("resource")?,
            text("eventName")?,
            text("entityType")?,
            text("entityId")?,
            text("createdAt")?,
        );
        let testmode = envelope
            .get("testmode")
            .and_then(Value::as_bool)
            .ok_or_else(|| Error::InvalidPayload("missing required field: testmode".into()))?;
        let created_at: Timestamp =
            created_at.parse().map_err(|e| Error::InvalidPayload(format!("createdAt is not a timestamp: {e}")))?;
        let object = match envelope.remove("object") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(object)) => object,
            Some(_) => return Err(Error::InvalidPayload("field \"object\" must be an object".into())),
        };

        let event = Event::from_parts(&event_name, &entity_id, created_at, &object)?;
        Ok(Self { id, resource, event_name, entity_type, entity_id, testmode, created_at, object, event })
    }

    /// The Vatly customer the delivery is about, when its object names one.
    pub fn customer_id(&self) -> Option<&str> {
        self.object.get("customerId").and_then(Value::as_str).filter(|id| !id.is_empty())
    }
}

/// A subscription that ended or will end.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionEnding {
    pub subscription_id: String,
    pub customer_id: String,
    /// When access ends: the delivery time for an immediate or nonpayment cancellation, the end
    /// of the paid period for a cancellation with a grace period.
    pub ends_at: Timestamp,
    pub cancellation_reason: Option<CancellationReason>,
}

/// A subscription whose cancellation was undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubscriptionResumed {
    pub subscription_id: String,
    pub customer_id: String,
}

/// A change scheduled for the subscription's next billing cycle.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriptionUpdateScheduled {
    pub subscription_id: String,
    pub customer_id: String,
    pub scheduled_update: Option<ScheduledSubscriptionUpdate>,
}

/// A canceled order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderCanceled {
    pub order_id: String,
    pub customer_id: Option<String>,
    pub status: OrderStatus,
    pub cancellation_reason: Option<CancellationReason>,
}

/// A checkout that was paid, failed, canceled, or expired.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckoutChanged {
    pub checkout_id: String,
    /// `None` for an anonymous checkout that has no customer yet.
    pub customer_id: Option<String>,
    pub order_id: Option<String>,
    pub status: CheckoutStatus,
}

/// A typed webhook event, one variant per event name.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Event {
    OrderPaid(Box<Order>),
    /// A renewal payment failed; the order stays `pending` while Vatly retries.
    OrderPaymentFailed(Box<Order>),
    OrderCanceled(OrderCanceled),
    OrderChargebackReceived(Box<Chargeback>),
    OrderChargebackReversed(Box<Chargeback>),
    RefundCompleted(Box<Refund>),
    RefundFailed(Box<Refund>),
    RefundCanceled(Box<Refund>),
    SubscriptionStarted(Box<Subscription>),
    SubscriptionUpdated(Box<Subscription>),
    SubscriptionBillingUpdated(Box<Subscription>),
    SubscriptionUpdateScheduled(SubscriptionUpdateScheduled),
    SubscriptionResumed(SubscriptionResumed),
    SubscriptionCanceledImmediately(SubscriptionEnding),
    SubscriptionCanceledWithGracePeriod(SubscriptionEnding),
    SubscriptionCanceledForNonpayment(SubscriptionEnding),
    SubscriptionCancellationGracePeriodCompleted(SubscriptionEnding),
    CheckoutPaid(CheckoutChanged),
    CheckoutFailed(CheckoutChanged),
    CheckoutCanceled(CheckoutChanged),
    CheckoutExpired(CheckoutChanged),
    OneOffProductUpdateSubmitted(Box<OneOffProduct>),
    OneOffProductUpdateApproved(Box<OneOffProduct>),
    OneOffProductUpdateRejected(Box<OneOffProduct>),
    OneOffProductArchived(Box<OneOffProduct>),
    OneOffProductUnarchived(Box<OneOffProduct>),
    SubscriptionPlanUpdateSubmitted(Box<SubscriptionPlan>),
    SubscriptionPlanUpdateApproved(Box<SubscriptionPlan>),
    SubscriptionPlanUpdateRejected(Box<SubscriptionPlan>),
    SubscriptionPlanArchived(Box<SubscriptionPlan>),
    SubscriptionPlanUnarchived(Box<SubscriptionPlan>),
    /// Vatly verifies the endpoint; answer with a 2xx.
    WebhookSetup,
    /// An event this version of the crate does not know. Its data is in [`Webhook::object`].
    Unsupported,
}

/// The event names [`Event`] types; others become [`Event::Unsupported`].
pub const SUPPORTED_EVENTS: &[&str] = &[
    "order.paid",
    "order.payment_failed",
    "order.canceled",
    "order.chargeback_received",
    "order.chargeback_reversed",
    "refund.completed",
    "refund.failed",
    "refund.canceled",
    "subscription.started",
    "subscription.updated",
    "subscription.billing_updated",
    "subscription.update_scheduled",
    "subscription.resumed",
    "subscription.canceled_immediately",
    "subscription.canceled_with_grace_period",
    "subscription.canceled_for_nonpayment",
    "subscription.cancellation_grace_period_completed",
    "checkout.paid",
    "checkout.failed",
    "checkout.canceled",
    "checkout.expired",
    "one_off_product.update_submitted",
    "one_off_product.update_approved",
    "one_off_product.update_rejected",
    "one_off_product.archived",
    "one_off_product.unarchived",
    "subscription_plan.update_submitted",
    "subscription_plan.update_approved",
    "subscription_plan.update_rejected",
    "subscription_plan.archived",
    "subscription_plan.unarchived",
    "webhook.setup",
];

fn hydrate<T: DeserializeOwned>(event_name: &str, object: &Map<String, Value>) -> Result<Box<T>> {
    serde_json::from_value(Value::Object(object.clone()))
        .map(Box::new)
        .map_err(|e| Error::InvalidPayload(format!("{event_name}: the object does not match its resource: {e}")))
}

fn text(object: &Map<String, Value>, key: &str) -> Option<String> {
    object.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn instant(object: &Map<String, Value>, key: &str) -> Option<Timestamp> {
    object.get(key).and_then(Value::as_str).and_then(|value| value.parse().ok())
}

fn required(object: &Map<String, Value>, key: &str, event_name: &str) -> Result<String> {
    text(object, key).ok_or_else(|| Error::InvalidPayload(format!("{event_name}: the object has no {key}")))
}

impl Event {
    fn from_parts(
        event_name: &str,
        entity_id: &str,
        created_at: Timestamp,
        object: &Map<String, Value>,
    ) -> Result<Self> {
        let ending = |ends_at: Timestamp, default_reason: Option<CancellationReason>| -> Result<SubscriptionEnding> {
            Ok(SubscriptionEnding {
                subscription_id: entity_id.to_owned(),
                customer_id: text(object, "customerId").unwrap_or_default(),
                ends_at,
                cancellation_reason: text(object, "cancellationReason")
                    .map(|r| CancellationReason::from(r.as_str()))
                    .or(default_reason),
            })
        };
        let checkout = || CheckoutChanged {
            checkout_id: entity_id.to_owned(),
            customer_id: text(object, "customerId"),
            order_id: text(object, "orderId"),
            status: text(object, "status").map(|s| CheckoutStatus::from(s.as_str())).unwrap_or(CheckoutStatus::Created),
        };

        Ok(match event_name {
            "order.paid" => Self::OrderPaid(hydrate(event_name, object)?),
            "order.payment_failed" => Self::OrderPaymentFailed(hydrate(event_name, object)?),
            "order.canceled" => Self::OrderCanceled(OrderCanceled {
                order_id: entity_id.to_owned(),
                customer_id: text(object, "customerId"),
                status: text(object, "status").map(|s| OrderStatus::from(s.as_str())).unwrap_or(OrderStatus::Canceled),
                cancellation_reason: text(object, "cancellationReason").map(|r| CancellationReason::from(r.as_str())),
            }),
            "order.chargeback_received" => Self::OrderChargebackReceived(hydrate(event_name, object)?),
            "order.chargeback_reversed" => Self::OrderChargebackReversed(hydrate(event_name, object)?),
            "refund.completed" => Self::RefundCompleted(hydrate(event_name, object)?),
            "refund.failed" => Self::RefundFailed(hydrate(event_name, object)?),
            "refund.canceled" => Self::RefundCanceled(hydrate(event_name, object)?),
            "subscription.started" => Self::SubscriptionStarted(hydrate(event_name, object)?),
            "subscription.updated" => Self::SubscriptionUpdated(hydrate(event_name, object)?),
            "subscription.billing_updated" => Self::SubscriptionBillingUpdated(hydrate(event_name, object)?),
            "subscription.update_scheduled" => Self::SubscriptionUpdateScheduled(SubscriptionUpdateScheduled {
                subscription_id: entity_id.to_owned(),
                customer_id: required(object, "customerId", event_name)?,
                scheduled_update: object
                    .get("scheduledUpdate")
                    .filter(|value| !value.is_null())
                    .map(|value| serde_json::from_value(value.clone()))
                    .transpose()
                    .map_err(|e| Error::InvalidPayload(format!("{event_name}: invalid scheduledUpdate: {e}")))?,
            }),
            "subscription.resumed" => Self::SubscriptionResumed(SubscriptionResumed {
                subscription_id: entity_id.to_owned(),
                customer_id: required(object, "customerId", event_name)?,
            }),
            "subscription.canceled_immediately" => Self::SubscriptionCanceledImmediately(ending(created_at, None)?),
            "subscription.canceled_with_grace_period" => Self::SubscriptionCanceledWithGracePeriod(ending(
                instant(object, "endedAt")
                    .or_else(|| instant(object, "renewedUntil"))
                    .or_else(|| instant(object, "nextRenewalAt"))
                    .unwrap_or(created_at),
                None,
            )?),
            "subscription.canceled_for_nonpayment" => {
                Self::SubscriptionCanceledForNonpayment(ending(created_at, Some(CancellationReason::PaymentFailure))?)
            }
            "subscription.cancellation_grace_period_completed" => Self::SubscriptionCancellationGracePeriodCompleted(
                ending(instant(object, "endedAt").unwrap_or(created_at), None)?,
            ),
            "checkout.paid" => Self::CheckoutPaid(checkout()),
            "checkout.failed" => Self::CheckoutFailed(checkout()),
            "checkout.canceled" => Self::CheckoutCanceled(checkout()),
            "checkout.expired" => Self::CheckoutExpired(checkout()),
            "one_off_product.update_submitted" => Self::OneOffProductUpdateSubmitted(hydrate(event_name, object)?),
            "one_off_product.update_approved" => Self::OneOffProductUpdateApproved(hydrate(event_name, object)?),
            "one_off_product.update_rejected" => Self::OneOffProductUpdateRejected(hydrate(event_name, object)?),
            "one_off_product.archived" => Self::OneOffProductArchived(hydrate(event_name, object)?),
            "one_off_product.unarchived" => Self::OneOffProductUnarchived(hydrate(event_name, object)?),
            "subscription_plan.update_submitted" => Self::SubscriptionPlanUpdateSubmitted(hydrate(event_name, object)?),
            "subscription_plan.update_approved" => Self::SubscriptionPlanUpdateApproved(hydrate(event_name, object)?),
            "subscription_plan.update_rejected" => Self::SubscriptionPlanUpdateRejected(hydrate(event_name, object)?),
            "subscription_plan.archived" => Self::SubscriptionPlanArchived(hydrate(event_name, object)?),
            "subscription_plan.unarchived" => Self::SubscriptionPlanUnarchived(hydrate(event_name, object)?),
            "webhook.setup" => Self::WebhookSetup,
            _ => Self::Unsupported,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "whsec_test_secret";

    fn envelope(event_name: &str, object: Value) -> String {
        serde_json::json!({
            "id": "webhook_event_1", "resource": "webhook_event", "eventName": event_name,
            "entityType": "subscription", "entityId": "subscription_1",
            "createdAt": "2026-11-30T10:00:00+00:00", "testmode": true, "object": object,
        })
        .to_string()
    }

    #[test]
    fn a_signature_is_accepted_only_for_the_exact_body_secret_and_recent_time() {
        let body = envelope("webhook.setup", serde_json::json!({}));
        let now = Timestamp::now().as_second();
        assert!(verify(&body, &signature_header(&body, SECRET, now), SECRET).is_ok());

        let tampered = body.replace("true", "false");
        assert!(matches!(
            verify(&tampered, &signature_header(&body, SECRET, now), SECRET),
            Err(Error::InvalidSignature(_))
        ));
        assert!(verify(&body, &signature_header(&body, "other", now), SECRET).is_err());
        assert!(verify(&body, &signature_header(&body, SECRET, now - 301), SECRET).is_err());
        assert!(verify(&body, &signature_header(&body, SECRET, now - 299), SECRET).is_ok());
        assert!(verify(&body, "v1=abc", SECRET).is_err());
        assert!(verify(&body, "t=-5,v1=abc", SECRET).is_err());
        assert!(matches!(
            verify(&body, &signature_header(&body, SECRET, now), "  "),
            Err(Error::WebhookSecretNotConfigured)
        ));
    }

    #[test]
    fn the_signature_matches_the_php_client() {
        // php -r 'echo hash_hmac("sha256", "1700000000.{\"a\":1}", "secret");'
        assert_eq!(
            signature_header(r#"{"a":1}"#, "secret", 1_700_000_000),
            "t=1700000000,v1=49f24e537407743fa4a0242bb63b94b9a47ee99cbbe071ccd8a22550ae411686"
        );
    }

    #[test]
    fn a_grace_period_cancellation_ends_when_the_paid_period_ends() {
        let body = envelope(
            "subscription.canceled_with_grace_period",
            serde_json::json!({"customerId": "customer_1", "endedAt": null, "renewedUntil": "2026-12-31T00:00:00+00:00",
                "nextRenewalAt": "2027-01-01T00:00:00+00:00", "cancellationReason": "customer_request"}),
        );
        let webhook = Webhook::from_verified(body.as_bytes()).unwrap();
        let Event::SubscriptionCanceledWithGracePeriod(ending) = webhook.event else { panic!("{:?}", webhook.event) };
        assert_eq!(ending.ends_at, "2026-12-31T00:00:00Z".parse::<Timestamp>().unwrap());
        assert_eq!(ending.cancellation_reason, Some(CancellationReason::CustomerRequest));

        let body = envelope("subscription.canceled_for_nonpayment", serde_json::json!({"customerId": "customer_1"}));
        let Event::SubscriptionCanceledForNonpayment(ending) = Webhook::from_verified(body.as_bytes()).unwrap().event
        else {
            panic!()
        };
        assert_eq!(ending.ends_at, "2026-11-30T10:00:00Z".parse::<Timestamp>().unwrap());
        assert_eq!(ending.cancellation_reason, Some(CancellationReason::PaymentFailure));
    }

    #[test]
    fn unknown_events_and_bad_envelopes() {
        let body = envelope("invoice.dreamed_up", serde_json::json!({"customerId": "customer_9"}));
        let webhook = Webhook::from_verified(body.as_bytes()).unwrap();
        assert_eq!(webhook.event, Event::Unsupported);
        assert_eq!(webhook.customer_id(), Some("customer_9"));

        let missing = r#"{"id":"x","resource":"r","eventName":"order.paid","entityType":"order","createdAt":"2026-11-30T10:00:00Z","testmode":true}"#;
        assert!(
            matches!(Webhook::from_verified(missing.as_bytes()), Err(Error::InvalidPayload(m)) if m.contains("entityId"))
        );
        let bad_object = envelope("webhook.setup", serde_json::json!([1]));
        assert!(Webhook::from_verified(bad_object.as_bytes()).is_err());
        let partial_order = envelope("order.paid", serde_json::json!({"id": "order_1"}));
        assert!(Webhook::from_verified(partial_order.as_bytes()).is_err());
    }
}
