use jiff::Timestamp;
use vatly_api::Money;
use vatly_api::types::{BillingAddress, Checkout, CheckoutDiscount, CheckoutProduct, CreateCheckout, Metadata};

use crate::customers::CustomerProfile;
use crate::{Error, Result, Vatly};

/// Builds a hosted checkout. Send the customer to the returned checkout's
/// `links.checkout_url.href`.
#[derive(Clone)]
#[must_use]
pub struct CheckoutBuilder {
    vatly: Vatly,
    profile: CustomerProfile,
    items: Vec<CheckoutProduct>,
    redirect_url_success: Option<String>,
    redirect_url_canceled: Option<String>,
    metadata: Metadata,
    locale: Option<String>,
    billing_address: Option<BillingAddress>,
    discounts: Vec<CheckoutDiscount>,
}

impl CheckoutBuilder {
    pub(crate) fn new(vatly: Vatly, profile: CustomerProfile) -> Self {
        Self {
            vatly,
            profile,
            items: Vec::new(),
            redirect_url_success: None,
            redirect_url_canceled: None,
            metadata: Metadata::new(),
            locale: None,
            billing_address: None,
            discounts: Vec::new(),
        }
    }

    /// Add a product or plan, with its quantity, price override or trial.
    pub fn with_item(mut self, item: CheckoutProduct) -> Self {
        self.items.push(item);
        self
    }

    pub fn with_items(mut self, items: impl IntoIterator<Item = CheckoutProduct>) -> Self {
        self.items.extend(items);
        self
    }

    pub fn with_redirect_url_success(mut self, url: impl Into<String>) -> Self {
        self.redirect_url_success = Some(url.into());
        self
    }

    pub fn with_redirect_url_canceled(mut self, url: impl Into<String>) -> Self {
        self.redirect_url_canceled = Some(url.into());
        self
    }

    pub fn with_metadata(mut self, key: impl Into<String>, value: impl ToString) -> Self {
        self.metadata.insert(key.into(), value.to_string());
        self
    }

    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.locale = Some(locale.into());
        self
    }

    pub fn with_billing_address(mut self, address: BillingAddress) -> Self {
        self.billing_address = Some(address);
        self
    }

    /// Take a percentage off the first payment of every product, such as `20` or `"12.5"`.
    pub fn with_percentage_discount(mut self, percentage: impl ToString, description: Option<&str>) -> Self {
        let mut discount = CheckoutDiscount::percentage(percentage);
        discount.description = description.map(str::to_owned);
        self.discounts.push(discount);
        self
    }

    /// Take a fixed EUR amount off, such as `Money::eur("10.00")`, on the same tax basis as the
    /// products' prices.
    pub fn with_amount_discount(mut self, amount: Money, description: Option<&str>) -> Self {
        let mut discount = CheckoutDiscount::amount(amount);
        discount.description = description.map(str::to_owned);
        self.discounts.push(discount);
        self
    }

    /// The request body [`create`](Self::create) sends.
    pub fn payload(&self) -> Result<CreateCheckout> {
        if self.items.is_empty() {
            return Err(Error::Incomplete("a checkout needs at least one product".into()));
        }
        let (success, canceled) =
            self.vatly.require_redirects(self.redirect_url_success.clone(), self.redirect_url_canceled.clone())?;
        let mut body = CreateCheckout::new(self.items.clone(), success, canceled);
        body.customer_id = self.profile.vatly_id.clone();
        body.metadata = (!self.metadata.is_empty()).then(|| self.metadata.clone());
        body.locale = self.locale.clone();
        body.billing_address = self.billing_address.clone();
        body.discounts = (!self.discounts.is_empty()).then(|| self.discounts.clone());
        Ok(body)
    }

    /// Create the checkout.
    pub async fn create(self) -> Result<Checkout> {
        let body = self.payload()?;
        Ok(self.vatly.api().checkouts().create(&body).await?)
    }
}

/// Builds a checkout that starts a subscription to one plan.
#[derive(Clone)]
#[must_use]
pub struct SubscriptionBuilder {
    checkout: CheckoutBuilder,
    plan_id: Option<String>,
    quantity: u32,
    trial_days: Option<u32>,
}

impl SubscriptionBuilder {
    pub(crate) fn new(checkout: CheckoutBuilder) -> Self {
        Self { checkout, plan_id: None, quantity: 1, trial_days: None }
    }

    pub fn to_plan(mut self, plan_id: impl Into<String>) -> Self {
        self.plan_id = Some(plan_id.into());
        self
    }

    pub fn with_quantity(mut self, quantity: u32) -> Self {
        self.quantity = quantity;
        self
    }

    /// A free trial of at least one day before the first charge.
    pub fn with_trial_days(mut self, days: u32) -> Result<Self> {
        if days < 1 {
            return Err(Error::InvalidArgument(format!("Trial length must be at least 1 day, got {days}.")));
        }
        self.trial_days = Some(days);
        Ok(self)
    }

