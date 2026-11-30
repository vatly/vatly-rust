use async_trait::async_trait;
use vatly_api::webhooks::Webhook;
use vatly_fluent::storage::{EventDispatcher, FluentEvent, OrderRecord, SubscriptionRecord};

/// A verified webhook, after the built-in reactions stored what they store. Listen for it with
/// `events.listen(|event: Event<WebhookReceived>| ...)` and match on `event.webhook.event`.
#[derive(Debug, Clone)]
pub struct WebhookReceived {
    pub webhook: Webhook,
}

/// A paid or failed order was stored for the first time.
#[derive(Debug, Clone)]
pub struct OrderCreated {
    pub order: OrderRecord,
}

/// A started subscription was stored for the first time.
#[derive(Debug, Clone)]
pub struct SubscriptionCreated {
    pub subscription: SubscriptionRecord,
}

/// Forwards Fluent's events to the application's event dispatcher.
pub(crate) struct LaravelEvents;

#[async_trait]
impl EventDispatcher for LaravelEvents {
    async fn dispatch(&self, event: FluentEvent) -> vatly_fluent::Result<()> {
        let result = match event {
            FluentEvent::Webhook(webhook) => laravel::event::dispatch(WebhookReceived { webhook: *webhook }).await,
            FluentEvent::OrderCreatedFromWebhook(order) => {
                laravel::event::dispatch(OrderCreated { order: *order }).await
            }
            FluentEvent::SubscriptionCreatedFromWebhook(subscription) => {
                laravel::event::dispatch(SubscriptionCreated { subscription: *subscription }).await
            }
            _ => Ok(()),
        };
        result.map_err(|error| vatly_fluent::Error::storage(format!("a Vatly event listener failed: {error}")))
    }
}
