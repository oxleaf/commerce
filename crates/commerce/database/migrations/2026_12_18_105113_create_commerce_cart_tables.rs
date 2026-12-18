//! A cart stores the visitor's choices. Prices, stock and estimates are resolved on demand.

use laravel::db::Transaction;

use crate::migration::Columns;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_carts", |table| {
            table.uuid("id").primary();
            columns.text(table, "token_digest").unique();
            columns.text(table, "market");
            columns.text(table, "site");
            columns.text(table, "currency");
            columns.text(table, "country").nullable();
            columns.text(table, "region").nullable();
            columns.text(table, "shipping_method").nullable();
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
            columns.time(table, "visitor_changed_at").index();
            table.index(["updated_at", "id"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_carts").await?;

    tx.schema()
        .create("commerce_cart_lines", |table| {
            table.foreign_uuid("cart_id").references("commerce_carts").cascade_on_delete();
            table.foreign_uuid("variant_id").references("commerce_variants");
            table.big_integer("quantity");
            table.primary(["cart_id", "variant_id"]);
        })
        .await
}
