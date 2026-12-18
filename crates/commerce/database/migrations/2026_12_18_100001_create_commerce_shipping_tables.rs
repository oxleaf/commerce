//! `commerce_shipping_methods`, `commerce_shipping_method_countries`, `commerce_shipping_rates` and
//! `commerce_shipping_free_from`.
//!
//! A method belongs to one market and is listed by `position`, then `handle`. `names` maps a locale
//! to its text in a `json` column, which keeps the order the names were stored in (`jsonb` would
//! not). A method's countries, rates and free-from amounts go with it. A rate is a weight tier: the
//! amount in minor units from `min_weight_g` on, per currency; `free_from` is the goods total in a
//! currency from which a shipment costs nothing.

use laravel::db::Transaction;

use crate::migration::Columns;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_shipping_methods", |table| {
            table.uuid("id").primary();
            columns.text(table, "handle").unique();
            columns.text(table, "market");
            table.json("names");
            columns.text(table, "carrier").nullable();
            columns.text(table, "status");
            table.integer("position");
            table.boolean("prices_include_tax");
            table.big_integer("max_weight_g").nullable();
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
            table.index(["market", "position"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_shipping_methods").await?;

    let columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_shipping_method_countries", |table| {
            table
                .foreign_uuid("method_id")
                .references("commerce_shipping_methods")
                .cascade_on_delete();
            columns.text(table, "country");
            table.primary(["method_id", "country"]);
        })
        .await?;

    let columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_shipping_rates", |table| {
            table
                .foreign_uuid("method_id")
                .references("commerce_shipping_methods")
                .cascade_on_delete();
            columns.text(table, "currency");
            table.big_integer("min_weight_g");
            table.big_integer("amount");
            table.primary(["method_id", "currency", "min_weight_g"]);
        })
        .await?;

    let columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_shipping_free_from", |table| {
            table
                .foreign_uuid("method_id")
                .references("commerce_shipping_methods")
                .cascade_on_delete();
            columns.text(table, "currency");
            table.big_integer("amount");
            table.primary(["method_id", "currency"]);
        })
        .await
}
