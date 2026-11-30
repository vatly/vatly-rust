use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE vatly_webhook_calls (id VARCHAR(191) NOT NULL, resource VARCHAR(64) NOT NULL, event_name VARCHAR(191) NOT NULL, entity_type VARCHAR(64) NOT NULL, entity_id VARCHAR(191) NOT NULL, vatly_customer_id VARCHAR(191) NULL, testmode BOOLEAN NOT NULL, payload TEXT NOT NULL, created_at VARCHAR(40) NOT NULL, received_at VARCHAR(40) NOT NULL)").statement().await?;
    tx.query("CREATE INDEX vatly_webhook_calls_received_at_index ON vatly_webhook_calls (received_at)").statement().await?;
    Ok(())
}
