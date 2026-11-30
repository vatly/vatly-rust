use std::sync::Arc;
use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::endpoints;
use crate::error::{Error, Result};

const DEFAULT_ENDPOINT: &str = "https://api.vatly.com";
const API_VERSION: &str = "v1";

/// Generates an `Idempotency-Key` for a mutating request that has none.
pub trait IdempotencyKeyGenerator: Send + Sync + 'static {
    fn generate(&self) -> String;
}

/// 16 random URL-safe characters, as `vatly-api-php`'s default generator makes.
struct RandomKeys;

impl IdempotencyKeyGenerator for RandomKeys {
    fn generate(&self) -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("the operating system has no random number generator");
        bytes.iter().map(|b| ALPHABET[usize::from(b & 63)] as char).collect()
    }
}

impl<F: Fn() -> String + Send + Sync + 'static> IdempotencyKeyGenerator for F {
    fn generate(&self) -> String {
        self()
    }
}

/// Options of one request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RequestOptions {
    /// The `Idempotency-Key` to send instead of a generated one. Reuse it when you retry the same
    /// logical operation, so Vatly replays the first response instead of acting twice.
    pub idempotency_key: Option<String>,
}

impl RequestOptions {
    pub fn idempotency_key(key: impl Into<String>) -> Self {
        Self { idempotency_key: Some(key.into()) }
    }
}

/// A Vatly API client. Cloning it is cheap and shares the connection pool.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    http: reqwest::Client,
    api_key: String,
    endpoint: String,
    user_agent: String,
    keys: Option<Box<dyn IdempotencyKeyGenerator>>,
    max_retries: u32,
    retry_delay: Duration,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("endpoint", &self.inner.endpoint)
            .field("testmode", &self.is_testmode())
            .finish_non_exhaustive()
    }
}

/// Builds a [`Client`].
pub struct ClientBuilder {
    api_key: String,
    endpoint: String,
    version_strings: Vec<String>,
    keys: Option<Box<dyn IdempotencyKeyGenerator>>,
    http: Option<reqwest::Client>,
    timeout: Duration,
    connect_timeout: Duration,
    max_retries: u32,
    retry_delay: Duration,
}

impl ClientBuilder {
    /// Send requests to another API host, such as a local mock. It must use `https`, except
    /// on localhost.
    pub fn api_endpoint(mut self, url: impl Into<String>) -> Self {
        self.endpoint = url.into();
        self
    }

    /// Add a `name/version` to the `User-Agent`, as integrations built on this client do.
    pub fn version_string(mut self, version: impl AsRef<str>) -> Self {
        self.version_strings.push(sanitize(version.as_ref()));
        self
    }

    /// Replace the generator of `Idempotency-Key` headers.
    pub fn idempotency_keys(mut self, generator: impl IdempotencyKeyGenerator) -> Self {
        self.keys = Some(Box::new(generator));
        self
    }

    /// Send mutating requests without a generated `Idempotency-Key`. Per-request keys are
    /// still sent.
    pub fn without_idempotency_keys(mut self) -> Self {
        self.keys = None;
        self
    }

    /// Use a `reqwest` client of your own, such as one with a proxy. The timeouts below then
    /// do not apply.
    pub fn http_client(mut self, client: reqwest::Client) -> Self {
        self.http = Some(client);
        self
    }

    /// The whole request's timeout. Default: 10 seconds.
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The connect timeout. Default: 2 seconds.
    pub fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.connect_timeout = timeout;
        self
    }

    /// How often to retry a request whose connection could not be made, waiting one more
    /// `delay` before each retry. Requests that reached Vatly are never retried. Default: 5
    /// retries, 1 second apart and growing.
    pub fn connect_retries(mut self, retries: u32, delay: Duration) -> Self {
        self.max_retries = retries;
        self.retry_delay = delay;
        self
    }

    pub fn build(self) -> Result<Client> {
        let api_key = self.api_key.trim().to_owned();
        if !is_valid_api_key(&api_key) {
            return Err(Error::Config(
                "Invalid API key. An API key must start with 'test_' or 'live_' and must be at least 18 characters long."
                    .into(),
            ));
        }
        let endpoint = validate_endpoint(&self.endpoint)?;

        let http = match self.http {
            Some(http) => http,
            None => reqwest::Client::builder()
                .timeout(self.timeout)
                .connect_timeout(self.connect_timeout)
                .https_only(!is_loopback(&endpoint))
                .build()?,
        };

        let mut agent = vec![
            format!("vatly/vatly-api-rust/{}", env!("CARGO_PKG_VERSION")),
            "Rust".to_owned(),
            "reqwest".to_owned(),
        ];
        agent.extend(self.version_strings);

        Ok(Client {
            inner: Arc::new(Inner {
                http,
                api_key,
                endpoint,
                user_agent: agent.join(" "),
                keys: self.keys,
                max_retries: self.max_retries,
                retry_delay: self.retry_delay,
            }),
        })
    }
}

