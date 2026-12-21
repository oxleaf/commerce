//! A locally identified attempt survives interruptions between the shop and the provider.

use crate::migration::Columns;
use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .alter("commerce_orders", |table| {
            columns.text(table, "gateway").nullable();
            table.uuid("payment_id").nullable();
            table.boolean("no_payment_required").default(false);
        })
        .await?;
    tx.schema()
        .create("commerce_payments", |table| {
            table.uuid("id").primary();
            table.foreign_uuid("order_id").references("commerce_orders");
            columns.text(table, "gateway");
            columns.text(table, "mode");
            columns.text(table, "credential_id");
            columns.text(table, "currency");
            table.big_integer("amount");
            columns.text(table, "status");
            columns.text(table, "provider_id").nullable();
            table.text("checkout_url").nullable();
            table.text("return_url");
            table.text("webhook_url");
            table.boolean("cancelable");
            table.big_integer("refundable").nullable();
            table.big_integer("charged_back");
            columns.time(table, "chargeback_opened_at").nullable();
            columns.text(table, "attention").nullable();
            columns.text(table, "reviewed_reason").nullable();
            columns.time(table, "reviewed_at").nullable();
            columns.text(table, "reviewed_by_kind").nullable();
            table.uuid("reviewed_by_id").nullable();
            columns.time(table, "confirmed_at").nullable();
            table.boolean("settles_order");
            table.boolean("cancel_requested");
            columns.time(table, "submitted_at").nullable();
            columns.time(table, "next_check_at").nullable();
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
            table.unique(["gateway", "mode", "provider_id"]);
            table.index(["order_id", "status"]);
            table.index(["next_check_at", "id"]);
            table.index(["created_at", "id"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_payments").await?;

    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_refunds", |table| {
            table.uuid("id").primary();
            table
                .foreign_uuid("payment_id")
                .references("commerce_payments");
            columns.text(table, "provider_id").nullable();
            columns.text(table, "currency");
            table.big_integer("amount");
            table.boolean("full");
            columns.text(table, "status");
            columns.time(table, "submitted_at").nullable();
            columns.time(table, "next_check_at").nullable();
            columns.text(table, "created_by_kind");
            table.uuid("created_by_id").nullable();
            columns.timestamps(table);
            table.unique(["payment_id", "provider_id"]);
            table.index(["next_check_at", "id"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_refunds").await
}
