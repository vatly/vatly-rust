//! Fluent's storage traits on the application's database, through `laravel::db`.
//!
//! Every table is keyed by its Vatly ID, so a delivery that races another fails on the primary
//! key and is retried rather than stored twice. Timestamps are UTC RFC 3339 strings, which sort
//! correctly as text on every driver.

use async_trait::async_trait;
use jiff::Timestamp;
use laravel::db;
use vatly_api::types::{CancellationReason, Mandate, MandateMethod, Metadata};
use vatly_fluent::storage::*;
use vatly_fluent::{Error, Result};

fn storage(error: laravel::Error) -> Error {
    Error::storage(error.to_string())
}

fn now() -> String {
    Timestamp::now().to_string()
}

fn instant(value: Option<String>) -> Option<Timestamp> {
    value.and_then(|value| value.parse().ok())
}

type Row = db::AnyRow;

fn get<T: db::Decode>(row: &Row, column: &str) -> Result<T> {
    row.try_get(column).map_err(storage)
}

/// Subscriptions in `vatly_subscriptions`.
#[derive(Debug, Default, Clone, Copy)]
pub struct DatabaseSubscriptions;

impl DatabaseSubscriptions {
    fn record(row: &Row) -> Result<SubscriptionRecord> {
        let method: Option<String> = get(row, "mandate_method")?;
        Ok(SubscriptionRecord {
            vatly_id: get(row, "vatly_id")?,
            customer_id: get(row, "vatly_customer_id")?,
            host_customer_id: get(row, "host_customer_id")?,
            kind: get(row, "type")?,
            plan_id: get(row, "plan_id")?,
            name: get(row, "name")?,
            quantity: get::<i64>(row, "quantity")? as u32,
            testmode: get(row, "testmode")?,
            ends_at: instant(get(row, "ends_at")?),
            cancellation_reason: get::<Option<String>>(row, "cancellation_reason")?
                .map(|reason| CancellationReason::from(reason.as_str())),
            mandate: method
                .map(|method| -> Result<Mandate> {
                    Ok(Mandate {
                        method: MandateMethod::from(method.as_str()),
                        masked_identifier: get(row, "mandate_masked_identifier")?,
                    })
                })
                .transpose()?,
        })
    }

    /// The subscriptions of one of your customers, newest first.
    pub async fn for_host_customer(&self, host_customer_id: &str) -> Result<Vec<SubscriptionRecord>> {
        let rows = db::query!(
            "SELECT * FROM vatly_subscriptions WHERE host_customer_id = {host_customer_id} ORDER BY created_at DESC"
        )
        .select()
        .await
        .map_err(storage)?;
        rows.iter().map(Self::record).collect()
    }
}

#[async_trait]
impl SubscriptionRepository for DatabaseSubscriptions {
    async fn find_by_vatly_id(&self, vatly_id: &str) -> Result<Option<SubscriptionRecord>> {
        let row = db::query!("SELECT * FROM vatly_subscriptions WHERE vatly_id = {vatly_id}")
            .select_one()
            .await
            .map_err(storage)?;
        row.as_ref().map(Self::record).transpose()
    }

    async fn store(&self, data: StoreSubscription) -> Result<Option<SubscriptionRecord>> {
        let quantity = i64::from(data.quantity);
        let (method, masked) = match &data.mandate {
            Some(mandate) => (Some(mandate.method.to_string()), mandate.masked_identifier.clone()),
            None => (None, None),
        };
        let (vatly_id, customer_id, host_customer_id, kind, plan_id, name, testmode, now) = (
            &data.vatly_id,
            &data.customer_id,
            &data.host_customer_id,
            &data.kind,
            &data.plan_id,
            &data.name,
            data.testmode,
            now(),
        );
        db::query!(
            "INSERT INTO vatly_subscriptions (vatly_id, vatly_customer_id, host_customer_id, type, plan_id, name, quantity, testmode, mandate_method, mandate_masked_identifier, created_at, updated_at)
             VALUES ({vatly_id}, {customer_id}, {host_customer_id}, {kind}, {plan_id}, {name}, {quantity}, {testmode}, {method}, {masked}, {now}, {now})"
        )
        .insert()
        .await
        .map_err(storage)?;
        self.find_by_vatly_id(vatly_id).await
    }