fn sanitize(value: &str) -> String {
    value.replace([' ', '\t', '\n', '\r'], "-")
}

fn is_valid_api_key(key: &str) -> bool {
    let rest = key.strip_prefix("live_").or_else(|| key.strip_prefix("test_"));
    rest.is_some_and(|rest| rest.len() >= 18 && rest.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '|'))
}

fn is_loopback(endpoint: &str) -> bool {
    url::Url::parse(endpoint).ok().is_some_and(|url| match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    })
}

fn validate_endpoint(endpoint: &str) -> Result<String> {
    let endpoint = endpoint.trim().trim_end_matches('/').to_owned();
    let scheme = url::Url::parse(&endpoint).map(|url| url.scheme().to_owned()).unwrap_or_default();
    if scheme == "https" || (scheme == "http" && is_loopback(&endpoint)) {
        Ok(endpoint)
    } else {
        Err(Error::Config(format!(
            "Invalid API endpoint: '{endpoint}'. The API endpoint must use https, except for localhost."
        )))
    }
}

fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(seconds) = value.parse() {
        return Some(seconds);
    }
    let at = jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(value).ok()?;
    Some(at.as_second().saturating_sub(jiff::Timestamp::now().as_second()).max(0) as u64)
}

impl Client {
    /// A client for `api_key`, which starts with `test_` or `live_`.
    pub fn new(api_key: impl Into<String>) -> Result<Self> {
        Self::builder(api_key).build()
    }

    pub fn builder(api_key: impl Into<String>) -> ClientBuilder {
        ClientBuilder {
            api_key: api_key.into(),
            endpoint: DEFAULT_ENDPOINT.to_owned(),
            version_strings: Vec::new(),
            keys: Some(Box::new(RandomKeys)),
            http: None,
            timeout: Duration::from_secs(10),
            connect_timeout: Duration::from_secs(2),
            max_retries: 5,
            retry_delay: Duration::from_secs(1),
        }
    }

    /// Whether the API key is a test key. Test keys only see test-mode resources.
    pub fn is_testmode(&self) -> bool {
        self.inner.api_key.starts_with("test_")
    }

    pub fn api_endpoint(&self) -> &str {
        &self.inner.endpoint
    }

