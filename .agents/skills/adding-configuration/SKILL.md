---
name: adding-configuration
description: Adds environment-based settings to the oxleaf-commerce crate. Use when asked to add a setting, API key, toggle or environment variable to commerce.
---

# Adding configuration

Adapted from the Laravel Rust package skeleton (`ryangjchandler/laravel-rust-package-skeleton`) for
`crates/commerce`. Applies from slice C-03 on.

**Two kinds of configuration.** What shapes the shop is configured in code, through the builder of
`CommerceServiceProvider::new(|c| …)`: purchasable content types, markets, the rate provider (spec
`catalog.md` 4). Environment variables are only for what differs per environment: API keys, endpoint
URLs, toggles. Rates, price lists and other data that editors change are neither: they live in
commerce's tables.

Environment settings are fields on `CommerceConfig` in `crates/commerce/src/config.rs`.
`config.discover(..)` in `src/provider.rs` loads every `#[derive(Section)]` struct the crate compiles.

1. Add a field with an `#[env(..)]` attribute and a doc comment. Name the variable
   `COMMERCE_<SETTING>`:

```rust
/// The Mollie API key.
#[env("COMMERCE_MOLLIE_KEY")]
pub mollie_key: Option<String>,

/// Where the ECB daily rates are read from.
#[env("COMMERCE_ECB_URL", default = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml")]
pub ecb_url: String,
```

   Use `default = ..` for sensible defaults, `Option<T>` for optional settings, and `required` only
   for values commerce can't run without: a required variable stops every site that installs
   commerce from booting until it is set.
2. Read settings with `Section<CommerceConfig>` in a handler, `app.config().section::<CommerceConfig>()`
   in the provider's `register` or `boot`, or `laravel::config().section::<CommerceConfig>()`
   elsewhere.
3. To reject an invalid value at startup, return an error from `boot`, and test that
   `configure().with_envs([..]).create().boot().await` fails.
4. Add a row to the configuration table in `README.md`: the variable, its default, what it does.
5. Test the default and an override in `crates/commerce/tests/package.rs` with
   `configure().with_envs([("COMMERCE_…", "…")]).create()`.

Read the framework's `configuration.md` for the pinned version. Then run `cargo fmt --all`,
`cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`.
