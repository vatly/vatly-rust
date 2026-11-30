//! The API's endpoints, grouped by resource. Get a group from [`Client`], such as
//! [`Client::checkouts`].
//!
//! To send a mutating request with an `Idempotency-Key` of your own, set it on the group first:
//!
//! ```no_run
//! # async fn example(vatly: vatly_api::Client) -> vatly_api::Result<()> {
//! vatly.subscriptions().idempotency_key("swap-sub_123-to-pro").cancel("subscription_123", false).await?;
//! # Ok(()) }
//! ```

use reqwest::Method;
use serde::Serialize;

use crate::client::{Client, RequestOptions};
use crate::error::{Error, Result};
use crate::types::*;

const NONE: Option<&()> = None;

/// Percent-encode one path segment, rejecting an empty ID.
fn seg(id: &str) -> Result<String> {
    if id.is_empty() || id == "." || id == ".." {
        return Err(Error::Config("Invalid resource id.".into()));
    }
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    Ok(out)
}

macro_rules! endpoint_group {
    ($($(#[$meta:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone)]
        pub struct $name<'a> {
            pub(crate) client: &'a Client,
            pub(crate) options: RequestOptions,
        }

        impl<'a> $name<'a> {
            pub(crate) fn new(client: &'a Client) -> Self {
                Self { client, options: RequestOptions::default() }
            }

            /// Send the next mutating request with this `Idempotency-Key`.
            pub fn idempotency_key(mut self, key: impl Into<String>) -> Self {
                self.options.idempotency_key = Some(key.into());
                self
            }

            #[allow(dead_code)]
            async fn fetch<T: serde::de::DeserializeOwned>(&self, path: &str, query: Option<&(impl Serialize + ?Sized)>) -> Result<T> {
                self.client.request(Method::GET, path, query, NONE, &self.options).await
            }

            #[allow(dead_code)]
            async fn send<T: serde::de::DeserializeOwned>(&self, method: Method, path: &str, body: Option<&(impl Serialize + ?Sized)>) -> Result<T> {
                self.client.request(method, path, NONE, body, &self.options).await
            }

            #[allow(dead_code)]
            async fn send_empty(&self, method: Method, path: &str, query: Option<&(impl Serialize + ?Sized)>) -> Result<()> {
                self.client.request_empty(method, path, query, NONE, &self.options).await
            }
        }
    )+};
}

endpoint_group!(
    /// `/checkouts`
    Checkouts,
    /// `/customers`
    Customers,
    /// `/one-off-products`
    OneOffProducts,
    /// `/subscription-plans`
    SubscriptionPlans,
    /// `/orders`, with their refunds and chargebacks
    Orders,
    /// `/refunds`
    Refunds,
    /// `/chargebacks`
    Chargebacks,
    /// `/subscriptions`
    Subscriptions,
    /// `/webhook-endpoints`
    WebhookEndpoints,
    /// `/webhook-events`
    WebhookEvents,
    /// `/test-helpers`, which need a test key
    TestHelpers,
);

impl Checkouts<'_> {
    pub async fn create(&self, body: &CreateCheckout) -> Result<Checkout> {
        self.send(Method::POST, "checkouts", Some(body)).await
    }

    pub async fn get(&self, id: &str) -> Result<Checkout> {
        self.fetch(&format!("checkouts/{}", seg(id)?), NONE).await
    }

    pub async fn list(&self, params: &ListParams) -> Result<Page<Checkout>> {
        self.fetch("checkouts", Some(params)).await
    }
}

#[derive(Serialize)]
struct CustomerListQuery<'a> {
    #[serde(flatten)]
    page: &'a ListParams,
    #[serde(skip_serializing_if = "Option::is_none")]
    email: Option<&'a str>,
}

impl Customers<'_> {
    /// Create a customer. The API answers `200` with the existing customer when one with this
    /// email already exists.
    pub async fn create(&self, body: &CreateCustomer) -> Result<Customer> {
        self.send(Method::POST, "customers", Some(body)).await
    }

    pub async fn get(&self, id: &str) -> Result<Customer> {
        self.fetch(&format!("customers/{}", seg(id)?), NONE).await
    }

    pub async fn update(&self, id: &str, body: &UpdateCustomer) -> Result<Customer> {
        self.send(Method::PATCH, &format!("customers/{}", seg(id)?), Some(body)).await
    }

    pub async fn list(&self, params: &ListParams) -> Result<Page<Customer>> {
        self.fetch("customers", Some(&CustomerListQuery { page: params, email: None })).await
    }

    /// Customers with this email address, within the key's storefront and mode.
    pub async fn list_by_email(&self, email: &str, params: &ListParams) -> Result<Page<Customer>> {
        self.fetch("customers", Some(&CustomerListQuery { page: params, email: Some(email) })).await
    }

    /// A customer portal session, where the customer manages their billing.
    pub async fn create_portal_session(&self, id: &str, body: &CreatePortalSession) -> Result<PortalSession> {
        self.send(Method::POST, &format!("customers/{}/portal-sessions", seg(id)?), Some(body)).await
    }

    pub async fn list_subscriptions(&self, id: &str, params: &ListParams) -> Result<Page<Subscription>> {
        self.fetch(&format!("customers/{}/subscriptions", seg(id)?), Some(params)).await
    }

    pub async fn get_subscription(&self, id: &str, subscription_id: &str) -> Result<Subscription> {
        self.fetch(&format!("customers/{}/subscriptions/{}", seg(id)?, seg(subscription_id)?), NONE).await
    }
}

