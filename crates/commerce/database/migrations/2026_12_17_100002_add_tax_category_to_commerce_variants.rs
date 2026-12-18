//! `commerce_variants` gains `tax_category`, the handle of the configured tax category whose rates
//! apply to the variant. Every variant, the existing ones included, starts in `standard`.

use laravel::db::Transaction;

use crate::migration::Columns;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let columns = Columns::new(tx)?;
    tx.schema()
        .alter("commerce_variants", |table| {
            columns.text(table, "tax_category").default("standard");
        })
        .await
}
