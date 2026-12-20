//! Stock and order quantities have the same signed range. SQLite already stores
//! integers in up to 64 bits, so only PostgreSQL needs the existing column widened.

use laravel::db::{Driver, Transaction};

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    if tx.driver() == Driver::Postgres {
        tx.schema()
            .alter("commerce_variants", |table| {
                table.big_integer("stock").nullable().change();
            })
            .await?;
    }
    Ok(())
}