    async fn update(&self, subscription: &SubscriptionRecord, data: UpdateSubscription) -> Result<SubscriptionRecord> {
        let mut record = subscription.clone();
        vatly_fluent::memory::apply_subscription_update(&mut record, data);
        let quantity = i64::from(record.quantity);
        let ends_at = record.ends_at.map(|at| at.to_string());
        let reason = record.cancellation_reason.as_ref().map(ToString::to_string);
        let method = record.mandate.as_ref().map(|m| m.method.to_string());
        let masked = record.mandate.as_ref().and_then(|m| m.masked_identifier.clone());
        let (vatly_id, plan_id, name, now) = (&record.vatly_id, &record.plan_id, &record.name, now());
        db::query!(
            "UPDATE vatly_subscriptions SET plan_id = {plan_id}, name = {name}, quantity = {quantity}, ends_at = {ends_at},
             cancellation_reason = {reason}, mandate_method = {method}, mandate_masked_identifier = {masked}, updated_at = {now}
             WHERE vatly_id = {vatly_id}"
        )
        .update()
        .await
        .map_err(storage)?;
        Ok(record)
    }
}

/// Orders in `vatly_orders`, with their lines in `vatly_order_lines`.
#[derive(Debug, Default, Clone, Copy)]
pub struct DatabaseOrders;

impl DatabaseOrders {
    fn record(row: &Row) -> Result<OrderRecord> {
        let metadata: Option<String> = get(row, "metadata")?;
        let tax_summary: String = get(row, "tax_summary")?;
        Ok(OrderRecord {
            vatly_id: get(row, "vatly_id")?,
            customer_id: get(row, "vatly_customer_id")?,
            host_customer_id: get(row, "host_customer_id")?,
            status: get(row, "status")?,
            total: get(row, "total")?,
            subtotal: get(row, "subtotal")?,
            currency: get(row, "currency")?,
            invoice_number: get(row, "invoice_number")?,
            payment_method: get(row, "payment_method")?,
            cancellation_reason: get::<Option<String>>(row, "cancellation_reason")?
                .map(|reason| CancellationReason::from(reason.as_str())),
            testmode: get(row, "testmode")?,
            metadata: metadata.and_then(|m| serde_json::from_str::<Metadata>(&m).ok()),
            tax_summary: serde_json::from_str(&tax_summary).unwrap_or_default(),
        })
    }

    /// The orders of one of your customers, newest first.
    pub async fn for_host_customer(&self, host_customer_id: &str) -> Result<Vec<OrderRecord>> {
        let rows = db::query!(
            "SELECT * FROM vatly_orders WHERE host_customer_id = {host_customer_id} ORDER BY created_at DESC"
        )
        .select()
        .await
        .map_err(storage)?;
        rows.iter().map(Self::record).collect()
    }
}

fn json<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

#[async_trait]
impl OrderRepository for DatabaseOrders {
    async fn find_by_vatly_id(&self, vatly_id: &str) -> Result<Option<OrderRecord>> {
        let row =
            db::query!("SELECT * FROM vatly_orders WHERE vatly_id = {vatly_id}").select_one().await.map_err(storage)?;
        row.as_ref().map(Self::record).transpose()
    }

    async fn store(&self, data: StoreOrder) -> Result<Option<OrderRecord>> {
        let metadata = data.metadata.as_ref().map(json);
        let tax_summary = json(&data.tax_summary);
        let (vatly_id, customer_id, host_customer_id, status, total, subtotal, currency) = (
            &data.vatly_id,
            &data.customer_id,
            &data.host_customer_id,
            &data.status,
            data.total,
            data.subtotal,
            &data.currency,
        );
        let (invoice_number, payment_method, testmode, now) =
            (&data.invoice_number, &data.payment_method, data.testmode, now());
        db::transaction(async |tx| {
            db::query!(
                tx,
                "INSERT INTO vatly_orders (vatly_id, vatly_customer_id, host_customer_id, status, total, subtotal, currency, invoice_number, payment_method, testmode, metadata, tax_summary, created_at, updated_at)
                 VALUES ({vatly_id}, {customer_id}, {host_customer_id}, {status}, {total}, {subtotal}, {currency}, {invoice_number}, {payment_method}, {testmode}, {metadata}, {tax_summary}, {now}, {now})"
            )
            .insert()
            .await?;
            for line in &data.lines {
                let line_id = &line.id;
                let subscription_id = line.related_resources.as_ref().and_then(|r| r.subscription_id.clone());
                let (product_id, description, quantity) = (&line.product_id, &line.description, line.quantity);
                let (line_subtotal, line_total) = (line.subtotal.to_cents(), line.total.to_cents());
                db::query!(
                    tx,
                    "INSERT INTO vatly_order_lines (vatly_id, vatly_order_id, subscription_id, product_id, description, quantity, subtotal, total, currency)
                     VALUES ({line_id}, {vatly_id}, {subscription_id}, {product_id}, {description}, {quantity}, {line_subtotal}, {line_total}, {currency})"
                )
                .insert()
                .await?;
            }
            Ok(())
        })
        .await
        .map_err(storage)?;
        self.find_by_vatly_id(vatly_id).await
    }

