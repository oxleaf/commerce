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
}));
```

`Market` is `oxleaf_commerce::Market` and `Label` is `oxleaf::schema::Label`.

Commerce's migrations run with the site's own: `migrate` creates the `commerce_` tables.

## Configuration

What shapes the shop is configured in code, in the closure of `CommerceServiceProvider::new`:

- `purchasable::<T>()` marks a content type of the site as purchasable; Oxleaf must register it.
- `market(..)` adds a market: a handle (`^[a-z][a-z0-9-]{0,31}$`), a label, its sites (a site is
  in at most one market), its ISO 4217 currencies and a default currency among them (without one,
  the first).

The app refuses to boot when this configuration names an unknown content type, site or currency,
or is otherwise invalid; the error starts with `oxleaf-commerce: `.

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
