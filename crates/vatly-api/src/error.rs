use std::collections::BTreeMap;

/// A `Result` whose error is [`Error`].
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// What kind of error response the Vatly API sent, from its HTTP status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ApiErrorKind {
    /// 401: the API key is missing or wrong.
    Authentication,
    /// 403: the key may not do this.
    Forbidden,
    /// 404: the resource does not exist for this key and mode.
    NotFound,
    /// 409: an idempotency or state conflict.
    Conflict,
    /// 422: the request failed validation; see [`Error::validation_errors`].
    Validation,
    /// 429: too many requests; see [`Error::retry_after`].
    RateLimit,
    /// 503: Vatly could not handle the request just now, such as `code: service_unavailable`
    /// or paused checkout creation. It was answered before processing, so nothing was done:
    /// resend the same request with the same `Idempotency-Key` after [`Error::retry_after`].
    ServiceUnavailable,
    /// Any other error status.
    Other,
}

impl ApiErrorKind {
    fn from_status(status: u16) -> Self {
        match status {
            401 => Self::Authentication,
            403 => Self::Forbidden,
            404 => Self::NotFound,
            409 => Self::Conflict,
            422 => Self::Validation,
            429 => Self::RateLimit,
            503 => Self::ServiceUnavailable,
            _ => Self::Other,
        }
    }
}

/// An error response from the API.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApiError {
    pub kind: ApiErrorKind,
    pub status: u16,
    /// The API's `message`, or a generic one naming the status.
    pub message: String,
    /// The API's machine-readable `code`, such as `service_unavailable`. An open list: compare
    /// it as a string and ignore values you do not know.
    pub code: Option<String>,
    pub details: serde_json::Map<String, serde_json::Value>,
    /// Field validation messages of a `422` response, keyed by field.
    pub errors: BTreeMap<String, Vec<String>>,
    /// Seconds to wait before retrying, from a `Retry-After` header.
    pub retry_after: Option<u64>,
    /// The raw response body.
    pub body: String,
}

/// An error from the client, the API, or webhook verification.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The API answered with an error status.
    #[error("{}", .0.message)]
    Api(Box<ApiError>),
    /// The client is configured wrongly, such as with a malformed API key or a plain-http
    /// endpoint that is not localhost.
    #[error("{0}")]
    Config(String),
    /// The request could not be sent or the response could not be read.
    #[error("unable to reach Vatly: {0}")]
    Transport(#[from] reqwest::Error),
    /// The response body was not the JSON the API documents.
    #[error("unable to decode the Vatly API response (HTTP status {status}): {source}")]
    Decode {
        status: u16,
        #[source]
        source: serde_json::Error,
    },
    /// No webhook secret is configured, so every delivery is refused. Answer `503` so Vatly
    /// retries once the secret is set.
    #[error("no Vatly webhook secret is configured")]
    WebhookSecretNotConfigured,
    /// The webhook signature is missing, malformed, outside the tolerance window, or wrong.
    #[error("invalid webhook signature: {0}")]
    InvalidSignature(&'static str),
    /// The webhook payload is signed but not a valid delivery.
    #[error("invalid webhook payload: {0}")]
    InvalidPayload(String),
}

impl Error {
    pub(crate) fn from_response(status: u16, body: String, retry_after: Option<u64>) -> Self {
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        let message = parsed
            .get("message")
            .or_else(|| parsed.get("error").and_then(|e| e.get("message")))
            .and_then(|m| m.as_str())
            .filter(|m| !m.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| format!("The Vatly API responded with HTTP status {status}."));
        let code = parsed.get("code").and_then(|c| c.as_str()).filter(|c| !c.is_empty()).map(str::to_owned);
        let details = parsed.get("details").and_then(|d| d.as_object()).cloned().unwrap_or_default();
        let errors = parsed
            .get("errors")
            .and_then(|e| e.as_object())
            .map(|fields| {
                fields
                    .iter()
                    .map(|(field, messages)| {
                        let messages = match messages {
                            serde_json::Value::Array(items) => {
                                items.iter().filter_map(|m| m.as_str().map(str::to_owned)).collect()
                            }
                            serde_json::Value::String(m) => vec![m.clone()],
                            _ => Vec::new(),
                        };
                        (field.clone(), messages)
                    })
                    .collect()
            })
            .unwrap_or_default();

        Self::Api(Box::new(ApiError {
            kind: ApiErrorKind::from_status(status),
            status,
            message,
            code,
            details,
            errors,
            retry_after,
            body,
        }))
    }

    /// The HTTP status of an API error.
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Api(error) => Some(error.status),
            Self::Decode { status, .. } => Some(*status),
            _ => None,
        }
    }

    /// The kind of an API error.
    pub fn kind(&self) -> Option<ApiErrorKind> {
        match self {
            Self::Api(error) => Some(error.kind),
            _ => None,
        }
    }

    /// Field validation messages of a `422` response, keyed by field.
    pub fn validation_errors(&self) -> Option<&BTreeMap<String, Vec<String>>> {
        match self {
            Self::Api(error) => Some(&error.errors),
            _ => None,
        }
    }

    /// Seconds to wait before retrying, from a `Retry-After` header.
    pub fn retry_after(&self) -> Option<u64> {
        match self {
            Self::Api(error) => error.retry_after,
            _ => None,
        }
    }

    /// The API's machine-readable error `code`, such as `service_unavailable`.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Api(error) => error.code.as_deref(),
            _ => None,
        }
    }

    /// Whether the API says the exact same request, with the same `Idempotency-Key`, may be
    /// sent again after [`Error::retry_after`]: a `429`, a `503`, or a `409` whose
    /// `details.idempotency_outcome` is `in_progress`. Never retry other errors automatically;
    /// a `409` with outcome `unknown` or a `500` may already have taken effect.
    pub fn is_retryable(&self) -> bool {
        let Self::Api(error) = self else { return false };
        match error.kind {
            ApiErrorKind::RateLimit | ApiErrorKind::ServiceUnavailable => true,
            ApiErrorKind::Conflict => {
                error.details.get("idempotency_outcome").and_then(|o| o.as_str()) == Some("in_progress")
            }
            _ => false,
        }
    }

    /// Whether this is an API error of the given kind.
    pub fn is(&self, kind: ApiErrorKind) -> bool {
        self.kind() == Some(kind)
    }
}
