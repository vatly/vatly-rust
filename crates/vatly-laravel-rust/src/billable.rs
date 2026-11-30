#![allow(async_fn_in_trait)]

use vatly_fluent::storage::{OrderRecord, SubscriptionRecord};
use vatly_fluent::{CheckoutBuilder, CustomerProfile, Error, Result, SubscriptionBuilder, SubscriptionHandle, Vatly};

use crate::repositories::{DatabaseOrders, DatabaseSubscriptions};

async fn vatly() -> Result<laravel::container::Inject<Vatly>> {
    laravel::resolve::<Vatly>()
        .await
        .map_err(|error| Error::InvalidArgument(format!("the Vatly service is not available: {error}")))
}

/// Billing methods for whatever pays in your application, such as a user or a team, in the
/// style of Laravel Cashier. Implement [`billable_id`](Self::billable_id), and
/// [`billable_email`](Self::billable_email) so a Vatly customer can be created for it:
///
/// ```ignore
/// impl Billable for User {
///     fn billable_id(&self) -> String { self.id.to_string() }
///     fn billable_email(&self) -> Option<String> { Some(self.email.clone()) }
/// }
///
/// let checkout = user.new_subscription("subscription_plan_abc").await?
///     .with_percentage_discount(20, Some("Launch"))
///     .create().await?;
/// ```
///
/// Call these methods where the application runs, such as in a handler.
pub trait Billable: Send + Sync {
    /// Your stable ID for this billable, stored as `host_customer_id`.
    fn billable_id(&self) -> String;

    fn billable_email(&self) -> Option<String> {
        None
    }

    fn billable_name(&self) -> Option<String> {
        None
    }

    /// The Vatly customer bound to this billable.
    async fn vatly_customer_id(&self) -> Result<Option<String>> {
        vatly().await?.wiring().customer_bindings.vatly_customer_id_for(&self.billable_id()).await
    }

    /// Create a Vatly customer for this billable and bind it.
    async fn create_as_vatly_customer(&self) -> Result<String> {
        let email = self.billable_email().ok_or_else(|| {
            Error::Incomplete("billable_email() returns no email to create a Vatly customer with".into())
        })?;
        let profile = CustomerProfile::new(email, self.billable_name().as_deref());
        Ok(vatly().await?.customers().create_for(&self.billable_id(), &profile).await?.id)
    }

    /// The bound Vatly customer, created first when there is none.
    async fn create_or_get_vatly_customer(&self) -> Result<String> {
        match self.vatly_customer_id().await? {
            Some(id) => Ok(id),
            None => self.create_as_vatly_customer().await,
        }
    }

    /// A checkout for this billable's Vatly customer.
    async fn checkout(&self) -> Result<CheckoutBuilder> {
        let customer_id = self.create_or_get_vatly_customer().await?;
        Ok(vatly().await?.checkout_builder(CustomerProfile::vatly_id(customer_id)))
    }

    /// A checkout that subscribes this billable to `plan_id`.
    async fn new_subscription(&self, plan_id: &str) -> Result<SubscriptionBuilder> {
        let customer_id = self.create_or_get_vatly_customer().await?;
        Ok(vatly().await?.subscription_builder(CustomerProfile::vatly_id(customer_id)).to_plan(plan_id))
    }

    /// Every stored subscription of this billable, newest first.
    async fn subscriptions(&self) -> Result<Vec<SubscriptionRecord>> {
        DatabaseSubscriptions.for_host_customer(&self.billable_id()).await
    }

    /// The newest subscription that still gives access, ready to change.
    async fn subscription(&self) -> Result<Option<SubscriptionHandle>> {
        let valid = self.subscriptions().await?.into_iter().find(SubscriptionRecord::is_valid);
        let vatly = vatly().await?;
        Ok(valid.map(|record| vatly.subscription(record)))
    }

    /// Whether a subscription gives access now, optionally to one plan.
    async fn subscribed(&self, plan_id: Option<&str>) -> Result<bool> {
        Ok(self.subscriptions().await?.iter().any(|s| s.is_valid() && plan_id.is_none_or(|plan| s.plan_id == plan)))
    }

    /// Every stored order of this billable, newest first.
    async fn orders(&self) -> Result<Vec<OrderRecord>> {
        DatabaseOrders.for_host_customer(&self.billable_id()).await
    }

    /// A customer portal URL, where the billable manages invoices and payment methods.
    async fn billing_portal_url(&self, return_url: Option<&str>) -> Result<String> {
        let customer_id = self.create_or_get_vatly_customer().await?;
        Ok(vatly().await?.customers().portal_session(&customer_id, return_url).await?.url)
    }
}
