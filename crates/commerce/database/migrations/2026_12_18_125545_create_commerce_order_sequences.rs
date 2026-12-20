//! One sequence per calendar month for all sites, markets and order number prefixes.

use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("commerce_order_sequences", |table| {
            table.integer("year_month").primary();
            table.big_integer("last_number");
        })
        .await
}