    /// A trial until `ends_at`, rounded up to whole days.
    pub fn with_trial_ends_at(self, ends_at: Timestamp) -> Result<Self> {
        let seconds = ends_at.as_second() - Timestamp::now().as_second();
        if seconds <= 0 {
            return Err(Error::InvalidArgument("Trial end date must be in the future.".into()));
        }
        self.with_trial_days(u32::try_from((seconds + 86_399) / 86_400).unwrap_or(u32::MAX))
    }

    pub fn with_redirect_url_success(mut self, url: impl Into<String>) -> Self {
        self.checkout = self.checkout.with_redirect_url_success(url);
        self
    }

    pub fn with_redirect_url_canceled(mut self, url: impl Into<String>) -> Self {
        self.checkout = self.checkout.with_redirect_url_canceled(url);
        self
    }

    pub fn with_locale(mut self, locale: impl Into<String>) -> Self {
        self.checkout = self.checkout.with_locale(locale);
        self
    }

    pub fn with_metadata(mut self, key: impl Into<String>, value: impl ToString) -> Self {
        self.checkout = self.checkout.with_metadata(key, value);
        self
    }

    pub fn with_billing_address(mut self, address: BillingAddress) -> Self {
        self.checkout = self.checkout.with_billing_address(address);
        self
    }

    pub fn with_percentage_discount(mut self, percentage: impl ToString, description: Option<&str>) -> Self {
        self.checkout = self.checkout.with_percentage_discount(percentage, description);
        self
    }

    pub fn with_amount_discount(mut self, amount: Money, description: Option<&str>) -> Self {
        self.checkout = self.checkout.with_amount_discount(amount, description);
        self
    }

    /// The request body [`create`](Self::create) sends.
    pub fn payload(&self) -> Result<CreateCheckout> {
        self.checkout_with_plan()?.payload()
    }

    fn checkout_with_plan(&self) -> Result<CheckoutBuilder> {
        let plan_id = self.plan_id.clone().ok_or_else(|| Error::Incomplete("choose a plan with to_plan()".into()))?;
        let mut item = CheckoutProduct::new(plan_id).quantity(self.quantity);
        item.trial_days = self.trial_days;
        Ok(self.checkout.clone().with_item(item))
    }

    /// Create the checkout.
    pub async fn create(self) -> Result<Checkout> {
        self.checkout_with_plan()?.create().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Config, Wiring};

    fn vatly() -> Vatly {
        let mut config = Config::new("test_builder_key_abcdefghijk");
        config.default_redirect_url_success = Some("https://app.test/ok".into());
        config.default_redirect_url_canceled = Some("https://app.test/no".into());
        Vatly::new(Wiring::new(config)).unwrap()
    }

    #[test]
    fn a_subscription_checkout_carries_the_plan_trial_discount_and_defaults() {
        let body = vatly()
            .subscription_builder(CustomerProfile::vatly_id("customer_1"))
            .to_plan("plan_1")
            .with_quantity(3)
            .with_trial_days(14)
            .unwrap()
            .with_amount_discount(Money::eur("5.00"), Some("Welcome"))
            .with_metadata("team", 42)
            .payload()
            .unwrap();
        assert_eq!(
            serde_json::to_value(body).unwrap(),
            serde_json::json!({
                "products": [{"id": "plan_1", "quantity": 3, "trialDays": 14}],
                "redirectUrlSuccess": "https://app.test/ok",
                "redirectUrlCanceled": "https://app.test/no",
                "customerId": "customer_1",
                "metadata": {"team": "42"},
                "discounts": [{"description": "Welcome", "amount": {"value": "5.00", "currency": "EUR"}}],
            })
        );
    }

    #[test]
    fn incomplete_builders_fail_before_calling_the_api() {
        let vatly = vatly();
        assert!(matches!(
            vatly.subscription_builder(CustomerProfile::anonymous()).payload(),
            Err(Error::Incomplete(_))
        ));
        assert!(matches!(vatly.checkout_builder(CustomerProfile::anonymous()).payload(), Err(Error::Incomplete(_))));
        assert!(vatly.subscription_builder(CustomerProfile::anonymous()).with_trial_days(0).is_err());
        let past = Timestamp::now() - jiff::SignedDuration::from_secs(60);
        assert!(vatly.subscription_builder(CustomerProfile::anonymous()).with_trial_ends_at(past).is_err());
        let in_25h = Timestamp::now() + jiff::SignedDuration::from_hours(25);
        let builder =
            vatly.subscription_builder(CustomerProfile::anonymous()).to_plan("p").with_trial_ends_at(in_25h).unwrap();
        assert_eq!(builder.payload().unwrap().products[0].trial_days, Some(2));

        let no_defaults = Vatly::api_only("test_builder_key_abcdefghijk").unwrap();
        let err =
            no_defaults.checkout_builder(CustomerProfile::anonymous()).with_item(CheckoutProduct::new("p")).payload();
        assert!(matches!(err, Err(Error::Incomplete(m)) if m.contains("redirect")));
    }
}
