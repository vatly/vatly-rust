use laravel::axum::body::Bytes;
use laravel::axum::http::{HeaderMap, StatusCode};
use vatly_fluent::{Error, Vatly};

/// Where the provider registers the webhook route.
pub const WEBHOOK_PATH: &str = "/webhooks/vatly";

/// The webhook route's handler. Answers like `vatly-laravel`'s controller: `201` once handled,
/// `503` while the API key or secret is not configured (so Vatly retries), `403` for a bad
/// signature or the other mode's delivery, and `500` when storage fails (so Vatly retries).
pub async fn handle_webhook(headers: HeaderMap, body: Bytes) -> (StatusCode, &'static str) {
    let Ok(vatly) = laravel::resolve::<Vatly>().await else {
        tracing::error!(
            "Vatly webhook refused: VATLY_KEY is missing or not a valid Vatly API key. It must start with 'test_' or 'live_'."
        );
        return (StatusCode::SERVICE_UNAVAILABLE, "api_key_invalid");
    };
    let signature =
        headers.get(vatly_api::webhooks::SIGNATURE_HEADER).and_then(|value| value.to_str().ok()).unwrap_or_default();

    match vatly.webhook_processor().handle(&body, signature).await {
        Ok(webhook) => {
            tracing::debug!(id = %webhook.id, event = %webhook.event_name, entity = %webhook.entity_id, "Vatly webhook handled");
            (StatusCode::CREATED, "")
        }
        Err(Error::WebhookSecretNotConfigured) => {
            tracing::error!(
                "Vatly webhook refused: VATLY_WEBHOOK_SECRET is not set. Copy the signing secret from your Vatly dashboard."
            );
            (StatusCode::SERVICE_UNAVAILABLE, "webhook_secret_not_configured")
        }
        Err(Error::InvalidWebhookSignature) => (StatusCode::FORBIDDEN, ""),
        Err(Error::WebhookModeMismatch { testmode }) => {
            tracing::warn!(testmode, "Vatly webhook refused: it is for the other mode than VATLY_KEY");
            (StatusCode::FORBIDDEN, "")
        }
        Err(error) => {
            tracing::error!(%error, "Vatly webhook failed; Vatly will retry it");
            (StatusCode::INTERNAL_SERVER_ERROR, "")
        }
    }
}
