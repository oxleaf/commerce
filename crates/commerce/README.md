# oxleaf-commerce

The Oxleaf Commerce extension for [Oxleaf CMS](https://github.com/oxleaf/cms) on Laravel Rust: its
tables, configuration and, as the slices land, its actions, reads and providers. Money lives in
`oxleaf-money`, the pure price calculations in `oxleaf-commerce-pricing`.

## Installing

Add the crate next to `oxleaf`, then install commerce with two lines:

```rust
// src/oxleaf.rs, in configure
ox.extension::<oxleaf_commerce::Commerce>();

// src/app.rs, after Oxleaf's provider
providers.add(oxleaf_commerce::CommerceServiceProvider::new(|c| {
    c.purchasable::<Product>();
    c.market(
        Market::new("eu")
            .label(Label::new("Europe").with("nl", "Europa"))
            .sites(&["demo-en", "demo-nl"])
            .currencies(&["EUR", "USD", "GBP"])
            .default_currency("EUR"),
    );
    c.rate_provider(EcbProvider::default());
}));
```

`Market` is `oxleaf_commerce::Market`, `EcbProvider` is `oxleaf_commerce::fx::EcbProvider` and
`Label` is `oxleaf::schema::Label`.

Commerce's migrations run with the site's own: `migrate` creates the `commerce_` tables.

### Daily rate import

From C-05 on, commerce adds one task to the site's scheduler: `commerce:exchange-rates-import`. It
runs daily at the provider's own time (16:00 UTC for `EcbProvider`, after the ECB publishes at
about 16:00 CET), or at the time a site sets with `rate_import_at("HH:MM")` (UTC);
`without_scheduled_rate_import()` turns it off. It fetches the rates of the configured rate
provider (`EcbProvider` unless `rate_provider(..)` names another, TC-CAT-04) before it opens a
transaction, then stores them with the source `provider:<name>`. A failed fetch stores nothing,
keeps the effective rates as they were and is reported once through the framework's error
reporting.

## Configuration

What shapes the shop is configured in code, in the closure of `CommerceServiceProvider::new`:

- `purchasable::<T>()` marks a content type of the site as purchasable; Oxleaf must register it.
- `market(..)` adds a market: a handle (`^[a-z][a-z0-9-]{0,31}$`), a label, its sites (a site is
  in at most one market), its ISO 4217 currencies and a default currency among them (without one,
  the first).
- `rate_provider(..)` picks where exchange rates are imported from: any
  `oxleaf_commerce::fx::RateProvider`. Its rates, stored with the source `provider:<name>`, are the
  legs of every cross rate. Without this call it is `EcbProvider` (base EUR). A site's own provider
  needs a name matching `^[a-z][a-z0-9_]*$` and an `import_at` time; a currency the provider does
  not publish needs a manual rate.
- `rate_import_at("HH:MM")` moves the daily import to another time (UTC);
  `without_scheduled_rate_import()` turns it off.

The app refuses to boot when this configuration names an unknown content type, site or currency,
or is otherwise invalid (such as a rate provider name outside `^[a-z][a-z0-9_]*$`, or an import time outside `00:00` to `23:59`); the error
starts with `oxleaf-commerce: `.

Environment variables are only for what differs per environment.

| Variable | Default | What it does |
|---|---|---|
| — | — | Commerce reads no environment variable yet. |

## Building

The crate enables no database driver: the site chooses one. `oxleaf` and `laravel-rust` do not
compile without a driver, so the crate builds through its test targets, which enable `oxleaf`'s
`testing` feature (Postgres and SQLite):

```shell
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

`oxleaf` is a path dependency on the cms checkout next to this repository (`../oxleaf`).
