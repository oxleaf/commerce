# oxleaf-commerce

The Oxleaf Commerce extension for [Oxleaf CMS](https://github.com/oxleaf/cms) on Laravel Rust: its
tables, configuration, actions, reads, capabilities, events and the daily rate import. Money lives in
`oxleaf-money`, the pure price calculations in `oxleaf-commerce-pricing`.

## Installing

Add the crate next to `oxleaf` (the first alpha installs from its git tag):

```toml
[dependencies]
oxleaf = "0.1.0-alpha.3"
oxleaf-commerce = { git = "https://github.com/oxleaf/commerce", tag = "v0.1.0-alpha.1" }
```

Then install commerce with two lines:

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

A purchasable type is one of the site's own content types, and it needs a place in the tree: a
content type that may hold it as a child (`#[content_type(children(Page, Product))]` on `Page`),
or leaves of it cannot be created.

A site that checks its sources with `cargo deny` (the starter kit does, with `unknown-git =
"deny"`) allows the two git repositories of the alpha in `deny.toml`:

```toml
[sources]
allow-git = ["https://github.com/oxleaf/commerce", "https://github.com/oxleaf/money"]
```

Commerce's migrations run with the site's own: `migrate` creates the `commerce_` tables.

## What commerce registers

`Commerce` registers everything under the namespace `commerce`; `extension_list` shows it.

- **Actions** (spec 11): 23 writes, such as `commerce_variant_create` and `commerce_prices_set`.
  Each but one is a generated command (`oxleaf:commerce-variant:create`) and an MCP tool of the
  same name, and none is user only, so agent tokens may write. The four deletes and
  `commerce_markets_prune` are destructive. `commerce_leaf_variants_sync` is neither a command nor
  a tool: only commerce itself runs it, from its listeners.
- **Reads** (spec 12): 13 reads, such as `commerce_variant_list` and `commerce_price_resolve`,
  each a command and an MCP tool too.
- **Capabilities, audit codes and target kinds**: see below; the audit log names commerce's
  changes with codes such as `commerce.prices_set` and targets such as `commerce.price_list`.
- **Tables**: the eleven `commerce_` tables, which only commerce's own actions write.
- **No admin screens yet**: every read and action is shaped for core's declarative resources,
  which commerce registers in a later block.

### Capabilities and roles

| Capability | Scope | Token scope that carries it | Allows |
|---|---|---|---|
| `commerce.catalog.view` | install | `view` | Reading options and variants |
| `commerce.catalog.manage` | install | `edit` | Writing options and variants |
| `commerce.prices.view` | site | `view` | Reading price lists, their prices and price resolution |
| `commerce.prices.manage` | site | `edit` | Writing price lists and prices |
| `commerce.rates.manage` | install | `edit` | Setting, pinning, clearing and importing exchange rates |
| `commerce.customers.view` | install | `view` | Reading customer groups and companies |
| `commerce.customers.manage` | install | `edit` | Writing customer groups and companies |

Commerce declares no roles: by default only Oxleaf's administrator holds these capabilities. A
site that wants a shop manager or a price viewer declares its own roles in Oxleaf's `configure`,
with the constants of `oxleaf_commerce::capabilities`:

```rust
use oxleaf::auth::{Capability, Role};
use oxleaf_commerce::capabilities;

// src/oxleaf.rs, in configure
ox.role(
    Role::new("shop-manager")
        .label("en", "Shop manager")
        .label("nl", "Winkelbeheerder")
        .capabilities(capabilities::ALL.map(Capability::from)),
);
ox.role(
    Role::new("price-viewer")
        .label("en", "Price viewer")
        .label("nl", "Prijzenlezer")
        .capabilities([Capability::from(capabilities::PRICES_VIEW)]),
);
```

Where a role is assigned decides what it covers. Catalog, customer and rate capabilities hold
everywhere once assigned on any site or site group. Price capabilities hold only on the sites of
the assignment, and a price list belongs to the sites of its markets:

- Viewing a list needs `commerce.prices.view` on at least one of its sites; list reads leave out
  the others.
- Writing a list or its prices needs `commerce.prices.manage` on every one of its sites, before
  and after the change. A shop manager on `demo-en` alone cannot change a list for the market
  that also holds `demo-nl`.
- Exchange rates are readable with `commerce.prices.view` on any site or with
  `commerce.rates.manage`.

### Daily rate import

Commerce adds the console command `commerce:exchange-rates-import` and schedules it on the site's
scheduler. It runs daily at the provider's own time (16:00 UTC for `EcbProvider`, after the ECB
publishes at about 16:00 CET), or at the time a site sets with `rate_import_at("HH:MM")` (UTC);
`without_scheduled_rate_import()` removes the task and keeps the command. `schedule:list` shows
the task, and the command imports by hand.

