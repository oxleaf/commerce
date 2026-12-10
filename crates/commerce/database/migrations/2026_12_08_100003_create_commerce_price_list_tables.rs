//! `commerce_price_lists`, `commerce_price_list_markets`, `commerce_price_list_currencies` and
//! `commerce_prices` (spec catalog.md 7.1).
//!
//! A list has a customer group exactly when its kind is `group` and a company exactly when it is
//! `company`; a check constraint keeps it so. A list's markets, currencies and prices go with it. A group, company or variant that a list
//! uses cannot be deleted; the foreign keys refuse it as well. `margin` is a canonical decimal
//! string and `amount` minor units (spec catalog.md 3, rule 8); `rounding` is a rounding rule's
//! wire form.

use laravel::db::{AnyTransaction, col};

use crate::migration::Columns;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_price_lists", |table| {
            table.uuid("id").primary();
            columns.text(table, "handle").unique();
            columns.text(table, "name");
            columns.text(table, "kind");
            table
                .foreign_uuid("customer_group_id")
                .nullable()
                .references("commerce_customer_groups");
            table
                .foreign_uuid("company_id")
                .nullable()
                .references("commerce_companies");
            columns.text(table, "base_currency");
            table.boolean("prices_include_tax");
            table.integer("priority").default(0);
            columns.text(table, "status");
            columns.time(table, "starts_at").nullable();
            columns.time(table, "ends_at").nullable();
            table.big_integer("version");
            columns.updated_by(table);
            columns.timestamps(table);
            let set = |column: &str, set: bool| {
                if set {
                    col(column).is_not_null()
                } else {
                    col(column).is_null()
                }
            };
            let audience = |kind: &str, group: bool, company: bool| {
                col("kind").eq(kind) & set("customer_group_id", group) & set("company_id", company)
            };
            table.check(
                "commerce_price_lists_audience",
                audience("default", false, false)
                    | audience("group", true, false)
                    | audience("company", false, true),
            );
        })
        .await?;
    columns.timestamptz(tx, "commerce_price_lists").await?;

    let columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_price_list_markets", |table| {
            table
                .foreign_uuid("price_list_id")
                .references("commerce_price_lists")
                .cascade_on_delete();
            columns.text(table, "market");
            table.primary(["price_list_id", "market"]);
        })
        .await?;

    let columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_price_list_currencies", |table| {
            table
                .foreign_uuid("price_list_id")
                .references("commerce_price_lists")
                .cascade_on_delete();
            columns.text(table, "currency");
            columns.text(table, "mode");
            columns.text(table, "margin").nullable();
            table.json("rounding");
            table.primary(["price_list_id", "currency"]);
        })
        .await?;

    let columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_prices", |table| {
            table
                .foreign_uuid("price_list_id")
                .references("commerce_price_lists")
                .cascade_on_delete();
            table.foreign_uuid("variant_id").references("commerce_variants");
            columns.text(table, "currency");
            table.big_integer("min_quantity");
            table.big_integer("amount");
            table.primary(["price_list_id", "variant_id", "currency", "min_quantity"]);
        })
        .await
}
