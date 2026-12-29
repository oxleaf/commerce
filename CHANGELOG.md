# Changelog

## 0.1.0-alpha.9

Requires [Oxleaf CMS `0.1.0-beta.4`](https://github.com/oxleaf/cms/releases/tag/v0.1.0-beta.4)
and Laravel Rust `0.7.0`. Upgrade both crates together, and update the site's Oxleaf frontend
packages to match the CMS. This release has database migrations. Before you run `migrate`, read
[Upgrading an existing shop](crates/commerce/README.md#upgrading-an-existing-shop): stop the old
version and its workers first, and keep the original application keys.

- [Refunds and financial reviews](crates/commerce/README.md#refunds-and-financial-reviews)
  are available on the Payments tab of an order. Run `migrate` to give each payment
  attempt a permanent reference shared by the admin, CLI and MCP.
- [Orders in the admin](crates/commerce/README.md#order-administration) lets
  operators find orders by market, check payments and emails, cancel or fulfill
  an order, record a VAT decision and resend customer emails. Run `migrate`
  with the application keys for existing orders before accepting new orders.

## 0.1.0-alpha.8

Requires [Oxleaf CMS `0.1.0-beta.3`](https://github.com/oxleaf/cms/releases/tag/v0.1.0-beta.3)
and Laravel Rust `0.7.0`. Upgrade both together with commerce, and update the site's Oxleaf
frontend packages to match the CMS. Follow the
[Laravel Rust upgrade guide](https://github.com/laravel/rust-framework/blob/v0.7.0/docs/upgrade.md)
for `0.6.0` and `0.7.0` in the site's own code. No database migration is needed for this release.

- [Product administration](crates/commerce/README.md#product-administration) adds
  optional Variants, Options and Prices tabs to the Oxleaf editor. Manage stock
  and fixed prices, including quantity tiers, independently of the product draft. The tabs
  are opt-in: a site that keeps its current registration works as before.

## 0.1.0-alpha.7

Requires [Oxleaf CMS `0.1.0-beta.1`](https://github.com/oxleaf/cms/releases/tag/v0.1.0-beta.1)
and Laravel Rust `0.5.0`. Upgrade both together with commerce, and update the site's Oxleaf
frontend packages to match the CMS. No database migration is needed for this release.

- Laravel Rust `0.5.0` retries a query once after a lost database connection, but never inside
  a transaction. Commerce writes orders, payments, refunds and emails inside one, so a retry
  cannot repeat them.

## 0.1.0-alpha.6

Requires [Oxleaf CMS `0.1.0-alpha.7`](https://github.com/oxleaf/cms/releases/tag/v0.1.0-alpha.7)
and Laravel Rust `0.4.0`. Update the site's Oxleaf frontend packages to match the CMS.
When upgrading from alpha.5, let running mail jobs finish before replacing workers.
No database migration is needed for this release.

- [Order emails](crates/commerce/README.md#customer-emails-and-private-order-status)
  wait for a definitive payment result. Buyers who pay immediately receive one complete
  paid overview. An unsuccessful attempt on a payable order sends an overview with a
  retry link. A later successful payment then gets a short receipt. Abandoned checkouts
  stay silent. Free orders and manual resends keep their existing behavior.

## 0.1.0-alpha.5

Requires Oxleaf CMS `0.1.0-alpha.6` and Laravel Rust `0.4.0`. Run `migrate` before
serving requests. Review the new role permissions, especially roles that grant
`capabilities::ALL`. The site supplies its storefront and checkout. Shop management
is available through the CLI and MCP. Admin screens are still to come.

- [Order emails and private status](crates/commerce/README.md#customer-emails-and-private-order-status)
  include the original product titles, order totals and a way to resume payment. The
  Dutch and English emails are on by default and can be replaced or disabled per site.
  Run `migrate`, configure a delivery mailer and run Laravel's queue worker and scheduler.
  Staff can inspect history and resend to the original recipient.

- [Hosted payments and refunds](crates/commerce/README.md#hosted-payments-and-refunds)
  through Mollie, with per-site gateway selection, verified notifications, retries and a
  worklist for financial exceptions. Orders with nothing due complete without a gateway.
  Run `migrate`, enable gateways on each selling site and run the Laravel scheduler.
  A positive checkout total now requires an available gateway. Order managers can issue
  full and partial refunds.

- [Guest checkout and orders](crates/commerce/README.md#guest-checkout-and-orders) with
  confirmed totals, monthly order numbers, private status links and a manual VAT worklist.
  The cart stays locked until payment, cancellation or expiry. Only confirmed payment takes
  stock.
- Run `migrate` to add orders, order lines and the monthly sequence and to widen existing stock
  counts on PostgreSQL. `capabilities::ALL` includes the new site permissions
  `commerce.orders.view` and `commerce.orders.manage`.

- Guest carts share live prices, tax and shipping estimates across sites of a market where
  cookies can be shared. The [cart routes](crates/commerce/README.md#guest-carts) report stock
  and availability corrections. Product pages now show `in_stock`.
- Run `migrate` to add carts, cart lines and optional stock on variants. The scheduler removes
  expired carts daily. `capabilities::ALL` now includes `commerce.carts.view` and
  `commerce.carts.manage`, each checked on every site for active cart management.

- [Shipping methods](crates/commerce/README.md#shipping) support market destinations,
  localized names and prices per currency. `commerce_shipping_quote` explains each
  method's price or why it is unavailable. The migration adds the shipping tables.
  Review the installation-wide `commerce.shipping.view` and `commerce.shipping.manage`
  permissions. The pricing crate exposes `quote_shipping`.
- Prices on a site's pages: `storefront::ProductData` puts a product's options, variants and
  their prices in every currency of the market on its page, and `storefront::offers` gives the
  lowest prices for an overview of products. The README shows the data and how to cache these
  pages.
- Tax: tax categories and a market's `tax_origin` in code, a `tax_category` on every variant
  (`standard` by default), tax zones of countries and regions with their rates in time, and
  `commerce_tax_calculate`, which taxes a set of lines and their shipping for a destination,
  with reverse charge between EU member states. New capabilities `commerce.tax.view` and
  `commerce.tax.manage`; `capabilities::ALL` includes them. The README explains the rules.
- `oxleaf_commerce_pricing::calculate_tax` and its tax model: countries, regions, rates and an
  in-memory rate table, without IO.
- Run `migrate`: it adds three `commerce_tax_` tables and `commerce_variants.tax_category`.
- `oxleaf_commerce_pricing::needs_rates` says whether resolving a price may need an exchange rate,
  so a caller reads the rates only then.

## 0.1.0-alpha.4

- Requires Oxleaf CMS `0.1.0-alpha.5` and Laravel Rust `0.4.0`.

## 0.1.0-alpha.3

- Variants are sellable per site: only where their leaf is live, enabled with every ancestor and
  published. A site in no market sells nothing. Commerce follows core's publish, unpublish, enable,
  disable, restore and move of a leaf, scheduled or by hand, in a new `commerce_leaf_sites` table.
- `commerce_variant_list` and `commerce_variant_get` take an optional `site` for `sellable`;
  `commerce_price_resolve` returns `sellable` for the site or market asked for and still prices an
  unsellable variant.
- `commerce:variants-sync` brings every variant in step after a missed sync. Run it after the
  first `migrate` and after upgrading from `0.1.0-alpha.2`: until then every existing variant is
  unsellable.
- `oxleaf-commerce-pricing`: `PriceQuery` takes a required `sellable` and `ResolvedPrice` carries
  it, so a struct literal or pattern of either needs the new field.
- A price row without `min_quantity` is the tier from 1.
- Builds on `oxleaf` `0.1.0-alpha.4`.

## 0.1.0-alpha.2

- On crates.io: `oxleaf-commerce = "0.1.0-alpha.2"`, with `oxleaf-commerce-pricing` and `oxleaf-money`
  from crates.io too, so a site that checks its sources with `cargo deny` needs no git exception.
  The code is that of `0.1.0-alpha.1`.
- `serde_json` 1.0.157, past its advisories.

## 0.1.0-alpha.1

The first alpha: block 1, the catalogue and its prices, headless, through Oxleaf's CLI and MCP.

- Options and variants on purchasable leaves, with SKUs, statuses and an order; variants follow
  their leaf through the trash and its purge.
- Markets in code, customer groups and companies, price lists by market, audience and currency,
  and price resolution with an explanation.
- Exchange rates: manual rates and pins, a daily import from the ECB or a site's own provider,
  and cross rates through the provider's base.
- Registered with Oxleaf: actions, reads, capabilities, audit codes and events; agents may write.
- Removed markets are cleaned up with `commerce:markets-prune`.
- `oxleaf-money` moved to its own repository, `oxleaf/money`.

Known limits: no admin screens yet, no stock, tax, carts or orders. Concurrent writes on one leaf
are not serialized until core offers a leaf lock, and the variants of a purged leaf's descendants
stay trashed instead of archived until core names them.