impl OneOffProducts<'_> {
    pub async fn create(&self, body: &CreateOneOffProduct) -> Result<OneOffProduct> {
        self.send(Method::POST, "one-off-products", Some(body)).await
    }

    pub async fn get(&self, id: &str) -> Result<OneOffProduct> {
        self.fetch(&format!("one-off-products/{}", seg(id)?), NONE).await
    }

    /// Submit an update for review; it shows under `pending_updates` until approved.
    pub async fn update(&self, id: &str, body: &UpdateOneOffProduct) -> Result<OneOffProduct> {
        self.send(Method::PATCH, &format!("one-off-products/{}", seg(id)?), Some(body)).await
    }

    pub async fn list(&self, params: &CatalogueListParams) -> Result<Page<OneOffProduct>> {
        self.fetch("one-off-products", Some(params)).await
    }

    pub async fn archive(&self, id: &str) -> Result<()> {
        self.send_empty(Method::POST, &format!("one-off-products/{}/archive", seg(id)?), NONE).await
    }

    pub async fn unarchive(&self, id: &str) -> Result<OneOffProduct> {
        self.send(Method::DELETE, &format!("one-off-products/{}/archive", seg(id)?), NONE).await
    }
}

impl SubscriptionPlans<'_> {
    pub async fn create(&self, body: &CreateSubscriptionPlan) -> Result<SubscriptionPlan> {
        self.send(Method::POST, "subscription-plans", Some(body)).await
    }

    pub async fn get(&self, id: &str) -> Result<SubscriptionPlan> {
        self.fetch(&format!("subscription-plans/{}", seg(id)?), NONE).await
    }

    /// Submit an update for review; it shows under `pending_updates` until approved.
    pub async fn update(&self, id: &str, body: &UpdateSubscriptionPlan) -> Result<SubscriptionPlan> {
        self.send(Method::PATCH, &format!("subscription-plans/{}", seg(id)?), Some(body)).await
    }

    pub async fn list(&self, params: &CatalogueListParams) -> Result<Page<SubscriptionPlan>> {
        self.fetch("subscription-plans", Some(params)).await
    }

    pub async fn archive(&self, id: &str) -> Result<()> {
        self.send_empty(Method::POST, &format!("subscription-plans/{}/archive", seg(id)?), NONE).await
    }

    pub async fn unarchive(&self, id: &str) -> Result<SubscriptionPlan> {
        self.send(Method::DELETE, &format!("subscription-plans/{}/archive", seg(id)?), NONE).await
    }
}

impl Orders<'_> {
    pub async fn get(&self, id: &str) -> Result<Order> {
        self.fetch(&format!("orders/{}", seg(id)?), NONE).await
    }

    pub async fn list(&self, params: &ListParams) -> Result<Page<Order>> {
        self.fetch("orders", Some(params)).await
    }

    /// A link where the customer corrects the invoice details of a paid order.
    pub async fn invoice_update_link(&self, id: &str) -> Result<HostedLink> {
        self.send(Method::POST, &format!("orders/{}/invoice-update-link", seg(id)?), NONE).await
    }

    pub async fn list_refunds(&self, id: &str, params: &ListParams) -> Result<Page<Refund>> {
        self.fetch(&format!("orders/{}/refunds", seg(id)?), Some(params)).await
    }

    /// Refund amounts of individual order lines.
    pub async fn create_refund(&self, id: &str, body: &CreateRefund) -> Result<Refund> {
        self.send(Method::POST, &format!("orders/{}/refunds", seg(id)?), Some(body)).await
    }

    /// Refund what is still refundable of the whole order.
    pub async fn create_full_refund(&self, id: &str, body: &CreateFullRefund) -> Result<Refund> {
        self.send(Method::POST, &format!("orders/{}/refunds/full", seg(id)?), Some(body)).await
    }

    pub async fn get_refund(&self, id: &str, refund_id: &str) -> Result<Refund> {
        self.fetch(&format!("orders/{}/refunds/{}", seg(id)?, seg(refund_id)?), NONE).await
    }

    /// Cancel a refund that has not been processed yet.
    pub async fn cancel_refund(&self, id: &str, refund_id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &format!("orders/{}/refunds/{}", seg(id)?, seg(refund_id)?), NONE).await
    }

    pub async fn list_chargebacks(&self, id: &str, params: &ListParams) -> Result<Page<Chargeback>> {
        self.fetch(&format!("orders/{}/chargebacks", seg(id)?), Some(params)).await
    }

    pub async fn get_chargeback(&self, id: &str, chargeback_id: &str) -> Result<Chargeback> {
        self.fetch(&format!("orders/{}/chargebacks/{}", seg(id)?, seg(chargeback_id)?), NONE).await
    }
}

