# oxleaf-commerce

The Oxleaf Commerce extension for [Oxleaf CMS](https://github.com/oxleaf/cms) on Laravel Rust: its
tables, configuration, actions, reads, capabilities, events, the daily rate import, tax, shipping,
guest carts, orders, hosted payments and customer emails. Money lives in `oxleaf-money`,
the pure price, tax and shipping calculations in
`oxleaf-commerce-pricing`.

## Installing

Use these versions together in a Laravel Rust 0.7.0 application.

```toml
[dependencies]
oxleaf = "=0.1.0-beta.3"
oxleaf-commerce = "=0.1.0-alpha.8"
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
            .default_currency("EUR")
            .tax_origin("NL")
            .countries(&["NL", "BE", "DE", "US"])
            .default_country("NL")
            .preferred_shipping_method("NL", "postnl"),
    );
    c.tax_category("reduced", Label::new("Reduced").with("nl", "Verlaagd"));
    c.rate_provider(EcbProvider::default());
}));
```

`Market` is `oxleaf_commerce::Market`, `EcbProvider` is `oxleaf_commerce::fx::EcbProvider` and
`Label` is `oxleaf::schema::Label`.

Tax categories group variants that are taxed alike. `standard` ("Standard" / "Standaard") always
exists; `tax_category(handle, label)` adds another, with a handle of the form of a market's. Every
variant is in `standard` until `commerce_variant_create` or `commerce_variant_update` names another
configured category in its `tax_category`. A
market's `tax_origin` is the ISO 3166-1 alpha-2 code, in upper case, of the country whose tax rates
its prices that include tax contain. It is optional: a market without one still prices its pages.
A market's `countries` are the ISO 3166-1 alpha-2 codes, in upper case, it delivers to, in the
order a checkout offers them; the tax origin need not be one of them. They are optional too: a
market without countries prices its pages but quotes no shipping. An invalid or duplicate category,
a tax origin that is not an assigned country code, or a country that is not one or is listed twice
in one market, refuses the boot.

A purchasable type is one of the site's own content types, and it needs a place in the tree: a
content type that may hold it as a child (`#[content_type(children(Page, Product))]` on `Page`),
or leaves of it cannot be created.

Commerce's migrations run with the site's own: `migrate` creates the `commerce_` tables. After
the first `migrate`, and again after upgrading from a version that did not yet sell per site, run:

```shell
cargo run -- commerce:variants-sync
```

Until then commerce does not know where the leaves of existing variants are live, so every
existing variant is unsellable. The command writes that from core and is safe to run again: a run
that finds everything in step changes nothing.

## Product administration

The site can add three tabs to its product editor. Oxleaf supplies the tables,
dialogs, translations and conflict handling. The existing headless registration
continues to work. To enable the tabs and [Orders](#order-administration),
use the same type in both registrations
in place of `Commerce` and `CommerceServiceProvider::new`.

```rust
// src/oxleaf.rs
pub type Shop = oxleaf_commerce::CommerceAdmin<Product>;

// In configure, after registering the Product content type
ox.extension::<Shop>();

// src/app.rs, after Oxleaf's provider
providers.add(crate::oxleaf::Shop::provider(|c| {
    // Keep the site's markets, tax categories, gateways and other settings here.
    c.market(Market::new("eu").sites(&["demo-en", "demo-nl"]).currencies(&["EUR"]));
}));
```

`Shop::provider` marks the type as purchasable. For several product types,
declare their handles once and use that declaration for `Shop`.

```rust
use oxleaf::schema::ContentType;
use oxleaf_commerce::{CommerceAdmin, ProductTypes};

pub struct Catalogue;

impl ProductTypes for Catalogue {
    const HANDLES: &'static [&'static str] = &[Product::HANDLE, Ticket::HANDLE];
}

pub type Shop = CommerceAdmin<Catalogue>;
```

Save the product once to open its tabs. **Saving a Commerce dialog takes
effect immediately** across the sites sharing the record. It leaves the
product draft and publication state alone.

- **Variants** shows SKU, choices, status, availability on this site and stock.
  New variants start active. Enter one option code and value code per option
  using the choices shown in the form. A blank stock count disables tracking.
  Zero means out of stock. You can correct an archived variant's stock without
  restoring it. Restoring a variant leaves it inactive.
- **Options** manages option codes, labels and ordered values. Adding an option
  assigns the first value to existing variants. A value in use cannot be removed.
- **Prices** lists the fixed currencies of existing price lists, including
  the base currency. Enter a unit price such as `14.95` or `14,95` for EUR.
  Leave out thousands separators. Zero sets a free price. Remove a price with
  the separate confirmation. Keep a price from one unit while higher tiers exist.
  Derived currencies follow the price list. The last valid price save wins.

The catalogue and price permissions below apply independently. A manager can
change prices only on lists they manage across all affected sites. The tabs
add no storefront scripts, database migrations, CLI commands or MCP tools.

## Order administration

With the [admin registration](#product-administration), open **Commerce → Orders**.
The first market by name opens automatically. Choose another market to see its
orders. The market recorded at checkout stays with the order, even when a site
moves. A removed market remains available by its handle while you can read an
order there.

You need `commerce.orders.view` on the order's site. Search by the start of
an order number or enter the full checkout email address in the email filter
and select the search option. The email comparison ignores case and surrounding
spaces. Filter by status or outstanding VAT review. Open an order to see its
original items, shipping and totals, customer details, payment attempts and
email history. The financial status is independent of fulfillment.

With `commerce.orders.manage` on the same site, you can cancel an unpaid order,
mark a paid one as fulfilled or record a VAT decision. A cancellation can wait
for the payment provider. Check the order status before treating it as cancelled.
A VAT decision does not change the amount charged.

The Emails tab lets a manager request another overview or, for a settled
positive amount, a receipt. The request keeps the original address, mail
settings and link deadline. Check the history for the delivery outcome.

### Refunds and financial reviews

Open **Orders → Payments** on the order. The Payments and Refunds tables share
a reference for each attempt. For example, `ORD-2612001-02` is the second
attempt on order `ORD-2612001`. The table includes refunds made in the provider
dashboard. People who can read orders can see this history. To act, you need
`commerce.orders.manage` on the order's original site.

Choose a payment's actions menu. **Full refund** asks you to confirm the
remaining amount. **Partial refund** accepts a positive amount up to that
balance in the payment currency. For example, enter `4.95` or `4,95` for
EUR 4.95 and select **Request refund**. If the payment changed while the
dialog was open, reload the order and check the new balance first.

Commerce reserves the amount and the [payment worker](#hosted-payments-and-refunds)
checks the provider before submitting it. Refresh the tab to check progress.
Only a confirmed refund counts as returned money. A pending or uncertain refund
keeps its amount reserved. Check an uncertain outcome with the provider before
requesting another refund. Refunding money leaves the order, inventory and
customer emails unchanged.

Review a chargeback, late payment or duplicate payment separately. Each action
records the selected reason without moving money. The payment shows the latest
decision, who made it and when. The audit log keeps all decisions. Operational
warnings such as a missing payment notification clear only after recovery.

### Upgrading an existing shop

Run `migrate` before reopening checkout, including on headless installations.
Pause old writers during this upgrade. The migration reads encrypted customer
details in batches and adds a keyed index for exact email matches. It needs the
original application keys. If an order cannot be decrypted, restore the required
keys and rerun the migration. Keep earlier keys in `APP_PREVIOUS_KEYS` when
rotating `APP_KEY` so earlier orders remain readable and searchable. After a
rotation, clear any active email filter and enter the address again. Old
filter links cannot include new orders and are rejected.

The payment migration numbers earlier attempts on each order by creation time
and then id. It preserves all existing payment ids and refund associations.
Stop old payment writers before migrating and restart workers on the new version.

## What commerce registers

`Commerce` registers everything under the namespace `commerce`; `extension_list` shows it.

- Commerce registers 53 actions. Of these, 40 have both a CLI command and an MCP tool.
  Commerce handles visitor changes, catalogue synchronization, cleanup, confirmation
  of payments and provider results internally.
- All 29 reads have a command and an MCP tool, including `commerce_tax_calculate`,
  `commerce_shipping_quote`, `commerce_cart_list` and `commerce_cart_get`.
- **Capabilities, audit codes and target kinds**: see below; the audit log names commerce's
  changes with codes such as `commerce.prices_set` and targets such as `commerce.price_list`.
- Only commerce's own actions write the 27 `commerce_` tables.
- `CommerceAdmin` also registers the product tabs, their form actions and reads,
  and the Orders screen with its admin-only reads and refund forms.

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
| `commerce.tax.view` | install | `view` | Reading tax categories, zones and rates, and calculating tax |
| `commerce.tax.manage` | install | `edit` | Writing tax zones and rates |
| `commerce.shipping.view` | install | `view` | Reading shipping methods and quoting shipping |
| `commerce.shipping.manage` | install | `edit` | Writing shipping methods |
| `commerce.carts.view` | every site | `view` | Listing and inspecting active carts |
| `commerce.carts.manage` | every site | `edit` | Editing active carts |
| `commerce.orders.view` | site | `view` | Inspecting orders, payments, refunds, exceptions and email history on that site |
| `commerce.orders.manage` | site | `edit` | Placing, cancelling and fulfilling orders, assessing VAT, starting payments, reviewing exceptions, requesting refunds and resending order emails |

Commerce declares no roles: by default only Oxleaf's administrator holds these capabilities. A
site that wants a shop manager, a price viewer or a tax reader declares its own roles in Oxleaf's
`configure`, with the constants of `oxleaf_commerce::capabilities`. The following example uses
`ALL`, which includes the cart and order permissions.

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
ox.role(
    Role::new("tax-viewer")
        .label("en", "Tax viewer")
        .label("nl", "Btw-lezer")
        .capabilities([Capability::from(capabilities::TAX_VIEW)]),
);
```

Where a role is assigned decides what it covers. Catalog, customer, rate, tax and shipping
capabilities hold everywhere once assigned on any site or site group. Price capabilities hold only
on the sites of the assignment, and a price list belongs to the sites of its markets:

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

### Where a variant is sellable

A variant is sellable on a site when it is `active`, its leaf is not in the trash, the site is in
a market, and its leaf is live on that site: enabled there with every ancestor and with a published
version. A draft, a scheduled first publish and a leaf disabled on the site, directly or through a
parent, are not live; a live leaf with a scheduled update pending stays live. A site in no market
sells nothing.

`commerce_variant_list` and `commerce_variant_get` take an optional `site`: their `sellable`
member, and the list's `sellable` filter, are then about that site, and without it about any site
of any market. A site the installation does not have is not found. `commerce_price_resolve`
returns `sellable` for the site or market asked for, and prices an unsellable variant all the
same, so a price can be previewed before the variant is on sale.

### Following the leaf lifecycle

The variants of a purchasable leaf follow it through core's trash and its live state. Commerce
listens to core's `LeafTrashed`, `LeafRestored`, `LeafPurged`, `TrashEmptied`, `LeafPublished`,
`LeafUnpublished`, `LeafEnabled`, `LeafDisabled` and `LeafMoved` and dispatches
`commerce_leaf_variants_sync` as commerce itself, for the leaf and the descendants the change
reached: those that moved with it through the trash or the tree, except on a purge, and those an
enable or disable cascaded to:

| Core event | Effect on the variants |
|---|---|
| `LeafTrashed` | `leaf_state: trashed`; they stop being sellable |
| `LeafRestored` | `leaf_state: present`; sellable again when active, where the leaf is live, which a disabled parent prevents |
| `LeafPurged`, each leaf item of `TrashEmptied` | `status: archived`, `leaf_state: trashed`; their prices stay |
| `LeafPublished`, `LeafUnpublished` | Whether the leaf is live on the event's site, as core holds it after the change |
| `LeafEnabled`, `LeafDisabled` | Whether the leaf, and each descendant the change cascaded to, is live on the event's site |
| `LeafMoved` to another parent | Whether the leaf and the leaves below it are live on each site, now that they hang under another parent |

The publish, unpublish, enable, disable and move rows change no variant, only where it is sellable, and
a scheduled publish or unpublish is followed like one by hand. A first variant on a leaf that is
already live is sellable at once: creating it reads where the leaf is live from core.

A purge archives only the variants of the leaves its event names. Core's events name only the
root of what moved, and an empty answer from core's storage can also mean that a leaf's site group
is no longer configured, so the variants of a purged leaf's descendants stay trashed, and so
unsellable, rather than archived on a guess.

The listeners run inline after core's commit, so the variants are in step when core's action
returns. Each change is audited as `commerce.leaf_variants_synced` and emits `LeafVariantsSynced`;
an event that touches no variant leaves no trace. The sync action is no command and no MCP tool,
and only commerce's own principal may run it. A failed sync is reported through the framework's
error reporting and not returned to the event bus: core's action stays as it was, and the event's
later listeners, the site's and other extensions', still run. `commerce:variants-sync` brings
every variant in step after a missed sync; it never archives a variant, and a leaf core no longer
has is live nowhere.

Catalogue edits from the admin, CLI and MCP lock the product's localizations
before checking the options and variants. Concurrent requests cannot create
two SKUs with the same option combination. The event listeners still run after
the CMS commits. The lock applies while the product exists.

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

## Prices on a site's pages

Commerce shows a visitor the variants, prices and sellability of a purchasable leaf through core's
props extensions: `oxleaf_commerce::storefront::ProductData` for the leaf's own page, and
`oxleaf_commerce::storefront::offers` for an overview. The cart has [separate JSON routes](#guest-carts).

### The product page

Register `ProductData` on the renderer, once per purchasable content type with pages:

```rust
// src/oxleaf.rs, in configure
ox.renderer(renderer).extend("shirt", oxleaf_commerce::storefront::ProductData);
```

The content type must be routable, or the boot stops. Its pages then carry `data.commerce`:

```json
{
  "commerce": {
    "currencies": [
      { "code": "EUR", "exponent": 2 },
      { "code": "USD", "exponent": 2 },
      { "code": "GBP", "exponent": 2 }
    ],
    "default_currency": "EUR",
    "options": [
      {
        "handle": "colour",
        "label": "Colour",
        "values": [
          { "handle": "red", "label": "Red" },
          { "handle": "blue", "label": "Blue" }
        ]
      }
    ],
    "variants": [
      {
        "id": "0193a5b2-7c1e-7d3a-9f00-4b6c2e8d1a01",
        "sku": "TEE-RED",
        "option_values": { "colour": "red" },
        "sellable": true,
        "in_stock": true,
        "prices": {
          "EUR": { "amount": 1995, "currency": "EUR", "prices_include_tax": true },
          "GBP": { "amount": 1762, "currency": "GBP", "prices_include_tax": true },
          "USD": { "amount": 2199, "currency": "USD", "prices_include_tax": true }
        }
      },
      {
        "id": "0193a5b2-7c1e-7d3a-9f00-4b6c2e8d1a02",
        "sku": "TEE-BLUE",
        "option_values": { "colour": "blue" },
        "sellable": true,
        "in_stock": true,
        "prices": {
          "EUR": { "amount": 1795, "currency": "EUR", "prices_include_tax": true },
          "GBP": { "amount": 1585, "currency": "GBP", "prices_include_tax": true },
          "USD": { "amount": 1999, "currency": "USD", "prices_include_tax": true }
        }
      }
    ]
  }
}
```

- `currencies` are those of the site's market in configured order; `exponent` is the number of
  decimals of the currency (EUR 2, JPY 0). `default_currency` is the one to start on.
- `options` are the leaf's options by position, and `variants` its `active` variants by position;
  `option_values` maps an option handle to a value handle. A leaf without variants has empty
  `variants`. `options` lists every value of an option, also one whose only variants are inactive
  or archived, so a template that builds a picker from it offers only the values some entry of
  `variants` has.
- `prices` has one key per currency of `currencies`: the price of one unit in minor units (1995 is
  € 19.95), or `null`.

The page carries every currency of the market, so a currency dropdown in the site's template
switches between `prices.<CODE>` in the browser, without a request. Formatting money is the
template's: divide by `10 ** exponent`, as in

```js
const { commerce } = props.data; // null on a site in no market
let code = commerce?.default_currency;

function priceOf(variant) {
  const price = variant.prices[code];
  if (price === null) return null;
  const { exponent } = commerce.currencies.find((currency) => currency.code === code);
  return new Intl.NumberFormat(props.site.locale, {
    style: "currency",
    currency: code,
    minimumFractionDigits: exponent,
    maximumFractionDigits: exponent,
  }).format(price.amount / 10 ** exponent);
}

// the dropdown's change handler sets `code` and renders the prices again
```

### Overviews

`offers(site, leaves)` gives one `Offer` per leaf, in the order given, for a site's own props
extension on a page that lists products, such as a category page. Here a `Shelf` content type has a
field `products: Vec<Rel<Shirt>>`:

```rust
use oxleaf::action::{ErrorData, ErrorKind};
use oxleaf::delivery::{BoxFuture, LeafProps, PropValue, PropsContext};
use oxleaf::id::LeafId;
use oxleaf::Error;
use serde_json::{Map, Value};

fn shelf_offers<'a>(
    cx: &'a PropsContext<'a>,
    props: &'a LeafProps,
) -> BoxFuture<'a, Result<Map<String, Value>, Error>> {
    Box::pin(async move {
        let leaves: Vec<LeafId> = match props.fields.get("products") {
            Some(PropValue::Leaves(shirts)) => shirts.iter().map(|shirt| shirt.id).collect(),
            _ => Vec::new(),
        };
        let offers = oxleaf_commerce::storefront::offers(cx.site(), &leaves).await?;
        let offers = serde_json::to_value(offers)
            .map_err(|error| Error::new(ErrorKind::Internal, error.to_string(), ErrorData::None))?;
        Ok(Map::from_iter([("offers".to_owned(), offers)]))
    })
}

// src/oxleaf.rs, in configure
ox.renderer(renderer)
    .extend("shirt", oxleaf_commerce::storefront::ProductData)
    .extend("shelf", shelf_offers);
```

An offer serializes as the page data does:

```json
{
  "leaf": "0193a5b2-6f00-7a10-8c00-2d4e6f8a0b01",
  "sellable": true,
  "from": {
    "EUR": { "amount": 1795, "currency": "EUR", "prices_include_tax": true },
    "GBP": { "amount": 1585, "currency": "GBP", "prices_include_tax": true },
    "USD": { "amount": 1999, "currency": "USD", "prices_include_tax": true }
  },
  "varies": { "EUR": true, "GBP": true, "USD": true }
}
```

`from` is, per currency of the market, the lowest price among the leaf's sellable variants, or
`null`; `varies` says whether those variants have different prices there, so the template writes
"from € 17.95" or "€ 19.95". The lowest price compares amounts as stored, also when one list
includes tax and another does not. A leaf that is unknown or has no active variant gives an offer
that is not sellable, with `null` and `false` for each currency.

### The rules

- **Anonymous unit prices from default lists only.** Prices are those of one unit for a visitor who
  is not signed in, at the app's now, in the market of the site, from the `default` price lists:
  the same as `commerce_price_resolve` gives for that input. Group and company lists, and quantity
  tiers, are not shown.
- **The same for every visitor.** The data depends on the site and the leaves only, never on a
  cookie, header, session or query string, and it names no price list, rate, margin or reason, nor
  an inactive or archived variant.
- **`null` when there is no price.** A currency in which no list gives a price is `null`. So is a
  price whose calculation fails on a list's stored data, such as an invalid rounding rule: the
  failure is reported through the framework's error reporting, once per page for each list and
  currency, so every view of such a page reports it again; the page still renders, and no other
  list stands in. A failing database fails the page, as for every props extension.
- **`sellable` per site.** `sellable` is whether the variant is sellable on the request's site (see
  [Where a variant is sellable](#where-a-variant-is-sellable)). Buying also requires a price in
  the chosen currency and enough stock. A draft still shows `sellable: false` in preview.
- **Stock.** The product page gives `in_stock: true` when stock is untracked or positive.
  The cart checks the requested quantity against current stock. Only catalogue readers see the
  actual count.
- **A site in no market** gets `commerce: null` on the page, and offers that are not sellable and
  have no prices.
- **A fixed number of queries.** One page, or one call of `offers`, runs the same number of queries
  however many variants, leaves, currencies and stored rates there are; it reads exchange rates
  only when a list in play derives a currency, and then only the rates into the currencies in play
  that can decide the price now, not their history. `offers` with no leaves runs none. Its queries
  bind one parameter per leaf, so pass a long overview in pages of a few thousand leaves at most.

### Caching these pages

Commerce cannot yet tell a shared page cache when a page with prices goes stale. A site that puts
its own shared cache in front of these pages must purge it after a change to a price, variant,
option, price list or exchange rate (the events of `oxleaf_commerce::events` mark each one), and
when a price list starts or ends, or a manual exchange rate set with a future `observed_at` takes
effect, which no event marks: bound the cached page's lifetime by the next `starts_at` or
`ends_at` of the lists in play and the next such rate, or keep it short.

## Tax

Commerce calculates the tax of a set of lines for a destination. The calculation itself is
`oxleaf_commerce_pricing::calculate_tax`, a pure function; commerce supplies the configuration,
the zones and rates from its tables, and the read `commerce_tax_calculate`.

### Categories and tax origin

Categories and each market's `tax_origin` are configured in code (see [Installing](#installing)).
A variant's `tax_category` decides which rate taxes it; `commerce_tax_category_list` lists the
categories, `standard` first, then in the order they are declared, and `commerce_market_list`
shows each market's `tax_origin` (`null` without one). The tax origin is the country whose rates a
market's prices that include tax contain: a price that includes tax has that country's tax taken
out before the destination's tax is added.

### Zones and rates

Zones and rates are data, written through actions (`commerce_tax_zone_create`, `_update`,
`_delete`, and the same for `commerce_tax_rate_`) and audited as every commerce write is.

- A **zone** has a handle, a name and its members: countries, as ISO 3166-1 alpha-2 codes, or a
  region of one, as an ISO 3166-2 code (`{ "country": "ES", "region": "ES-CN" }`). A country or
  region belongs to at most one zone. A destination with a region is looked up by its region
  first, then by its country, so a zone for the Canary Islands beats the zone for Spain.
  Deleting a zone deletes its members and rates.
- A **rate** belongs to a zone and a configured category, and is a percentage from 0 up to but not
  including 100 with at most four decimals, stored canonical (`"21.0"` is stored as `"21"`). It
  may start and end: the rate in effect at a moment has started (start included) and not yet
  ended (end excluded). Two rates of one zone and category whose periods overlap are refused, so
  a change of rate is a new rate that starts where the old one ends.
- A category removed from the configuration keeps its rows; a calculation that meets it fails.

### The calculation

`commerce_tax_calculate` takes a `site` or `market`, a `destination`, a `buyer`
(`{ "kind": "consumer" }` or `{ "kind": "business", "vat_number_verified": true }`), `lines`
(`[{ "variant", "quantity" }]`), a `currency`, an optional `shipping` (`{ "amount",
"includes_tax" }`) and an optional `at`. It resolves each line's price as an anonymous customer
would see it, and taxes the line in its variant's category:

- **Net:** a line whose price includes tax has its net computed with the origin's rate,
  `round(amount / (1 + origin rate / 100))`; otherwise the net is the amount.
- **Tax:** `round(net × destination rate / 100)`. When the line includes tax and both rates are
  equal, the tax is the amount less the net, so a customer in the origin country pays exactly
  the price on the page. Rounding is half away from zero, to the currency's minor unit.
- **Reverse charge:** a business buyer with a verified VAT number, in another EU member state than
  the origin, pays no tax on any line or the shipping. An unverified number counts as none.
- **Shipping** is split over the lines' categories by their share of the total net, the minor
  units left over by rounding going to the largest remainders (ties to the category declared
  first). Without lines, or with no net value, it is all `standard`. Each part is taxed as a line
  of its category.
- **The result** gives each line's and shipping part's zone, rate, origin rate, net, tax and
  gross, the totals, and the taxes summed per zone, category and rate.
- **No partial result:** a missing rate for the destination, or for the origin of a line that
  includes tax, fails the whole calculation with `commerce.tax.noRate` and the country, region,
  category and role looked up; a line or shipping that includes tax, on a market without a tax
  origin, fails with `commerce.tax.noOrigin`. Nothing is silently left untaxed.

### Who may do what

Reading categories, zones and rates, and calculating tax, needs `commerce.tax.view`; writing zones
and rates needs `commerce.tax.manage`. Both are install-wide and carried by an agent token's
`view` and `edit` scopes, so agents may write zones and rates. A site gives them to roles of its
own, as the `tax-viewer` role in [Capabilities and roles](#capabilities-and-roles) shows;
`capabilities::ALL` includes both.

## Shipping

Commerce says what each shipping method of a market costs for a shipment, or why it does not
apply. The quote itself is `oxleaf_commerce_pricing::quote_shipping`, a pure function; commerce
supplies the market's countries from the configuration, the methods from its tables, the priced
lines, and the read `commerce_shipping_quote`. Shipping prices are entered per currency: no
exchange rate derives them.

### Countries of a market

A market delivers to the countries of its `countries` (see [Installing](#installing)), and
`commerce_market_list` shows them in their order (`[]` without any). A quote for a country outside
them is refused, so a market without countries quotes no shipping.

### Methods

Methods are data, written through `commerce_shipping_method_create`, `_update` and `_delete`, and
audited as every commerce write is. A method such as `postnl` has:

- a unique **handle** and one configured **market**; an unknown market is refused
  (`commerce.shippingMethod.market.unknown`).
- **names** per locale, at least one, kept in the order given
  (`{ "nl": "Afhalen in de winkel", "en": "Pick up in store" }`). A quote for a site shows the
  name of the site's locale, else the first one given; a quote for a market shows the first one
  given.
- an optional **carrier**, only a name; a **status**, `active` (the default) or `inactive`; and a
  **position** of at least 0. Methods are listed and quoted by position, then handle.
- **countries**: some of the market's countries, or none for all of them. A country outside the
  market is refused (`commerce.shippingMethod.country.notInMarket`).
- **rates**: weight tiers per currency of the market, each an amount in minor units of at least
  0 from a `min_weight_g` on (`{ "EUR": [{ "min_weight_g": 0, "amount": 495 }, { "min_weight_g":
  2000, "amount": 695 }] }`). A shipment pays the tier with the greatest `min_weight_g` at or below
  its weight. Each currency given needs a tier at 0 g (`commerce.shippingMethod.rates.noBase`),
  its weights are each named once, and a currency outside the market is refused
  (`commerce.shippingMethod.currency.notInMarket`). A currency without rates has no price.
- **free_from**: per currency of the market, the goods total from which a shipment costs nothing
  (`{ "EUR": 10000 }`).
- an optional **max_weight_g** of at least 1 g: a heavier shipment does not apply; one of exactly
  that weight does.
- **prices_include_tax**: whether the amounts include tax. The quote's amount and this flag are
  the `shipping` (`{ "amount", "includes_tax" }`) the tax calculation splits and taxes.

`commerce_shipping_method_update` takes the method's `base_version`; a field left out keeps its
value, `carrier` and `max_weight_g` set to `null` are cleared, and countries, rates and free-from
amounts each replace the stored ones as a whole. Moving a method to another market checks the
countries and currencies it keeps against that market. Deleting a method deletes its countries,
rates and free-from amounts. `commerce_shipping_method_list` filters by `market`, finds by `q`,
the start of the handle or of any name (case sensitive), and sorts by `position` (the default),
`handle` or `-updated_at`, with the handle breaking ties; `commerce_shipping_method_get` gives one
method with its version.

### The quote

`commerce_shipping_quote` takes a `site` or `market`, a `destination` (`{ "country": "NL" }`; a
region is ignored), a `currency` and `lines` (`[{ "variant", "quantity" }]`). It prices each line
as an anonymous customer would see it now, as `commerce_tax_calculate` does:

- the **goods total** is the sum of the lines' amounts, before tax and shipping;
- the **weight** is the sum of each variant's `weight_g` times its quantity, and unknown when a
  variant has no weight.

It returns `{ "items": [..] }`, one option for every method of the market, in method order:

```json
{ "method": "postnl", "name": "PostNL", "carrier": "PostNL", "available": true,
  "amount": 695, "currency": "EUR", "prices_include_tax": true, "free": false, "reason": null }
```

A method that does not apply has `available: false`, `amount: null` and the first `reason` that
holds, in this order:

| Reason | When |
|---|---|
| `inactive` | The method's status is `inactive` |
| `country_not_served` | The method's countries leave out the destination |
| `no_price_in_currency` | The method has no rates in the currency, or none at or below the weight |
| `weight_unknown` | The weight is unknown, and the method has a tier above 0 g or a maximum weight |
| `too_heavy` | The weight is above the method's maximum weight |

A method with only a tier at 0 g and no maximum weight still applies to a shipment of unknown
weight. An available method costs 0, with `free: true`, when the goods total is at least its
`free_from` in the quote's currency. A checkout offers only the available options; the others tell
the shop why a method is missing. A destination outside the market's countries fails the whole
quote with `ValidationFailed` at `destination.country` and `commerce.shipping.countryNotInMarket`,
and the quote fails as `commerce_tax_calculate` does on a variant or price that does not exist.

### Who may do what

Reading methods needs `commerce.shipping.view`; writing them needs `commerce.shipping.manage`.
Both are install-wide and carried by an agent token's `view` and `edit` scopes, so agents may
write methods. The quote prices lines, so it needs `commerce.shipping.view` and
`commerce.prices.view` on a site of the market. `capabilities::ALL` includes both shipping
capabilities.

## Guest carts

Run `migrate` to add `commerce_carts`, `commerce_cart_lines` and nullable `stock` on variants.
Set a non-negative number of units through `commerce_variant_create` or `commerce_variant_update`.
Omit `stock` on update to keep it, or send `null` to stop tracking it. Existing variants start
untracked. Putting a variant in a cart reserves no stock.

### Storefront requests

Use the absolute path `/commerce/{site}/cart` on the site's host, for example
`/commerce/demo-en/cart`. Use the site handle even when pages live under a language prefix.
Send `Accept: application/json` and send bodies as `application/json`. Use the normal Laravel
web cookies and CSRF protection. A GET establishes the session and supplies the `XSRF-TOKEN`
cookie. Send that cookie's decoded value in `X-XSRF-TOKEN` on writes. A same-origin Axios
client handles this automatically.

| Method | Path relative to the cart | JSON body | Result |
|---|---|---|---|
| GET | root | none | Preview the current cart without a database write |
| POST | `/refresh` | none | Apply corrections when opening the cart or switching languages |
| POST | `/lines` | `{"variant":"<uuid>","quantity":2}` | Add units to a line, defaulting to one |
| PATCH | `/lines/{variant}` | `{"quantity":3}` | Set a positive quantity |
| DELETE | `/lines/{variant}` | none | Remove a line |
| PATCH | root | `{"currency":"EUR","destination":{"country":"NL"},"shipping_method":"postnl"}` | Change just the choices supplied |
| DELETE | root | none | Forget the cart, its choices and its cookie |

Every successful response gives the current cart. Each line contains its variant, quantity,
unit price, amount and `prices_include_tax`. Prices use the current anonymous quantity tier.
Amounts are integers in minor units. A new request above stock fails with 422. If a line
already in the cart loses availability or its price, the next refresh removes it. If fewer
units remain, it reduces the quantity and prices the new tier. Show the visitor the returned
`changes` before replacing the local view. A GET previews the same corrections.

A separate encrypted HttpOnly cookie named `commerce_cart_<market>` belongs to `/commerce`.
Sites of one market share a cart wherever the configured cookie domain allows it. A site
outside the market cannot use that cookie. Only a change by the visitor renews the cart's
30-day lifetime. Reading or editing it through management keeps the same expiry. Expired
carts are inaccessible immediately. A cart locked for payment stays until the order changes state. The scheduler runs
`commerce:carts-prune` daily to remove them and their lines. Product pages remain independent
of these cookies.

### Estimates and choices

A market can set a `default_country` for estimates and a `preferred_shipping_method` per
delivery country. Both countries must be served by the market. The tax origin can differ.
The visitor's explicit `destination` (country and optional region) and `shipping_method`
take precedence. A shipping method requires an explicit country. You can replace that country,
but clearing it returns 422. Send `shipping_method: null` to clear just the method. The cart
stores only explicit choices.

For example, one item at €19.95 including Dutch VAT and a preferred €4.95 delivery gives an
estimated total of €24.90. The response keeps `destination` and `shipping_method` null and
reports the assumptions in `calculation.country`, `calculation.method` and
`calculation.estimated`. With the Netherlands and free pickup explicitly selected, the total
becomes €19.95 and `estimated` is false.

An empty cart or one without a known destination has `calculation: null`. Otherwise the
calculation lists only available `options` in the site's language and shows net, tax and gross
for the goods. Without an applicable selection or preference, `shipping` and `total` are null,
even if a free option exists. A missing tax rate gives a `problem` and no total. Recalculate
before placing an order.

### Managing active carts

`commerce_cart_list` returns the most recently changed carts first and accepts `market`,
`page` and `per_page`. `commerce_cart_get` takes `cart`, the id from the list. Both require
`commerce.carts.view` on every site of the installation. `commerce_cart_update` requires
`commerce.carts.manage` on every site. A token must also carry the corresponding scope on
each site. No operation returns the cart credential. If the last site used has left the market,
the list and detail show the first remaining site, which supplies the live calculation.

To replace a quantity, pass the cart id, the version you read and one change.

```json
{
  "cart": "0193a5b2-7c1e-7d3a-9f00-4b6c2e8d1a00",
  "base_version": 1,
  "change": {
    "type": "set",
    "variant": "0193a5b2-7c1e-7d3a-9f00-4b6c2e8d1a01",
    "quantity": 2
  }
}
```

Other changes are `add` with a variant and optional quantity, `remove` with a variant, and
`choices` with the same fields as a visitor's PATCH. A stale version fails without changing
the cart. Guest writes are audited as commerce and management writes as the user or token.

## Guest checkout and orders

Run `migrate` to add orders, their lines and the order number sequence. The upgrade also
widens the stock count on PostgreSQL to match the signed 64-bit quantities in the cart.
SQLite already supports that range.

### Review before placing

Use the same cookies, JSON headers and CSRF protection as on the cart. Send the actual
delivery address and a chosen method. For example, POST to `/commerce/demo-en/checkout`.

```json
{
  "email": "guest@example.test",
  "billing": {
    "name": "Robin Example",
    "line1": "Voorbeeldstraat 10",
    "postal_code": "1234 AB",
    "city": "Utrecht",
    "country": "NL"
  },
  "same_as_billing": true,
  "shipping_method": "postnl"
}
```

Set `same_as_billing` to false and supply `shipping` in the same form for a different delivery
address. Both countries must be served by the market. An address may also have `company`,
`line2` and a region such as `NL-UT`. The top-level `phone` and `vat_number` are optional.
Each market that takes orders ships from its `tax_origin`.

For a positive total, [enable payments](#hosted-payments-and-refunds) on the order site.
The review selects the only eligible gateway automatically. With several, handle
`gateway_required` by showing the handles in `error.details.gateways` and resubmit the
review with the chosen `gateway`. When none can process the amount, `payment_unavailable`
leaves the cart editable. The confirmation binds the chosen gateway to the offer.

Show the returned `cart`, `currency`, `net`, `tax`, `gross` and any VAT warning to the guest.
Amounts use the currency's minor unit. No stock or order number is reserved. The response's
encrypted `confirmation` is valid for 15 minutes on this site and cart. Keep it private.
After the guest accepts the offer, POST only that value to `/commerce/demo-en/orders`.

```json
{ "confirmation": "<confirmation from the checkout response>" }
```

Placement checks the live prices, quantities, availability, delivery, tax and VAT review state
again. A `409` with reason `checkout_changed` includes the differences under `error.details`
as `changes`, `before` and `after`. Show the revised amounts and request a new checkout review
and explicit confirmation. With `checkout_expired`, start a new review. A shortage or an
unavailable method must be corrected before placement. A stock change that still leaves enough
units does not change the offer.

A successful response contains the number, status, amounts and a signed `link`. Retrying the
same submission with the same credential cannot create another order. Anyone with the link
can see only status, currency and amounts for 30 days from placement. Do not log or publish it.
Use the [payment flow](#paying-an-order) below. The payment window defaults to 24 hours.

### Numbering and the cart

One sequence serves all sites. Set the prefix and IANA time zone on the commerce builder.
The defaults are `ORD-` and `UTC`.

```rust
c.order_number_prefix("ORD-")
    .order_number_timezone("Europe/Amsterdam");
```

The first order in December 2026 is `ORD-2612001`. The counter restarts in January with
`ORD-2701001`. It can grow past 999. Changing only the prefix continues the same counter.

A placed order with a positive total starts in `awaiting_payment`. Its lines, exchange rates, tax breakdown and
shipping price are frozen. The cart reports `locked: true` and shows those amounts. Visitor and
management changes, refreshes and deletion are blocked. The cleanup command skips the cart.
Payment, cancellation and expiry discard it and leave the order intact.

When the final total including delivery and tax is zero, placement returns `paid` with
`no_payment_required: true`, takes stock once and retires the cart. No payment is created.
Free goods with a shipping charge still require a gateway.

For a positive total only a verified webhook can mark an order `paid`. Confirmation deducts
tracked stock exactly once. If stock has fallen short, accept payment, allow negative stock and
flag `oversold`. A manager can mark a paid order `fulfilled`. Only an awaiting order can be
`cancelled` or `expired`. Neither transition deducts stock.

The lowest supported stock count is `-9223372036854775808`. If a payment would take any
variant below it, confirmation returns a `stock_out_of_range` conflict identifying the variant
in `details.variant`. The order stays in `awaiting_payment`, the cart stays locked and all
stock counts remain unchanged. An administrator must correct the stock before the same
payment confirmation can be retried. Find the recorded receipt on the payment worklist.
The receipt can be refunded immediately. The scheduler still applies the original stock
deduction once after correction and preserves the refund. Do not charge the customer again.

### VAT review

With a VAT number, the checkout sends only its prefix and national part to the European
Commission's VIES service. An invalid number gives a field error. An unavailable check keeps
the ordinary tax and sets `vat_unverified`. A potential intra-Community supply of goods also
requires manual review, even with a valid number. The checkout charges the ordinary VAT while
the shop checks the evidence. The tax calculation can still model reverse charge separately.

Use `commerce_order_list` with `{"vat_review":"pending"}` for the worklist. It omits cancelled
and expired orders. Record `vat_due` or `correction_required` through
`commerce_order_vat_review` with `order`, `base_version` and `outcome`. The order records who
reviewed it and when. A review leaves the original charge untouched. Corrections, credit notes
and refunds require a separate step.

### Order operations

- `commerce_order_list` accepts `site`, `status`, `vat_review`, an order-number prefix `q`,
  `page` and `per_page`. `commerce_order_get` takes `order`, the id from the list. Only detail
  shows the buyer's contact information and addresses. Site permissions are applied before
  counting and paging.
- For a staff-assisted purchase, `commerce_checkout_review` takes `site`, `cart` and the
  `checkout` object above. The same principal submits `site`, `cart` and `confirmation` to
  `commerce_order_place`. Both require cart management across the installation and order
  management on the order's site.
- `commerce_order_cancel` and `commerce_order_fulfill` take `order` and `base_version`.
  An agent needs the same site permissions as a person and the corresponding token scopes.

Contact and address data are encrypted with Laravel's application key. Keep the keys needed
for existing orders and backups when rotating `APP_KEY`. Laravel can read older records with
`APP_PREVIOUS_KEYS`. Protect earlier keys as carefully as the current one.

## Hosted payments and refunds

Run `migrate` to add `commerce_payments`, `commerce_refunds` and the payment link on orders.
Unpaid development orders created before gateway selection have no selected gateway.
They cannot start payment. Cancel or expire those orders and place a fresh one.
Enable at least one gateway on every site that sells for a positive amount. In the
`CommerceServiceProvider::new` closure, after defining the market, add the following.

```rust
c.payment_gateways("demo-en", &["mollie"])
    .payment_return_path("demo-en", "/order/thanks")
    .payment_gateways("demo-nl", &["mollie"])
    .payment_return_path("demo-nl", "/bestelling/bedankt")
    .payment_window_hours(24);
```

| Environment variable | Default | Purpose |
|---|---|---|
| `COMMERCE_MOLLIE_KEY` | Unset | Server-side API key for the installation's shared Mollie profile. Use a test key for integration testing. |

Store the key in the site's secret configuration. Keep it out of source control and client
responses. A missing key disables Mollie. A site with an empty gateway list can still use
the catalogue. Register a site's own implementation of
`oxleaf_commerce::payments::PaymentProvider` with `c.payment_provider(provider)` before
enabling its handle. Use the same handle for the lifetime of those payments. Disabling a
gateway on a site stops new attempts. Keep its credentials available to process earlier
payments and refunds.

Run the Laravel scheduler every minute. It runs `commerce:payments-sync` for staff requests,
interrupted creates, pending refunds, cancellation, settlement recovery and expiry.
Installations with several scheduler hosts need a shared cache for scheduler locks.
The overlap lock expires after ten minutes so another runner can recover a crashed request.
Commerce retries a submitted payment create only with the original terms, credential
and request identity, within 59 minutes of the first submission. If the result is still
uncertain, reconcile with the provider before taking further action. A refund with an
unknown result is never automatically resubmitted.
To process a batch manually run `cargo run -- commerce:payments-sync`.

### Paying an order

1. On a single confirmation by the shopper, place the reviewed order and keep the signed
   `link` private. When nothing is due, show the successful order and stop here.
2. Immediately POST `{}` as JSON to that exact signed URL with the same CSRF protection as
   the cart. If the guest returns later, a cart GET can establish a fresh session. The
   signed receipt GET itself never starts payment.
3. If the response includes `checkout_url`, navigate to it with a GET. A repeated POST
   resumes the open checkout. Pending, authorized or uncertain attempts must be resolved
   before another can start. After a definitive failure, cancellation or expiry of the
   attempt, POST again within the order window. The optional `gateway` field can select
   another eligible provider on the same site. Every new attempt checks availability
   for the frozen order amount and currency.
4. On the site's return page, read the status using the original signed link. Keep it out
   of the return path, webhook URL and server logs. The path defaults to `/` within the
   configured site. The shopper may return while the order still awaits confirmation.

The configured site origin must be publicly reachable by Mollie. Route its form POSTs to
`/commerce/payments/mollie/webhook/{attempt}` without a login or browser challenge. Commerce
provides this URL to Mollie and fetches the actual payment from the authenticated API.
The payment id, attempt, mode, currency and gross amount must agree. A browser redirect,
a staff request or an authorization cannot confirm payment.

The deadline applies to starting attempts. After it passes, an unpaid order with no live
attempt expires. An in-flight payment can still settle it. Staff cancellation of an order
with a cancellable payment waits for a definitive provider result. While that is pending,
the cart stays locked. An extra receipt or a payment on a closed order goes to the worklist.
The staff audit entry uses `commerce.order_cancellation` and records `details.outcome` as
`pending` or `cancelled`. A separate `commerce.order_cancelled` entry confirms completion
of a pending request. Include both codes when filtering for cancellations.

### Payment operations

Use the CLI or MCP with the order permissions on the original site. Reads require
`commerce.orders.view`. Management operations, including refunds, require
`commerce.orders.manage`. An accepted request is processed asynchronously. Inspect the
result before acting again.

- `commerce_payment_list` filters by `order`, `site` and `attention`. Use
  `{"attention":true}` for the worklist. `commerce_payment_get` takes the local `payment` id
  and returns the financial state, amounts and refund history, including dashboard refunds.
  Both reads expose `payment_reference` for display. Keep using the local id for actions.
- `commerce_payment_start` takes `order` and an optional `gateway`. A manager can retrieve
  the hosted link from the payment detail while the checkout is open.
- `commerce_payment_review` records who reviewed a chargeback, late receipt or duplicate
  payment and when. Read the open `attention_reasons`. Pass `payment`, `base_version` and
  the `reason` to review (`chargeback`, `late_payment` or `duplicate_payment`). You can omit
  `reason` when only one manual issue is open. Reviewing never moves money or clears a
  separate issue. The payment shows the most recent review and the audit retains each one.
- `commerce_payment_refund` takes `payment`, a unique UUID `request_id` and an optional
  positive `amount` in the original currency's minor units. Omit `amount` to refund the
  remaining balance. Use the same UUID and terms for a retry of the same request.

For example, refunding 495 of a 2490 EUR payment returns €4.95 and leaves €19.95. Pending
and uncertain refunds reserve their amount. Only `refunded` counts as money returned.
If a request times out, check the recorded history and the provider dashboard before
considering another request. A refund or bank chargeback changes the financial record
independently of fulfillment, inventory and the original order total.

## Customer emails and private order status

When upgrading from alpha.5, let running mail jobs finish before replacing workers.
Starting with alpha.6, Commerce waits for a payment result on orders with an amount due.

Run `migrate` to create the delivery history. Configure the site's Laravel mailer and sender,
run its queue worker and run the scheduler once a minute. Both messages are enabled by
default. Commerce queues only the delivery id. It loads the original recipient and renders
the message after commit. Keep private customer data out of any shared queue context that
your site sets.
Commerce leaves the choice of transport to Laravel. It suppresses tracing only during
the send to prevent raw delivery errors from disclosing customer details. The delivery
history, audit and other job steps remain available.

| Event | Automatic message |
|---|---|
| An order is placed with an amount due | Wait for a definitive result. There is no reminder timer for abandoned checkouts. |
| Payment settles before the overview goes out | One full overview marked paid, with a private status link. |
| A payment attempt fails, is cancelled or expires while the order can still be paid | One overview with the option to retry payment on the same order. Further unsuccessful attempts do not repeat it. |
| Payment settles after the overview went out | A short receipt with the number, amount paid and private status link. |
| Nothing is due | A single overview saying that no payment is required. |

The overview includes the original product titles, SKUs, quantities, delivery, included
VAT and total. Direct payments use the overview template. If the overview is disabled,
only an enabled receipt is sent. Disabling the receipt still allows a paid overview.
Dutch orders use Dutch. Other locales use English.

Open, pending, authorized and uncertain payments wait for a definitive outcome.
A provider result awaiting a webhook or stock correction still needs local settlement.
Keep the signed order link returned at placement available to the guest so they can
resume checkout even if they leave before starting payment.
Workers check for newer attempts before delivery. Cancelled and expired orders receive
no automatic payment invitation. Repeated notifications and refunds cannot trigger a
second automatic confirmation.

### The private page

An email links to `/commerce/{site}/order-status` on the configured order site. The
private link grants access for 30 days from placement, including when a message is resent.
Anyone with the link can see the items, quantities, status and amounts. Treat it as a
credential. Exclude its query string from access logs, analytics and link tracking. The
separate JSON receipt continues to return status and amounts only.

The page shows a payment action only while the order can accept payment. It establishes
the shop's CSRF session and posts to the signed payment URL. The browser sends the token
header when there is a cookie. Laravel also supports checking the request origin alone.
If the site leaves its market, the cart may return 404 during session setup. The signed
payment endpoint still decides whether the original order can be paid on that site.
Opening or refreshing the page cannot start a charge. If the selected method becomes
unavailable, the page explains the problem and offers the remaining choices. When a
payment is in progress the guest can refresh its status. The payment deadline and the
30-day page deadline are independent.

### Site-specific presentation

Use `oxleaf_commerce::order_mail::{MailKind, MailData, MailContent, StatusPage}` in
your site. The following calls belong in the commerce provider's configuration.

```rust
c.order_mail_enabled("demo-en", MailKind::Paid, false)
    .order_mail_view("demo-nl", MailKind::Placed, my_order_email)
    .order_status_view("demo-nl", my_status_page);
```

A mail callback `fn(&MailData) -> MailContent` returns the subject, HTML and plain text.
It receives the order summary, message kind, current payment action and optional private
link. Only include the link when present. A page callback `fn(&StatusPage) -> String`
returns a full HTML document. It receives the summary, payment state, available choices
and the URLs for payment and session setup. Use its per-response `nonce` for local style
and script tags. Escape dynamic content, use the protected POST and leave customer details
and external assets off the page. A callback cannot change the recipient or renew access.

### Delivery and resends

- `commerce_order_mail_list` takes `order` and optional `page` and `per_page`.
  It shows delivery metadata to staff with `commerce.orders.view` on that site.
- `commerce_order_mail_resend` requires `commerce.orders.manage` there and sends only to
  the original buyer. Supply `order`, `kind` (`placed` or `paid`) and a unique UUID
  `request_id`. Reuse the same id and terms when retrying the same request. The audit
  identifies the initiating person and agent token.
- A manual overview is also available for closed orders. It reflects current status,
  omits obsolete payment invitations and omits the link after 30 days. A paid email
  requires a settled positive payment. An explicitly disabled message remains disabled.

The scheduler runs `commerce:order-mails-send` to recover due or interrupted jobs.
In the history, a pending overview with reason `awaiting_payment` waits for a definitive
result. A receipt can wait for an outstanding overview (`awaiting_overview`). A skipped
receipt with reason `combined` means the paid overview already confirmed payment.
A hand-off can be attempted up to three times. If a mail service accepts a message but
times out before confirming delivery, an automatic retry may deliver a duplicate. The
history distinguishes pending, sending, sent, skipped and failed messages. Sent means
the mailer accepted the message. An inbox delivery is outside the shop's control.

The default Laravel log mailer and any failover chain containing it are skipped with
reason `log_mailer`. Once a delivery transport is configured, a manager may request
another delivery. Old skipped requests are never silently sent.

### Local preview with Mailpit

For a local test shop only, the host application can use
[Mailpit's HTTP API](https://mailpit.axllent.org/docs/usage/sending-messages/).
This example handles the recipient and both body formats used for order messages.
Keep the inbox private, use fictitious recipients and leave forwarding off.

```rust
use laravel::config::mail::MailerConfig;
use laravel::http::client;
use laravel::mail::{Email, SentMessage, Transport};
use serde_json::json;

struct LocalMailpit;

impl Transport for LocalMailpit {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        let to: Vec<_> = email.to().iter()
            .map(|recipient| json!({"Email":recipient.email()}))
            .collect();
        client::post("http://127.0.0.1:8025/api/v1/send")
            .json(json!({
                "From":{"Email":email.from().email()},
                "To":to,
                "Subject":email.subject(),
                "HTML":email.html().unwrap_or_default(),
                "Text":email.text().unwrap_or_default()
            }))
            .ensure_successful()
            .await
            .map_err(|_| laravel::Error::msg("Local mail preview failed."))?;
        Ok(SentMessage::default())
    }
}
```

Add the two methods below to the site's existing application builder in `src/app.rs`.

```rust
laravel::Application::configure()
    .with_config(|config, env| {
        if env.get::<String>("APP_ENV").as_deref() == Some("local") {
            config.mail.add_mailer("mailpit", MailerConfig::custom("mailpit"));
        }
    })
    .with_services(|app| {
        app.mail().extend("mailpit", async |_, _| Ok(LocalMailpit));
    })
```

Set `APP_ENV=local`, `MAIL_MAILER=mailpit` and a test sender such as
`MAIL_FROM_ADDRESS=shop@example.test` in the local application. Run Mailpit on the
same machine and inspect the local inbox at `http://127.0.0.1:8025`. The mailer belongs
to the site. Commerce installs no Mailpit service or dependency.

## Configuration

What shapes the shop is configured in code, in the closure of `CommerceServiceProvider::new`:

- `purchasable::<T>()` marks a content type of the site as purchasable; Oxleaf must register it.
- `market(..)` adds a market: a handle (`^[a-z][a-z0-9-]{0,31}$`), a label, its sites (a site is
  in at most one market), its ISO 4217 currencies and a default currency among them (without one,
  the first), optionally its `tax_origin`, an assigned ISO 3166-1 alpha-2 country code, and
  optionally the `countries` it delivers to, each an assigned country code listed once.
- `tax_category(handle, label)` adds a tax category next to `standard`, which always exists.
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

### Environment settings

Commerce reads `COMMERCE_MOLLIE_KEY` for [hosted payments](#hosted-payments-and-refunds).
[Order emails](#customer-emails-and-private-order-status) use Laravel's mail and queue
settings. Choose the transport in the application and configure message preferences
per site in `CommerceServiceProvider::new`.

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
