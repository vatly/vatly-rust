use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::foundation::ServiceProvider;
use vatly_fluent::{Vatly, Wiring};

use crate::config::VatlyConfig;
use crate::events::LaravelEvents;
use crate::repositories::*;
use crate::webhook::{WEBHOOK_PATH, handle_webhook};

/// Adds Vatly billing to a Laravel for Rust application.
pub struct VatlyServiceProvider;

impl ServiceProvider for VatlyServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.set(VatlyConfig::from_env(env));
    }

    fn register(&self, app: &mut Registrar) {
        app.instance(DatabaseSubscriptions);
        app.instance(DatabaseOrders);
        app.instance(DatabaseCustomerBindings);
        app.instance(DatabaseWebhookCalls);

        // The composition root: Fluent does the work; the provider hands it database storage
        // and the application's event dispatcher.
        app.singleton(async |app| {
            let config = app.config().section::<VatlyConfig>().fluent();
            let wiring = Wiring::new(config)
                .subscriptions(Arc::new(DatabaseSubscriptions))
                .orders(Arc::new(DatabaseOrders))
                .customer_bindings(Arc::new(DatabaseCustomerBindings))
                .webhook_calls(Arc::new(DatabaseWebhookCalls))
                .reversals(Arc::new(DatabaseReversals))
                .events(Arc::new(LaravelEvents));
            Ok(Vatly::new(wiring)?)
        });

        app.migrations().add(laravel::db::migrations!("database/migrations"));

        let config = app.config().section::<VatlyConfig>().clone();
        if config.register_routes {
            // Outside the `web` group: Vatly signs its requests and sends no CSRF token.
            app.routing().routes(|route| {
                route.post(WEBHOOK_PATH, handle_webhook);
            });
        }

        let days = config.webhook_calls_retention_days;
        if days > 0 {
            app.schedule()
                .call(move || async move { DatabaseWebhookCalls.prune(days).await.map(|_| ()) })
                .name("vatly:prune-webhook-calls")
                .daily();
        }
    }
}
