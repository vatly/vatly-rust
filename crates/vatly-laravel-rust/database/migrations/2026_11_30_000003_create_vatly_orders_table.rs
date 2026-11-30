use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE vatly_orders (vatly_id VARCHAR(191) PRIMARY KEY, vatly_customer_id VARCHAR(191) NOT NULL, host_customer_id VARCHAR(191) NULL, status VARCHAR(64) NOT NULL, total BIGINT NOT NULL, subtotal BIGINT NOT NULL, currency VARCHAR(3) NOT NULL, invoice_number VARCHAR(191) NULL, payment_method VARCHAR(64) NULL, cancellation_reason VARCHAR(64) NULL, testmode BOOLEAN NOT NULL, metadata TEXT NULL, tax_summary TEXT NOT NULL, created_at VARCHAR(40) NOT NULL, updated_at VARCHAR(40) NOT NULL)").statement().await?;
    tx.query("CREATE INDEX vatly_orders_host_customer_id_index ON vatly_orders (host_customer_id)").statement().await?;
    Ok(())
}
