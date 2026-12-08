---
name: adding-migrations
description: Adds database migrations for a commerce table to the oxleaf-commerce crate and tests them. Use when asked to add or change a table, column or index that commerce owns.
---

# Adding migrations

Adapted from the Laravel Rust package skeleton (`ryangjchandler/laravel-rust-package-skeleton`) for
`crates/commerce`. Applies from slice C-03 on, when the crate depends on `laravel-rust` and `oxleaf`.

Commerce's migrations are files in `crates/commerce/database/migrations/`. `laravel::db::migrations!`
in `crates/commerce/src/provider.rs` embeds them at compile time, `crates/commerce/build.rs` makes
Cargo recompile when one is added, and a site runs them with its own migrations, in filename order.

1. Create `database/migrations/<YYYY_MM_DD_HHMMSS>_<description>.rs` with the current UTC time, such
   as `2026_12_08_090000_create_commerce_variants_table.rs`. Prefix every table with `commerce_`: the
   tables share the site's database with Oxleaf and other packages.
2. Declare every new table in `Commerce::register` with `ext.table("commerce_<name>")` (core
   `actions.md` 3.5 rule 5). Commerce writes its tables only inside the `execute` of its own actions.
3. Each file defines one `migrate` function and uses the schema builder, never raw SQL, so it runs on
   PostgreSQL and SQLite alike:

```rust
use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("commerce_customer_groups", |table| {
            table.uuid("id").primary();
            table.string("handle").unique();
            table.string("name");
            table.integer("version");
            table.timestamps();
        })
        .await
}
```

   Money is an integer column of minor units plus a currency code; decimal rates are canonical
   decimal strings in a text column (spec `catalog.md` 3, rule 8). The framework's `schema.md` lists
   column types and indexes.
4. Migrations are forward-only and recorded by filename. Never edit or rename a released migration;
   change a released table with a new one.
5. Tests run the migrations on in-memory SQLite: `configure()` in `crates/commerce/tests/package.rs`
   sets `DATABASE_URL` and calls `refresh_database()`. Assert with `app.assert_database_has(table,
   json!({..}))`, `assert_database_count`, `assert_database_missing` and `assert_database_empty`. The
   spec's ACs also need Postgres parity where storage is involved.

Read the framework's `migrations.md` and `packages.md` for the pinned version
(`(cd ../oxleaf && node .agents/skills/writing-laravel-rust-apps/scripts/docs-path.mjs)`). Then run
`cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
