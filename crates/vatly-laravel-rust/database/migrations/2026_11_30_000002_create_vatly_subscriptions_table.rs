use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE vatly_subscriptions (vatly_id VARCHAR(191) PRIMARY KEY, vatly_customer_id VARCHAR(191) NOT NULL, host_customer_id VARCHAR(191) NULL, type VARCHAR(191) NOT NULL, plan_id VARCHAR(191) NOT NULL, name VARCHAR(255) NOT NULL, quantity BIGINT NOT NULL, testmode BOOLEAN NOT NULL, ends_at VARCHAR(40) NULL, cancellation_reason VARCHAR(64) NULL, mandate_method VARCHAR(64) NULL, mandate_masked_identifier VARCHAR(191) NULL, created_at VARCHAR(40) NOT NULL, updated_at VARCHAR(40) NOT NULL)").statement().await?;
    tx.query("CREATE INDEX vatly_subscriptions_host_customer_id_index ON vatly_subscriptions (host_customer_id)").statement().await?;
    Ok(())
}