    async fn update(&self, order: &OrderRecord, data: UpdateOrder) -> Result<OrderRecord> {
        let mut record = order.clone();
        vatly_fluent::memory::apply_order_update(&mut record, data);
        let metadata = record.metadata.as_ref().map(json);
        let tax_summary = json(&record.tax_summary);
        let reason = record.cancellation_reason.as_ref().map(ToString::to_string);
        let (vatly_id, status, total, subtotal, currency) =
            (&record.vatly_id, &record.status, record.total, record.subtotal, &record.currency);
        let (invoice_number, payment_method, now) = (&record.invoice_number, &record.payment_method, now());
        db::query!(
            "UPDATE vatly_orders SET status = {status}, total = {total}, subtotal = {subtotal}, currency = {currency},
             invoice_number = {invoice_number}, payment_method = {payment_method}, cancellation_reason = {reason},
             metadata = {metadata}, tax_summary = {tax_summary}, updated_at = {now}
             WHERE vatly_id = {vatly_id}"
        )
        .update()
        .await
        .map_err(storage)?;
        Ok(record)
    }
}

/// Refunds in `vatly_refunds` with their lines in `vatly_refund_lines`, and chargebacks in
/// `vatly_chargebacks`.
#[derive(Debug, Default, Clone, Copy)]
pub struct DatabaseReversals;

#[async_trait]
impl ReversalRepository for DatabaseReversals {
    async fn upsert(&self, reversal: ReversalRecord) -> Result<()> {
        let (vatly_id, order_id, customer_id, status, total, currency, testmode, now) = (
            &reversal.vatly_id,
            &reversal.original_order_id,
            &reversal.customer_id,
            &reversal.status,
            reversal.total,
            &reversal.currency,
            reversal.testmode,
            now(),
        );
        let metadata = reversal.metadata.as_ref().map(json);
        let result = if reversal.kind == "chargeback" {
            let updated = db::query!(
                "UPDATE vatly_chargebacks SET status = {status}, total = {total}, currency = {currency}, updated_at = {now} WHERE vatly_id = {vatly_id}"
            )
            .update()
            .await;
            match updated {
                Ok(0) => db::query!(
                    "INSERT INTO vatly_chargebacks (vatly_id, original_order_id, vatly_customer_id, status, total, currency, testmode, updated_at)
                     VALUES ({vatly_id}, {order_id}, {customer_id}, {status}, {total}, {currency}, {testmode}, {now})"
                )
                .insert()
                .await
                .map(|_| ()),
                other => other.map(|_| ()),
            }
        } else {
            // The refund and its lines in one transaction; a redelivery replaces the lines.
            let lines = &reversal.lines;
            db::transaction(async |tx| {
                let updated = db::query!(
                    tx,
                    "UPDATE vatly_refunds SET status = {status}, total = {total}, currency = {currency}, metadata = {metadata}, updated_at = {now} WHERE vatly_id = {vatly_id}"
                )
                .update()
                .await?;
                if updated == 0 {
                    db::query!(
                        tx,
                        "INSERT INTO vatly_refunds (vatly_id, original_order_id, vatly_customer_id, status, total, currency, testmode, metadata, updated_at)
                         VALUES ({vatly_id}, {order_id}, {customer_id}, {status}, {total}, {currency}, {testmode}, {metadata}, {now})"
                    )
                    .insert()
                    .await?;
                }
                db::query!(tx, "DELETE FROM vatly_refund_lines WHERE vatly_refund_id = {vatly_id}").update().await?;
                for line in lines {
                    let (line_id, original_line_id, product_type, product_id) =
                        (&line.id, &line.original_order_line_id, &line.product_type, &line.product_id);
                    let (description, quantity) = (&line.description, line.quantity);
                    let (line_subtotal, line_total, line_currency) =
                        (line.subtotal.to_cents(), line.total.to_cents(), &line.total.currency);
                    db::query!(
                        tx,
                        "INSERT INTO vatly_refund_lines (vatly_id, vatly_refund_id, original_order_line_id, product_type, product_id, description, quantity, subtotal, total, currency)
                         VALUES ({line_id}, {vatly_id}, {original_line_id}, {product_type}, {product_id}, {description}, {quantity}, {line_subtotal}, {line_total}, {line_currency})"
                    )
                    .insert()
                    .await?;
                }
                Ok(())
            })
            .await
        };
        result.map_err(storage)
    }
}