impl Refunds<'_> {
    pub async fn get(&self, id: &str) -> Result<Refund> {
        self.fetch(&format!("refunds/{}", seg(id)?), NONE).await
    }

    pub async fn list(&self, params: &ListParams) -> Result<Page<Refund>> {
        self.fetch("refunds", Some(params)).await
    }
}

impl Chargebacks<'_> {
    pub async fn get(&self, id: &str) -> Result<Chargeback> {
        self.fetch(&format!("chargebacks/{}", seg(id)?), NONE).await
    }

    pub async fn list(&self, params: &ListParams) -> Result<Page<Chargeback>> {
        self.fetch("chargebacks", Some(params)).await
    }
}

#[derive(Serialize)]
struct CancelQuery {
    immediately: bool,
}

impl Subscriptions<'_> {
    pub async fn get(&self, id: &str) -> Result<Subscription> {
        self.fetch(&format!("subscriptions/{}", seg(id)?), NONE).await
    }

    pub async fn list(&self, params: &ListParams) -> Result<Page<Subscription>> {
        self.fetch("subscriptions", Some(params)).await
    }

    pub async fn update(&self, id: &str, body: &UpdateSubscription) -> Result<Subscription> {
        self.send(Method::PATCH, &format!("subscriptions/{}", seg(id)?), Some(body)).await
    }

    /// Cancel at the end of the billing period, or `immediately`.
    pub async fn cancel(&self, id: &str, immediately: bool) -> Result<()> {
        self.send_empty(Method::DELETE, &format!("subscriptions/{}", seg(id)?), Some(&CancelQuery { immediately }))
            .await
    }

    /// Undo a cancellation during its grace period.
    pub async fn resume(&self, id: &str) -> Result<Subscription> {
        self.send(Method::POST, &format!("subscriptions/{}/resume", seg(id)?), NONE).await
    }

    /// A hosted page where the customer replaces their payment method.
    pub async fn billing_update_link(&self, id: &str, body: &UpdateSubscriptionBilling) -> Result<HostedLink> {
        self.send(Method::POST, &format!("subscriptions/{}/billing-update-link", seg(id)?), Some(body)).await
    }
}

impl WebhookEndpoints<'_> {
    pub async fn create(&self, body: &CreateWebhookEndpoint) -> Result<WebhookEndpoint> {
        self.send(Method::POST, "webhook-endpoints", Some(body)).await
    }

    pub async fn get(&self, id: &str) -> Result<WebhookEndpoint> {
        self.fetch(&format!("webhook-endpoints/{}", seg(id)?), NONE).await
    }

    pub async fn update(&self, id: &str, body: &UpdateWebhookEndpoint) -> Result<WebhookEndpoint> {
        self.send(Method::PATCH, &format!("webhook-endpoints/{}", seg(id)?), Some(body)).await
    }

    pub async fn delete(&self, id: &str) -> Result<()> {
        self.send_empty(Method::DELETE, &format!("webhook-endpoints/{}", seg(id)?), NONE).await
    }

    pub async fn list(&self, params: &ListParams) -> Result<Page<WebhookEndpoint>> {
        self.fetch("webhook-endpoints", Some(params)).await
    }
}

impl WebhookEvents<'_> {
    pub async fn get(&self, id: &str) -> Result<WebhookEvent> {
        self.fetch(&format!("webhook-events/{}", seg(id)?), NONE).await
    }
}

impl TestHelpers<'_> {
    /// Renew a test subscription now, paid or failed.
    pub async fn fast_forward_renewal(&self, subscription_id: &str, body: &FastForwardRenewal) -> Result<Subscription> {
        self.send(
            Method::POST,
            &format!("test-helpers/subscriptions/{}/fast-forward-renewal", seg(subscription_id)?),
            Some(body),
        )
        .await
    }

    /// Pay or fail a test order's pending payment.
    pub async fn simulate_payment(&self, order_id: &str, body: &SimulatePayment) -> Result<Order> {
        self.send(Method::POST, &format!("test-helpers/orders/{}/simulate-payment", seg(order_id)?), Some(body)).await
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_are_encoded_as_one_path_segment() {
        assert_eq!(super::seg("order_abc123").unwrap(), "order_abc123");
        assert_eq!(super::seg("../admin?x=1").unwrap(), "..%2Fadmin%3Fx%3D1");
        assert!(super::seg("").is_err());
        assert!(super::seg("..").is_err());
    }
}
