//! A delivery request belongs to one order. Contact details remain in its encrypted record.

use crate::migration::Columns;
use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_order_mails", |table| {
            table.uuid("id").primary();
            table.foreign_uuid("order_id").references("commerce_orders");
            columns.text(table, "kind");
            columns.text(table, "automatic_key").nullable().unique();
            table.uuid("request_id").nullable().unique();
            columns.text(table, "status");
            columns.text(table, "reason").nullable();
            table.big_integer("attempts");
            columns.time(table, "next_attempt_at").nullable();
            columns.time(table, "completed_at").nullable();
            columns.text(table, "created_by_kind");
            table.uuid("created_by_id").nullable();
            columns.timestamps(table);
            table.index(["order_id", "created_at", "id"]);
            table.index(["next_attempt_at", "id"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_order_mails").await
}
