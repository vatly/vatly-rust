use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE vatly_refunds (vatly_id VARCHAR(191) PRIMARY KEY, original_order_id VARCHAR(191) NOT NULL, vatly_customer_id VARCHAR(191) NOT NULL, status VARCHAR(64) NOT NULL, total BIGINT NOT NULL, currency VARCHAR(3) NOT NULL, testmode BOOLEAN NOT NULL, metadata TEXT NULL, updated_at VARCHAR(40) NOT NULL)").statement().await?;
    Ok(())
}
