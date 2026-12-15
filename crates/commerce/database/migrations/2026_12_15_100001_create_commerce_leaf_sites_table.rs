//! `commerce_leaf_sites`: whether a leaf with variants is live on each site of its group, one row
//! per leaf and site handle.
//!
//! `leaf_id` has no foreign key, as in the catalog tables: core's tables are core's. `site` is a
//! handle, so it is `text` and compares by code point.

use laravel::db::Transaction;

use crate::migration::Columns;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_leaf_sites", |table| {
            table.uuid("leaf_id");
            columns.text(table, "site");
            table.boolean("live");
            columns.time(table, "updated_at");
            table.primary(["leaf_id", "site"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_leaf_sites").await
}
