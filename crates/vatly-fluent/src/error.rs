/// A `Result` whose error is [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// An error from a Fluent flow.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The Vatly API or client failed. The source keeps the status and validation messages.
    #[error(transparent)]
    Api(#[from] vatly_api::Error),
    /// A builder is missing something the API needs, such as a product or redirect URL.
    #[error("incomplete information: {0}")]
    Incomplete(String),
    /// A builder got a value the API would refuse, such as a trial in the past.
    #[error("{0}")]
    InvalidArgument(String),
    /// The host customer is already bound to another Vatly customer.
    #[error("host customer {host_customer_id} is already bound to Vatly customer {vatly_customer_id}")]
    CustomerAlreadyBound { host_customer_id: String, vatly_customer_id: String },
    /// No webhook secret is configured. Answer `503`, so Vatly retries once it is set.
    #[error("no Vatly webhook secret is configured")]
    WebhookSecretNotConfigured,
    /// The webhook signature is missing or wrong. Answer `403`.
    #[error("invalid webhook signature")]
    InvalidWebhookSignature,
    /// A test-mode webhook reached a live application, or the reverse.
    #[error("the webhook is for {} mode, but this application runs in the other mode", if *.testmode { "test" } else { "live" })]
    WebhookModeMismatch { testmode: bool },
    /// Your storage failed. Return an error from a webhook handler so Vatly retries the delivery.
    #[error("storage failed: {0}")]
    Storage(#[source] Box<dyn std::error::Error + Send + Sync>),
}

impl Error {
    /// Wrap a storage error from your repository.
    pub fn storage(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self::Storage(error.into())
    }
}
