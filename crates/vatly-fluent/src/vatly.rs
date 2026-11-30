use std::sync::Arc;

use vatly_api::Client;

use crate::builders::{CheckoutBuilder, SubscriptionBuilder};
use crate::customers::{CustomerProfile, CustomerService};
use crate::handles::{OrderHandle, SubscriptionHandle};
use crate::memory;
use crate::storage::*;
use crate::webhooks::WebhookProcessor;
use crate::{Error, Result};

/// What Fluent needs to know about your Vatly account.
#[derive(Clone, Default)]
pub struct Config {
    /// Starts with `test_` or `live_`; the prefix decides the mode.
    pub api_key: String,
    /// Default `https://api.vatly.com`. Plain http only on localhost.
    pub api_url: Option<String>,
    /// The endpoint's signing secret. Webhooks are refused until it is set.
    pub webhook_secret: Option<String>,
    /// Used when a builder sets no redirect URL.
    pub default_redirect_url_success: Option<String>,
    pub default_redirect_url_canceled: Option<String>,
    /// Added to the API client's `User-Agent`, such as `vatly/vatly-laravel-rust/0.1.0`.
    pub version_strings: Vec<String>,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("api_key", &self.api_key.get(..5).map(|prefix| format!("{prefix}…")))
            .field("api_url", &self.api_url)
            .field("webhook_secret", &self.webhook_secret.as_ref().map(|_| "[set]"))
            .finish_non_exhaustive()
    }
}

impl Config {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self { api_key: api_key.into(), ..Self::default() }
    }

    /// Whether the key is a test key.
    pub fn is_testmode(&self) -> bool {
        self.api_key.trim().starts_with("test_")
    }
}

/// The storage and listeners Fluent works with. Every part defaults to in-memory storage and no
/// listeners, so set the ones your application persists.
#[derive(Clone)]
pub struct Wiring {
    pub config: Config,
    pub subscriptions: Arc<dyn SubscriptionRepository>,
    pub orders: Arc<dyn OrderRepository>,
    pub customer_bindings: Arc<dyn CustomerBindingRepository>,
    pub webhook_calls: Arc<dyn WebhookCallRepository>,
    pub events: Arc<dyn EventDispatcher>,
    /// Refunds and chargebacks are stored only when this is set.
    pub reversals: Option<Arc<dyn ReversalRepository>>,
}

impl Wiring {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            subscriptions: Arc::new(memory::MemorySubscriptions::default()),
            orders: Arc::new(memory::MemoryOrders::default()),
            customer_bindings: Arc::new(memory::MemoryCustomerBindings::default()),
            webhook_calls: Arc::new(memory::MemoryWebhookCalls::default()),
            events: Arc::new(NullEventDispatcher),
            reversals: None,
        }
    }

    pub fn subscriptions(mut self, repository: Arc<dyn SubscriptionRepository>) -> Self {
        self.subscriptions = repository;
        self
    }

    pub fn orders(mut self, repository: Arc<dyn OrderRepository>) -> Self {
        self.orders = repository;
        self
    }

    pub fn customer_bindings(mut self, repository: Arc<dyn CustomerBindingRepository>) -> Self {
        self.customer_bindings = repository;
        self
    }

    pub fn webhook_calls(mut self, repository: Arc<dyn WebhookCallRepository>) -> Self {
        self.webhook_calls = repository;
        self
    }

    pub fn events(mut self, dispatcher: Arc<dyn EventDispatcher>) -> Self {
        self.events = dispatcher;
        self
    }

    pub fn reversals(mut self, repository: Arc<dyn ReversalRepository>) -> Self {
        self.reversals = Some(repository);
        self
    }
}

/// Fluent's entry point. Cloning it is cheap.
#[derive(Clone)]
pub struct Vatly {
    wiring: Wiring,
    client: Client,
}

impl Vatly {
    /// Build Fluent from its wiring. Fails when the API key or URL is invalid.
    pub fn new(wiring: Wiring) -> Result<Self> {
        let config = &wiring.config;
        let mut builder = Client::builder(&config.api_key)
            .version_string(format!("vatly/vatly-fluent-rust/{}", env!("CARGO_PKG_VERSION")));
        for version in &config.version_strings {
            builder = builder.version_string(version);
        }
        if let Some(url) = &config.api_url {
            builder = builder.api_endpoint(url);
        }
        Ok(Self { client: builder.build()?, wiring })
    }

    /// Fluent with only an API key: builders and API calls, with in-memory storage.
    pub fn api_only(api_key: impl Into<String>) -> Result<Self> {
        Self::new(Wiring::new(Config::new(api_key)))
    }

    pub fn wiring(&self) -> &Wiring {
        &self.wiring
    }

    pub fn config(&self) -> &Config {
        &self.wiring.config
    }

    /// The underlying API client, for any endpoint Fluent does not wrap.
    pub fn api(&self) -> &Client {
        &self.client
    }

    pub fn is_testmode(&self) -> bool {
        self.client.is_testmode()
    }

    /// A checkout for one-off products, plans, or both.
    pub fn checkout_builder(&self, profile: CustomerProfile) -> CheckoutBuilder {
        CheckoutBuilder::new(self.clone(), profile)
    }

    /// A checkout that starts a subscription.
    pub fn subscription_builder(&self, profile: CustomerProfile) -> SubscriptionBuilder {
        SubscriptionBuilder::new(self.checkout_builder(profile))
    }

    /// Create, find, and bind Vatly customers.
    pub fn customers(&self) -> CustomerService {
        CustomerService::new(self.clone())
    }

    /// Actions on a locally stored subscription that keep the local record in step.
    pub fn subscription(&self, subscription: SubscriptionRecord) -> SubscriptionHandle {
        SubscriptionHandle::new(self.clone(), subscription)
    }

    /// Find a local subscription by its Vatly ID and act on it.
    pub async fn find_subscription(&self, vatly_id: &str) -> Result<Option<SubscriptionHandle>> {
        Ok(self.wiring.subscriptions.find_by_vatly_id(vatly_id).await?.map(|s| self.subscription(s)))
    }

    /// Live reads of a locally stored order, such as its refunds.
    pub fn order(&self, order: OrderRecord) -> OrderHandle {
        OrderHandle::new(self.clone(), order)
    }

    /// The Vatly customer of a checkout, once it has one.
    pub async fn customer_id_from_checkout(&self, checkout_id: &str) -> Result<Option<String>> {
        Ok(self.client.checkouts().get(checkout_id).await?.customer_id)
    }

    /// Bind the customer who paid an anonymous checkout to your customer. Returns `false` when the
    /// checkout has no customer yet.
    pub async fn claim_customer_from_checkout(&self, checkout_id: &str, host_customer_id: &str) -> Result<bool> {
        match self.customer_id_from_checkout(checkout_id).await? {
            Some(vatly_customer_id) => {
                self.customers().attribute(&vatly_customer_id, host_customer_id).await?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// Verifies, records and applies webhooks.
    pub fn webhook_processor(&self) -> WebhookProcessor {
        WebhookProcessor::new(self.wiring.clone())
    }

    pub(crate) fn require_redirects(
        &self,
        success: Option<String>,
        canceled: Option<String>,
    ) -> Result<(String, String)> {
        let config = &self.wiring.config;
        let success = success.or_else(|| config.default_redirect_url_success.clone());
        let canceled = canceled.or_else(|| config.default_redirect_url_canceled.clone());
        match (success, canceled) {
            (Some(success), Some(canceled)) => Ok((success, canceled)),
            _ => Err(Error::Incomplete("a checkout needs a success and a canceled redirect URL".into())),
        }
    }
}
