# oxleaf-money

Exact money for Rust: ISO 4217 currencies, `i64` minor units, decimal rates and explicit
rounding. No IO, no framework.

```rust
use std::str::FromStr;
use oxleaf_money::{Currency, Money, Rate, RoundingRule};

let eur = Currency::from_code("EUR")?;
let usd = Currency::from_code("USD")?;

let price = Money::new(1995, eur); // €19.95
let exact = price.convert(Rate::from_str("1.0832")?, usd)?; // 2160.984 cents, unrounded
let shown = exact.round(RoundingRule::Ending { modulus: 100, remainder: 99 })?;

assert_eq!(shown, Money::new(2199, usd)); // $21.99
Ok::<(), Box<dyn std::error::Error>>(())
```

The example is compiled and run as a doc test (`cargo test --doc`), so it cannot go stale.

- **Money** is a whole number of minor units of one currency. Adding two currencies or
  overflowing an `i64` is an error, never a wrap.
- **Exact** is an unrounded amount. Converting and scaling work on it; rounding happens
  once, at the edge.
- **Rounding rules:** `Minor` (half away from zero), `Increment { step }` (cash rounding,
  such as CHF 5 cents), `Ending { modulus, remainder }` (up to a price ending such as .99).
- **Rates** are exact decimals with a string wire form (`"1.0832"`); no float touches them.
- **Wire form:** `{ "amount": 1995, "currency": "EUR" }`.

Where a rate comes from (a provider, a manual override) is the application's data, not
this crate's.

## Currencies

`src/currency_table.rs` is generated from the ISO 4217 list one of the maintenance agency
(SIX Group). To regenerate it, download `list-one.xml` and run:

```sh
python3 -I scripts/iso4217.py list-one.xml > src/currency_table.rs
```

## Status

Built inside `oxleaf/commerce` and kept free of its dependencies, so it can move to its
own repository (`oxleaf/money`) as it is. Its specification is section 3 of the commerce
catalogue spec in the Oxleaf workbench.
