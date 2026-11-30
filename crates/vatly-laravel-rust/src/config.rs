use laravel::config::Env;

/// The `vatly` config section, read from the environment. Replace it in a config callback,
/// such as `config.section_mut::<VatlyConfig>().register_routes = false`.
#[derive(Clone, Default)]
pub struct VatlyConfig {
    /// `VATLY_KEY`: a `test_` or `live_` API key; its prefix decides the mode.
    pub api_key: String,
    /// `VATLY_API_URL`, default `https://api.vatly.com`.
    pub api_url: String,
    /// `VATLY_WEBHOOK_SECRET`. Webhooks are refused with `503` until it is set.
    pub webhook_secret: String,
    /// `VATLY_WEBHOOK_CALLS_RETENTION_DAYS`, default 30. `0` keeps every delivery.
    pub webhook_calls_retention_days: u32,
    /// `VATLY_REDIRECT_URL_SUCCESS`, used when a checkout sets none.
    pub redirect_url_success: Option<String>,
    /// `VATLY_REDIRECT_URL_CANCELED`, used when a checkout sets none.
    pub redirect_url_canceled: Option<String>,
    /// Register `POST /webhooks/vatly`. Turn off to mount [`handle_webhook`](crate::handle_webhook)
    /// on a route of your own.
    pub register_routes: bool,
}

impl std::fmt::Debug for VatlyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VatlyConfig")
            .field("api_key", &if self.api_key.is_empty() { "[empty]" } else { "[set]" })
            .field("api_url", &self.api_url)
            .field("webhook_secret", &if self.webhook_secret.is_empty() { "[empty]" } else { "[set]" })
            .field("webhook_calls_retention_days", &self.webhook_calls_retention_days)
            .field("register_routes", &self.register_routes)
            .finish_non_exhaustive()
    }
}

impl VatlyConfig {
    pub(crate) fn from_env(env: &Env) -> Self {
        Self {
            api_key: env.get("VATLY_KEY").unwrap_or_default(),
            api_url: env.get("VATLY_API_URL").unwrap_or_else(|| "https://api.vatly.com".into()),
            webhook_secret: env.get("VATLY_WEBHOOK_SECRET").unwrap_or_default(),
            webhook_calls_retention_days: env.get("VATLY_WEBHOOK_CALLS_RETENTION_DAYS").unwrap_or(30),
            redirect_url_success: env.get("VATLY_REDIRECT_URL_SUCCESS"),
            redirect_url_canceled: env.get("VATLY_REDIRECT_URL_CANCELED"),
            register_routes: true,
        }
    }

    pub(crate) fn fluent(&self) -> vatly_fluent::Config {
        let mut config = vatly_fluent::Config::new(self.api_key.trim());
        config.api_url = Some(self.api_url.clone());
        config.webhook_secret = Some(self.webhook_secret.clone());
        config.default_redirect_url_success = self.redirect_url_success.clone();
        config.default_redirect_url_canceled = self.redirect_url_canceled.clone();
        config.version_strings = vec![format!("vatly/vatly-laravel-rust/{}", env!("CARGO_PKG_VERSION"))];
        config
    }
}