/// Bindings between your customer IDs and Vatly customers, in `vatly_customers`.
#[derive(Debug, Default, Clone, Copy)]
pub struct DatabaseCustomerBindings;

#[async_trait]
impl CustomerBindingRepository for DatabaseCustomerBindings {
    async fn bind(&self, vatly_customer_id: &str, host_customer_id: &str) -> Result<()> {
        let now = now();
        db::transaction(async |tx| {
            db::query!(tx, "UPDATE vatly_customers SET host_customer_id = NULL WHERE host_customer_id = {host_customer_id} AND vatly_customer_id <> {vatly_customer_id}")
                .update()
                .await?;
            let updated = db::query!(tx, "UPDATE vatly_customers SET host_customer_id = {host_customer_id} WHERE vatly_customer_id = {vatly_customer_id}")
                .update()
                .await?;
            if updated == 0 {
                db::query!(tx, "INSERT INTO vatly_customers (vatly_customer_id, host_customer_id, created_at) VALUES ({vatly_customer_id}, {host_customer_id}, {now})")
                    .insert()
                    .await?;
            }
            Ok(())
        })
        .await
        .map_err(storage)
    }

    async fn record(&self, vatly_customer_id: &str) -> Result<()> {
        let exists =
            db::query!("SELECT vatly_customer_id FROM vatly_customers WHERE vatly_customer_id = {vatly_customer_id}")
                .select_one()
                .await
                .map_err(storage)?;
        if exists.is_none() {
            let now = now();
            db::query!(
                "INSERT INTO vatly_customers (vatly_customer_id, created_at) VALUES ({vatly_customer_id}, {now})"
            )
            .insert()
            .await
            .map_err(storage)?;
        }
        Ok(())
    }

    async fn host_customer_id_for(&self, vatly_customer_id: &str) -> Result<Option<String>> {
        let row =
            db::query!("SELECT host_customer_id FROM vatly_customers WHERE vatly_customer_id = {vatly_customer_id}")
                .select_one()
                .await
                .map_err(storage)?;
        Ok(match row {
            Some(row) => get(&row, "host_customer_id")?,
            None => None,
        })
    }

    async fn vatly_customer_id_for(&self, host_customer_id: &str) -> Result<Option<String>> {
        let row =
            db::query!("SELECT vatly_customer_id FROM vatly_customers WHERE host_customer_id = {host_customer_id}")
                .select_one()
                .await
                .map_err(storage)?;
        row.map(|row| get(&row, "vatly_customer_id")).transpose()
    }
}

/// The delivery audit log in `vatly_webhook_calls`, pruned daily by the provider.
#[derive(Debug, Default, Clone, Copy)]
pub struct DatabaseWebhookCalls;

impl DatabaseWebhookCalls {
    /// Delete deliveries received more than `days` days ago. Returns how many were deleted.
    pub async fn prune(&self, days: u32) -> laravel::Result<u64> {
        let cutoff = (Timestamp::now() - jiff::SignedDuration::from_hours(24 * i64::from(days))).to_string();
        db::query!("DELETE FROM vatly_webhook_calls WHERE received_at < {cutoff}").update().await
    }
}

#[async_trait]
impl WebhookCallRepository for DatabaseWebhookCalls {
    async fn record(&self, call: WebhookCall) -> Result<()> {
        let payload = json(&call.object);
        let created_at = call.created_at.to_string();
        let (id, resource, event_name, entity_type, entity_id, customer_id, testmode, now) = (
            &call.id,
            &call.resource,
            &call.event_name,
            &call.entity_type,
            &call.entity_id,
            &call.vatly_customer_id,
            call.testmode,
            now(),
        );
        db::query!(
            "INSERT INTO vatly_webhook_calls (id, resource, event_name, entity_type, entity_id, vatly_customer_id, testmode, payload, created_at, received_at)
             VALUES ({id}, {resource}, {event_name}, {entity_type}, {entity_id}, {customer_id}, {testmode}, {payload}, {created_at}, {now})"
        )
        .insert()
        .await
        .map_err(storage)?;
        Ok(())
    }
}