The command and the task fetch the rates of the configured rate provider before any transaction,
then dispatch `commerce_exchange_rates_import` as commerce itself: the audit entry has the actor
`{ "kind": "extension", "namespace": "commerce" }` and the source `extension`. The rates are
stored with the source `provider:<name>`. A failed fetch stores nothing, keeps the effective
rates as they were and is reported once through the framework's error reporting; the command
then exits 1, and the scheduler marks the task failed with its own report on top.

### Following the leaf lifecycle

The variants of a purchasable leaf follow it through core's trash (spec 13). Commerce listens to
core's `LeafTrashed`, `LeafRestored`, `LeafPurged` and `TrashEmptied` and dispatches
`commerce_leaf_variants_sync` as commerce itself, for the leaf and every descendant that moved
with it, except on a purge:

| Core event | Effect on the variants |
|---|---|
| `LeafTrashed` | `leaf_state: trashed`; they stop being sellable |
| `LeafRestored` | `leaf_state: present`; sellable again when active |
| `LeafPurged`, each leaf item of `TrashEmptied` | `status: archived`, `leaf_state: trashed`; their prices stay |

A purge archives only the variants of the leaves its event names. Core's events name only the
root of what moved, and an empty answer from core's storage can also mean that a leaf's site group
is no longer configured, so the variants of a purged leaf's descendants stay trashed, and so
unsellable, rather than archived on a guess.

The listeners run inline after core's commit, so the variants are in step when core's action
returns. Each change is audited as `commerce.leaf_variants_synced` and emits `LeafVariantsSynced`;
an event that touches no variant leaves no trace. The sync action is no command and no MCP tool,
and only commerce's own principal may run it. A failed sync is reported through the framework's
error reporting and not returned to the event bus: core's action stays as it was, and the event's
later listeners, the site's and other extensions', still run.

### Events

Each action emits one event after its commit, a public struct of `oxleaf_commerce::events` named
after what happened (`VariantCreated`, `PricesSet`, `ExchangeRatesImported`, …). It carries
core's `meta` (action, actor, source, time) and only the identifiers of what changed, so a
listener reads anything else it needs. A failed or unchanged write emits nothing. A site listens
with the framework's listeners, inline or queued:

```rust
use laravel::event::{Event, listener};
use oxleaf_commerce::events::PricesSet;

#[listener(queued)]
pub async fn refresh_prices(event: Event<PricesSet>) -> laravel::Result<()> {
    // event.price_list, event.variants and event.currencies changed: purge a cache, reindex, …
    Ok(())
}
```

A queued listener stores the event's `serde` form, so a member added to an event later carries
`#[serde(default)]`.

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
or is otherwise invalid (such as a rate provider name outside `^[a-z][a-z0-9_]*$`, or an
import time outside `00:00` to `23:59`); the error starts with `oxleaf-commerce: `.

### Removing a market

Removing a market from the configuration deletes nothing by itself, so a renamed or mistyped
market never loses its prices on a deploy. Until it is cleaned up, a price list on a removed
market is visible and changeable only for someone who manages prices on every site, such as the
administrator. Clean up with:

```shell
cargo run -- commerce:markets-prune --dry-run   # shows which lists would be deleted or changed
cargo run -- commerce:markets-prune
```

It deletes the lists whose markets are all removed, with their prices, and removes the removed
markets from the other lists. It runs as commerce itself and is audited as
`commerce.markets_pruned`.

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

`oxleaf` is the published crate; `sh scripts/check-core-main.sh` in the repository runs the same
checks against core's `main` in the cms checkout next to it (`../oxleaf`).
