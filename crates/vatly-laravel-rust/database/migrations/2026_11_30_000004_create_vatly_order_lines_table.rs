use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE vatly_order_lines (vatly_id VARCHAR(191) PRIMARY KEY, vatly_order_id VARCHAR(191) NOT NULL, subscription_id VARCHAR(191) NULL, product_id VARCHAR(191) NULL, description VARCHAR(255) NOT NULL, quantity BIGINT NOT NULL, subtotal BIGINT NOT NULL, total BIGINT NOT NULL, currency VARCHAR(3) NOT NULL)").statement().await?;
    tx.query("CREATE INDEX vatly_order_lines_vatly_order_id_index ON vatly_order_lines (vatly_order_id)").statement().await?;
    Ok(())
}
