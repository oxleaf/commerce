//! `commerce_customer_groups` and `commerce_companies` (spec catalog.md 6).
//!
//! A group that a company uses cannot be deleted (`InUse`); the foreign key refuses it as well.

use laravel::db::AnyTransaction;

use crate::migration::Columns;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_customer_groups", |table| {
            table.uuid("id").primary();
            columns.text(table, "handle").unique();
            columns.text(table, "name");
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
        })
        .await?;
    columns.timestamptz(tx, "commerce_customer_groups").await?;

    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_companies", |table| {
            table.uuid("id").primary();
            columns.text(table, "name");
            columns.text(table, "vat_number").nullable();
            table
                .foreign_uuid("customer_group_id")
                .nullable()
                .references("commerce_customer_groups");
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
        })
        .await?;
    columns.timestamptz(tx, "commerce_companies").await
}
