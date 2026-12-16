# Changelog

## Unreleased

- Prices on a site's pages: `storefront::ProductData`, a props extension a site registers on a
  purchasable page type, adds `data.commerce` with the market's currencies, the leaf's options and
  its active variants, each with whether it is sellable on the site and its price of one unit in
  every currency; `storefront::offers` gives an overview of some leaves. Prices are those of a
  visitor who is not signed in, from the `default` lists, `null` where there is none, and the
  same for every visitor. A site with its own shared cache in front of these pages purges it
  after a price, variant, option, list or rate change, and when a list starts or ends.
- `oxleaf_commerce_pricing::needs_rates` says whether resolving a price may need an exchange rate,
  so a caller reads the rates only then.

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
