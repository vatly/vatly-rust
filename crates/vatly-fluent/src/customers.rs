use vatly_api::types::{CreateCustomer, CreatePortalSession, Customer, ListParams, PortalSession, UpdateCustomer};

use crate::{Error, Result, Vatly};

/// Who a checkout or customer is for. It is input, not a stored customer: giving a builder only
/// an email does not create or bind a customer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerProfile {
    pub vatly_id: Option<String>,
    pub email: Option<String>,
    pub name: Option<String>,
}

impl CustomerProfile {
    /// No customer: Vatly creates one when the checkout is paid.
    pub fn anonymous() -> Self {
        Self::default()
    }

    /// An existing Vatly customer.
    pub fn vatly_id(id: impl Into<String>) -> Self {
        Self { vatly_id: Some(id.into()), ..Self::default() }
    }

    /// Details for creating a customer.
    pub fn new(email: impl Into<String>, name: Option<&str>) -> Self {
        Self { vatly_id: None, email: Some(email.into()), name: name.map(str::to_owned) }
    }

    fn payload(&self) -> Result<CreateCustomer> {
        let email = self.email.clone().ok_or_else(|| Error::Incomplete("a customer needs an email".into()))?;
        Ok(CreateCustomer { email, name: self.name.clone(), metadata: None })
    }
}

/// Creates Vatly customers and binds them to your own customer IDs.
pub struct CustomerService {
    vatly: Vatly,
}

impl CustomerService {
    pub(crate) fn new(vatly: Vatly) -> Self {
        Self { vatly }
    }

    /// Create a Vatly customer and bind it to `host_customer_id`. Fails when that host customer
    /// is already bound.
    pub async fn create_for(&self, host_customer_id: &str, profile: &CustomerProfile) -> Result<Customer> {
        let bindings = &self.vatly.wiring().customer_bindings;
        if let Some(existing) = bindings.vatly_customer_id_for(host_customer_id).await? {
            return Err(Error::CustomerAlreadyBound {
                host_customer_id: host_customer_id.into(),
                vatly_customer_id: existing,
            });
        }
        let customer = self.vatly.api().customers().create(&profile.payload()?).await?;
        bindings.bind(&customer.id, host_customer_id).await?;
        Ok(customer)
    }

    /// Create a Vatly customer that is not bound to a host customer yet.
    pub async fn create_unattributed(&self, profile: &CustomerProfile) -> Result<Customer> {
        let customer = self.vatly.api().customers().create(&profile.payload()?).await?;
        self.vatly.wiring().customer_bindings.record(&customer.id).await?;
        Ok(customer)
    }

    /// Bind an existing Vatly customer to `host_customer_id`.
    pub async fn attribute(&self, vatly_customer_id: &str, host_customer_id: &str) -> Result<()> {
        let bindings = &self.vatly.wiring().customer_bindings;
        if let Some(existing) = bindings.vatly_customer_id_for(host_customer_id).await? {
            if existing != vatly_customer_id {
                return Err(Error::CustomerAlreadyBound {
                    host_customer_id: host_customer_id.into(),
                    vatly_customer_id: existing,
                });
            }
        }
        bindings.bind(vatly_customer_id, host_customer_id).await
    }

    /// The Vatly customer bound to `host_customer_id`, fetched live.
    pub async fn find_by_host_customer_id(&self, host_customer_id: &str) -> Result<Option<Customer>> {
        match self.vatly.wiring().customer_bindings.vatly_customer_id_for(host_customer_id).await? {
            Some(id) => Ok(Some(self.vatly.api().customers().get(&id).await?)),
            None => Ok(None),
        }
    }

    pub async fn find_by_vatly_customer_id(&self, vatly_customer_id: &str) -> Result<Customer> {
        Ok(self.vatly.api().customers().get(vatly_customer_id).await?)
    }

    /// The first customer with this email, within the key's storefront and mode.
    pub async fn find_one_by_email(&self, email: &str) -> Result<Option<Customer>> {
        let page = self.vatly.api().customers().list_by_email(email, &ListParams::limit(1)).await?;
        Ok(page.data.into_iter().next())
    }

    pub async fn update(&self, vatly_customer_id: &str, data: &UpdateCustomer) -> Result<Customer> {
        Ok(self.vatly.api().customers().update(vatly_customer_id, data).await?)
    }

    /// A portal session where the customer manages invoices and payment methods.
    pub async fn portal_session(&self, vatly_customer_id: &str, return_url: Option<&str>) -> Result<PortalSession> {
        let body = CreatePortalSession { return_url: return_url.map(str::to_owned) };
        Ok(self.vatly.api().customers().create_portal_session(vatly_customer_id, &body).await?)
    }

    /// Your customer ID for a Vatly customer, when bound.
    pub async fn host_customer_id_for(&self, vatly_customer_id: &str) -> Result<Option<String>> {
        self.vatly.wiring().customer_bindings.host_customer_id_for(vatly_customer_id).await
    }
}
