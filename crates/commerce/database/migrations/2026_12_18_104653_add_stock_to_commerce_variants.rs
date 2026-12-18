//! A null stock count leaves the variant untracked, including all existing variants.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter("commerce_variants", |table| {
            table.integer("stock").nullable();
        })
        .await
}
