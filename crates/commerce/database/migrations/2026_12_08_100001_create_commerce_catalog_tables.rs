//! `commerce_options`, `commerce_option_values`, `commerce_variants` and
//! `commerce_variant_option_values` (spec catalog.md 5.1).
//!
//! An option's values go with it: deleting an option deletes its values, and through
//! `commerce_variant_option_values` the variant's value of it (rule 4). A variant is never deleted
//! (rule 5), so its option values reference it without cascading. `leaf_id` has no foreign key:
//! core's tables are core's, and commerce reads leaves through core's API.

use laravel::db::AnyTransaction;

use crate::migration::Columns;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_options", |table| {
            table.uuid("id").primary();
            table.uuid("leaf_id");
            columns.text(table, "handle");
            columns.text(table, "label");
            table.integer("position");
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
            table.unique(["leaf_id", "handle"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_options").await?;

    let columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_option_values", |table| {
            table.uuid("id").primary();
            table
                .foreign_uuid("option_id")
                .references("commerce_options")
                .cascade_on_delete();
            columns.text(table, "handle");
            columns.text(table, "label");
            table.integer("position");
            table.unique(["option_id", "handle"]);
        })
        .await?;

    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_variants", |table| {
            table.uuid("id").primary();
            table.uuid("leaf_id");
            columns.text(table, "sku").unique();
            columns.text(table, "status");
            columns.text(table, "leaf_state");
            table.integer("weight_g").nullable();
            table.integer("length_mm").nullable();
            table.integer("width_mm").nullable();
            table.integer("height_mm").nullable();
            table.integer("position");
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
            table.index(["leaf_id", "position"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_variants").await?;

    tx.schema()
        .create("commerce_variant_option_values", |table| {
            table.foreign_uuid("variant_id").references("commerce_variants");
            table
                .foreign_uuid("option_value_id")
                .references("commerce_option_values")
                .cascade_on_delete();
            table.primary(["variant_id", "option_value_id"]);
        })
        .await
}
