//! Orders outlive their carts. A placement and a cart each identify at most one order.

use laravel::db::Transaction;
use crate::migration::Columns;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut columns=Columns::new(tx)?;
    tx.schema().create("commerce_orders", |table| {
        table.uuid("id").primary();
        table.uuid("cart_id").unique();
        columns.text(table,"confirmation_digest").unique();
        columns.text(table,"number").unique();
        columns.text(table,"market");
        columns.text(table,"site");
        columns.text(table,"locale");
        columns.text(table,"status");
        columns.text(table,"currency");
        table.big_integer("net");
        table.big_integer("tax");
        table.big_integer("gross");
        table.big_integer("shipping");
        table.boolean("oversold");
        table.text("customer");
        table.text("snapshot");
        columns.text(table,"vat_status");
        columns.time(table,"vat_checked_at").nullable();
        columns.text(table,"vat_review").nullable();
        columns.time(table,"vat_reviewed_at").nullable();
        columns.text(table,"vat_reviewed_by_kind").nullable();
        table.uuid("vat_reviewed_by_id").nullable();
        columns.time(table,"expires_at");
        for name in ["paid_at","fulfilled_at","cancelled_at","expired_at"] {
            columns.time(table,name).nullable();
        }
        table.big_integer("version");
        columns.updated_by(table);
        columns.timestamps(table);
        table.index(["site","created_at","id"]);
        table.index(["site","vat_review","status"]);
        table.index(["status","expires_at"]);
    }).await?;
    columns.timestamptz(tx,"commerce_orders").await?;
    tx.schema().create("commerce_order_lines", |table| {
        table.foreign_uuid("order_id").references("commerce_orders").cascade_on_delete();
        table.foreign_uuid("variant_id").references("commerce_variants");
        table.big_integer("quantity");
        table.primary(["order_id","variant_id"]);
    }).await
}
