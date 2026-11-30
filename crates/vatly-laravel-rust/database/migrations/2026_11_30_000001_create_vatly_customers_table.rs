use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE vatly_customers (vatly_customer_id VARCHAR(191) PRIMARY KEY, host_customer_id VARCHAR(191) NULL UNIQUE, created_at VARCHAR(40) NOT NULL)").statement().await?;
    Ok(())
}
