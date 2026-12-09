//! `commerce_exchange_rates` (spec catalog.md 8.1). `rate` is a canonical decimal string (spec
//! catalog.md 3, rule 8).
//!
//! `seq` is the insertion order, which breaks ties between rates of one `observed_at` (spec 8.1,
//! rule 4): of two, the one stored last wins. `created_at` cannot do that, since two rates can be
//! stored at the same millisecond and a test clock stands still. The database assigns `seq`, as
//! core's `oxleaf_tokens.seq`, so it is the primary key and a rate's `id` is unique.

use laravel::db::AnyTransaction;

use crate::migration::Columns;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    let mut columns = Columns::new(tx)?;
    tx.schema()
        .create("commerce_exchange_rates", |table| {
            table.uuid("id");
            table.big_increments("seq");
            columns.text(table, "base");
            columns.text(table, "quote");
            columns.text(table, "rate");
            columns.text(table, "source");
            table.boolean("pinned");
            columns.time(table, "observed_at");
            columns.time(table, "created_at");
            table.unique("id");
            table.index(["base", "quote", "observed_at"]);
        })
        .await?;
    columns.timestamptz(tx, "commerce_exchange_rates").await
}
