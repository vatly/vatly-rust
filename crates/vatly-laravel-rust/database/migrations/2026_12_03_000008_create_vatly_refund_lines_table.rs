use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE vatly_refund_lines (vatly_id VARCHAR(191) PRIMARY KEY, vatly_refund_id VARCHAR(191) NOT NULL, original_order_line_id VARCHAR(191) NULL, product_type VARCHAR(64) NULL, product_id VARCHAR(191) NULL, description VARCHAR(255) NOT NULL, quantity BIGINT NOT NULL, subtotal BIGINT NOT NULL, total BIGINT NOT NULL, currency VARCHAR(3) NOT NULL)").statement().await?;
    tx.query("CREATE INDEX vatly_refund_lines_vatly_refund_id_index ON vatly_refund_lines (vatly_refund_id)").statement().await?;
    tx.query("CREATE INDEX vatly_refund_lines_original_order_line_id_index ON vatly_refund_lines (original_order_line_id)").statement().await?;
    Ok(())
}
