# Changelog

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