    pub fn api_version(&self) -> &'static str {
        API_VERSION
    }

    pub fn user_agent(&self) -> &str {
        &self.inner.user_agent
    }

    pub fn checkouts(&self) -> endpoints::Checkouts<'_> {
        endpoints::Checkouts::new(self)
    }

    pub fn customers(&self) -> endpoints::Customers<'_> {
        endpoints::Customers::new(self)
    }

    pub fn one_off_products(&self) -> endpoints::OneOffProducts<'_> {
        endpoints::OneOffProducts::new(self)
    }

    pub fn subscription_plans(&self) -> endpoints::SubscriptionPlans<'_> {
        endpoints::SubscriptionPlans::new(self)
    }

    pub fn orders(&self) -> endpoints::Orders<'_> {
        endpoints::Orders::new(self)
    }

    pub fn refunds(&self) -> endpoints::Refunds<'_> {
        endpoints::Refunds::new(self)
    }

    pub fn chargebacks(&self) -> endpoints::Chargebacks<'_> {
        endpoints::Chargebacks::new(self)
    }

    pub fn subscriptions(&self) -> endpoints::Subscriptions<'_> {
        endpoints::Subscriptions::new(self)
    }

    pub fn webhook_endpoints(&self) -> endpoints::WebhookEndpoints<'_> {
        endpoints::WebhookEndpoints::new(self)
    }

    pub fn webhook_events(&self) -> endpoints::WebhookEvents<'_> {
        endpoints::WebhookEvents::new(self)
    }

    /// Endpoints that only work with a test key, such as simulating a payment.
    pub fn test_helpers(&self) -> endpoints::TestHelpers<'_> {
        endpoints::TestHelpers::new(self)
    }

    /// Send a request and decode its JSON response.
    pub async fn request<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        query: Option<&(impl Serialize + ?Sized)>,
        body: Option<&(impl Serialize + ?Sized)>,
        options: &RequestOptions,
    ) -> Result<T> {
        let (status, bytes) = self.send(method, path, query, body, options).await?;
        if bytes.is_empty() {
            return Err(Error::Config(format!("No response body found (HTTP status {status}).")));
        }
        serde_json::from_slice(&bytes).map_err(|source| Error::Decode { status, source })
    }

    /// Send a request whose success has no body, such as `204 No Content`.
    pub async fn request_empty(
        &self,
        method: Method,
        path: &str,
        query: Option<&(impl Serialize + ?Sized)>,
        body: Option<&(impl Serialize + ?Sized)>,
        options: &RequestOptions,
    ) -> Result<()> {
        self.send(method, path, query, body, options).await.map(|_| ())
    }

    async fn send(
        &self,
        method: Method,
        path: &str,
        query: Option<&(impl Serialize + ?Sized)>,
        body: Option<&(impl Serialize + ?Sized)>,
        options: &RequestOptions,
    ) -> Result<(u16, Vec<u8>)> {
        let inner = &self.inner;
        let mut url = url::Url::parse(&format!("{}/{API_VERSION}/{}", inner.endpoint, path.trim_start_matches('/')))
            .map_err(|e| Error::Config(format!("invalid request URL: {e}")))?;
        if let Some(query) = query {
            append_query(&mut url, query)?;
        }
        let body = body.map(serde_json::to_vec).transpose().map_err(|e| Error::Config(e.to_string()))?;

        // One key for every attempt, so a retried request is replayed rather than repeated.
        let idempotency_key = if matches!(method, Method::POST | Method::PATCH | Method::DELETE) {
            options.idempotency_key.clone().or_else(|| inner.keys.as_ref().map(|keys| keys.generate()))
        } else {
            None
        };

        let mut attempt = 0;
        let response = loop {
            let mut request = inner
                .http
                .request(method.clone(), url.clone())
                .bearer_auth(&inner.api_key)
                .header(reqwest::header::ACCEPT, "application/json")
                .header(reqwest::header::USER_AGENT, &inner.user_agent)
                .header("X-Vatly-Client-Info", format!("{} {}", std::env::consts::OS, std::env::consts::ARCH));
            if let Some(key) = &idempotency_key {
                request = request.header("Idempotency-Key", key);
            }
            if let Some(body) = &body {
                request = request.header(reqwest::header::CONTENT_TYPE, "application/json").body(body.clone());
            }
            match request.send().await {
                Ok(response) => break response,
                Err(error) if error.is_connect() && attempt < inner.max_retries => {
                    attempt += 1;
                    tokio::time::sleep(inner.retry_delay * attempt).await;
                }
                Err(error) => return Err(error.into()),
            }
        };

        let status = response.status();
        let retry_after = retry_after(response.headers());
        let bytes = response.bytes().await?.to_vec();

        if status.as_u16() >= 400 {
            return Err(Error::from_response(
                status.as_u16(),
                String::from_utf8_lossy(&bytes).into_owned(),
                retry_after,
            ));
        }
        if !bytes.is_empty() && status != StatusCode::NO_CONTENT {
            // The API reports some errors in an `error` member of a successful status.
            if let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                if map.contains_key("error") {
                    return Err(Error::from_response(
                        status.as_u16(),
                        String::from_utf8_lossy(&bytes).into_owned(),
                        retry_after,
                    ));
                }
            }
        }
        Ok((status.as_u16(), bytes))
    }
}

fn append_query(url: &mut url::Url, query: &(impl Serialize + ?Sized)) -> Result<()> {
    let value = serde_json::to_value(query).map_err(|e| Error::Config(e.to_string()))?;
    let serde_json::Value::Object(pairs) = value else {
        return Err(Error::Config("query parameters must be a struct or map".into()));
    };
    if pairs.is_empty() {
        return Ok(());
    }
    let mut serializer = url.query_pairs_mut();
    for (key, value) in pairs {
        match value {
            serde_json::Value::Null => {}
            serde_json::Value::String(s) => {
                serializer.append_pair(&key, &s);
            }
            other => {
                serializer.append_pair(&key, &other.to_string());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_keys_are_checked_like_the_php_client_does() {
        assert!(is_valid_api_key("test_abcdefghijklmnopqr"));
        assert!(is_valid_api_key("live_abc|def_ghijklmnopqrst"));
        assert!(!is_valid_api_key("test_short"));
        assert!(!is_valid_api_key("prod_abcdefghijklmnopqr"));
        assert!(!is_valid_api_key("test_abcdefghijklmnop qr"));
        assert!(Client::new("  test_abcdefghijklmnopqr  ").unwrap().is_testmode());
    }

    #[test]
    fn only_localhost_may_use_plain_http() {
        let build = |endpoint: &str| Client::builder("test_abcdefghijklmnopqr").api_endpoint(endpoint).build();
        assert_eq!(build("https://api.vatly.com/").unwrap().api_endpoint(), "https://api.vatly.com");
        assert!(build("http://127.0.0.1:8080").is_ok());
        assert!(build("http://localhost:8080").is_ok());
        assert!(build("http://[::1]:8080").is_ok());
        assert!(build("http://api.vatly.com").is_err());
        assert!(build("http://localhost.evil.com").is_err());
        assert!(build("ftp://localhost").is_err());
    }

    #[test]
    fn generated_idempotency_keys_are_unique() {
        let a = RandomKeys.generate();
        assert_eq!(a.len(), 16);
        assert_ne!(a, RandomKeys.generate());
    }
}
