//! `commerce_tax_zones`, `commerce_tax_zone_members` and `commerce_tax_rates`.
//!
//! A zone's members and rates go with it. A (country, region) pair belongs to at most one zone:
//! `region` is `''` for a member without a region, because a unique index treats nulls as distinct
//! and would let two such members through. `rate` is a percentage as a canonical decimal string;
//! a rate is in effect from `starts_at` (none: always before) up to `ends_at` (none: never after).

use laravel::db::Transaction;

use crate::migration::Columns;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_tax_zones", |table| {
            table.uuid("id").primary();
            columns.text(table, "handle").unique();
            columns.text(table, "name");
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
        })
        .await?;
    columns.timestamptz(tx, "commerce_tax_zones").await?;

    let columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_tax_zone_members", |table| {
            table
                .foreign_uuid("zone_id")
                .references("commerce_tax_zones")
                .cascade_on_delete();
            columns.text(table, "country");
            columns.text(table, "region").default("");
            table.unique(["country", "region"]);
        })
        .await?;

    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_tax_rates", |table| {
            table.uuid("id").primary();
            table
                .foreign_uuid("zone_id")
                .references("commerce_tax_zones")
                .cascade_on_delete();
            columns.text(table, "category");
            columns.text(table, "rate");
            columns.time(table, "starts_at").nullable();
            columns.time(table, "ends_at").nullable();
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
            table.index(["zone_id", "category"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_tax_rates").await
}
