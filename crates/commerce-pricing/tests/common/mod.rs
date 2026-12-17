//! The `catalog` fixture as in-memory snapshots and rates, and the tax fixture's zones.

// Each test file compiles this module on its own and uses only part of it, so the helpers a
// file does not use are dead code there. `#[expect]` would fail in the files that use them all
// (rust-best-practices 2.4), so this stays an `allow`.
#![allow(dead_code)]

use oxleaf_commerce_pricing::{
    Buyer, CompanyId, Country, CurrencyMode, CurrencyOffer, CustomerContext, CustomerGroupId,
    Destination, ExchangeRate, MarketHandle, PriceListAudience, PriceListId, PriceListKind,
    PriceListSnapshot, PriceListStatus, PriceQuery, PriceRow, Quantity, RatePeriod, RateSet,
    RateSource, Region, SkipReason, SkippedList, TaxInput, TaxLineInput, TaxPercent, TaxTable,
    TaxZone, Timestamp, VariantId, ZoneRate,
};
use oxleaf_money::{Currency, Decimal, Money, Rate, RoundingRule};
use uuid::Uuid;

pub const HO_RED: VariantId = VariantId(Uuid::from_u128(0x01));
pub const HO_BLUE: VariantId = VariantId(Uuid::from_u128(0x02));
pub const DEALERS: CustomerGroupId = CustomerGroupId(Uuid::from_u128(0x10));
pub const ACME: CompanyId = CompanyId(Uuid::from_u128(0x20));
pub const RETAIL_ID: PriceListId = PriceListId(Uuid::from_u128(0x30));
pub const DEALERS_ID: PriceListId = PriceListId(Uuid::from_u128(0x31));
pub const ACME_ID: PriceListId = PriceListId(Uuid::from_u128(0x32));

pub const ANONYMOUS: CustomerContext = CustomerContext::Anonymous;
pub const DEALER: CustomerContext = CustomerContext::Group(DEALERS);
pub const ACME_CUSTOMER: CustomerContext = CustomerContext::Company {
    id: ACME,
    group: Some(DEALERS),
};

/// The `at` of the price ACs unless an AC states another.
pub const AT: &str = "2026-12-15T12:00:00Z";

pub fn at(text: &str) -> Timestamp {
    text.parse().expect("a valid timestamp")
}

pub fn currency(code: &str) -> Currency {
    Currency::from_code(code).expect("a known currency")
}

pub fn rate(text: &str) -> Rate {
    text.parse().expect("a valid rate")
}

pub fn quantity(units: i64) -> Quantity {
    Quantity::new(units).expect("a quantity of at least 1")
}

pub fn money(minor: i64, code: &str) -> Money {
    Money::new(minor, currency(code))
}

pub fn row(variant: VariantId, min_quantity: i64, minor: i64, code: &str) -> PriceRow {
    PriceRow {
        variant,
        min_quantity: quantity(min_quantity),
        amount: money(minor, code),
    }
}

/// A list in `eu` with base EUR, active without dates, without prices.
pub fn list(id: PriceListId, handle: &str, audience: PriceListAudience) -> PriceListSnapshot {
    PriceListSnapshot {
        id,
        handle: handle.to_string(),
        audience,
        base_currency: currency("EUR"),
        prices_include_tax: false,
        priority: 0,
        status: PriceListStatus::Active,
        starts_at: None,
        ends_at: None,
        markets: vec![MarketHandle::new("eu")],
        currencies: vec![],
        prices: vec![],
    }
}

/// `retail`: default, base EUR, incl. tax, EUR tiers 1 → 1995 and 10 → 1750, USD
/// `derived` with `Ending { 100, 99 }`, GBP `derived_margin` 0.05 with `Minor`.
pub fn retail() -> PriceListSnapshot {
    PriceListSnapshot {
        prices_include_tax: true,
        currencies: vec![
            CurrencyOffer {
                currency: currency("USD"),
                mode: CurrencyMode::Derived {
                    rounding: RoundingRule::Ending {
                        modulus: 100,
                        remainder: 99,
                    },
                },
            },
            CurrencyOffer {
                currency: currency("GBP"),
                mode: CurrencyMode::DerivedMargin {
                    margin: rate("0.05"),
                    rounding: RoundingRule::Minor,
                },
            },
        ],
        prices: vec![row(HO_RED, 1, 1995, "EUR"), row(HO_RED, 10, 1750, "EUR")],
        ..list(RETAIL_ID, "retail", PriceListAudience::Default)
    }
}

/// `dealers`: group `dealers`, EUR, excl. tax, 1 → 1200.
pub fn dealers() -> PriceListSnapshot {
    PriceListSnapshot {
        prices: vec![row(HO_RED, 1, 1200, "EUR")],
        ..list(DEALERS_ID, "dealers", PriceListAudience::Group(DEALERS))
    }
}

/// `acme`: company Acme, EUR, 1 → 1100, from 2026-12-01 to 2027-01-01.
pub fn acme() -> PriceListSnapshot {
    PriceListSnapshot {
        starts_at: Some(at("2026-12-01T00:00:00Z")),
        ends_at: Some(at("2027-01-01T00:00:00Z")),
        prices: vec![row(HO_RED, 1, 1100, "EUR")],
        ..list(ACME_ID, "acme", PriceListAudience::Company(ACME))
    }
}

pub fn catalog() -> Vec<PriceListSnapshot> {
    vec![retail(), dealers(), acme()]
}

pub fn provider_rate(base: &str, quote: &str, value: &str, observed_at: &str) -> ExchangeRate {
    ExchangeRate {
        base: currency(base),
        quote: currency(quote),
        rate: rate(value),
        source: RateSource::Provider("ecb".to_string()),
        pinned: false,
        observed_at: at(observed_at),
    }
}

pub fn manual_rate(
    base: &str,
    quote: &str,
    value: &str,
    pinned: bool,
    observed_at: &str,
) -> ExchangeRate {
    ExchangeRate {
        source: RateSource::Manual,
        pinned,
        ..provider_rate(base, quote, value, observed_at)
    }
}

/// ECB rates EUR→USD 1.0832 and EUR→GBP 0.8412 observed 2026-12-08.
pub fn ecb_rates() -> Vec<ExchangeRate> {
    vec![
        provider_rate("EUR", "USD", "1.0832", "2026-12-08T00:00:00Z"),
        provider_rate("EUR", "GBP", "0.8412", "2026-12-08T00:00:00Z"),
    ]
}

/// The rates of the configured provider `ecb` (base EUR).
pub fn rate_set(rates: Vec<ExchangeRate>) -> RateSet {
    RateSet::new("ecb", currency("EUR"), rates)
}

/// The catalogue's rates.
pub fn catalog_rates() -> RateSet {
    rate_set(ecb_rates())
}

/// A query in `eu` at [`AT`] for a variant that is sellable there.
pub fn query(variant: VariantId, units: i64, code: &str, customer: CustomerContext) -> PriceQuery {
    PriceQuery {
        variant,
        quantity: quantity(units),
        currency: currency(code),
        market: MarketHandle::new("eu"),
        customer,
        at: at(AT),
        sellable: true,
    }
}

pub fn skipped(handle: &str, kind: PriceListKind, reason: SkipReason) -> SkippedList {
    SkippedList {
        handle: handle.to_string(),
        kind,
        reason,
    }
}

pub fn decimal(text: &str) -> Decimal {
    Decimal::from_str_exact(text).expect("an exact decimal")
}

/// A default list with one EUR price for [`HO_RED`] from quantity 1.
pub fn default_list(n: u128, handle: &str, priority: i32, minor: i64) -> PriceListSnapshot {
    PriceListSnapshot {
        priority,
        prices: vec![row(HO_RED, 1, minor, "EUR")],
        ..list(
            PriceListId(Uuid::from_u128(n)),
            handle,
            PriceListAudience::Default,
        )
    }
}

/// The tax fixture's zones: NL standard 21 / reduced 9, DE 19 / 7, BE 21 / 6, US 0 / 0,
/// ES 21 / 10 and the Canary Islands (ES-CN) 0 / 0, every rate open-ended.
pub fn tax_table() -> TaxTable {
    let zone =
        |handle: &str, country: &str, region: Option<&str>, standard: &str, reduced: &str| {
            let country: Country = country.parse().expect("an assigned country");
            let region = region.map(|code| code.parse::<Region>().expect("a valid region"));
            let rate = |category: &str, value: &str| ZoneRate {
                category: category.to_string(),
                rate: value.parse::<TaxPercent>().expect("a valid tax rate"),
                period: RatePeriod::OPEN,
            };
            TaxZone {
                handle: handle.to_string(),
                members: vec![Destination::new(country, region).expect("a region of the country")],
                rates: vec![rate("standard", standard), rate("reduced", reduced)],
            }
        };
    TaxTable::new([
        zone("nl", "NL", None, "21", "9"),
        zone("de", "DE", None, "19", "7"),
        zone("be", "BE", None, "21", "6"),
        zone("export", "US", None, "0", "0"),
        zone("es", "ES", None, "21", "10"),
        zone("es-canarias", "ES", Some("ES-CN"), "0", "0"),
    ])
}

/// A destination in `country`, without a region.
pub fn to(country: &str) -> Destination {
    Destination::in_country(country.parse().expect("an assigned country"))
}

/// A line of `amount` minor units in `category`, keyed by the category.
pub fn tax_line(category: &str, amount: i64, includes_tax: bool) -> TaxLineInput {
    TaxLineInput {
        key: category.to_string(),
        category: category.to_string(),
        amount,
        includes_tax,
    }
}

/// The input of the tax ACs unless an AC states otherwise: EUR, origin NL, a consumer, the
/// categories `standard`, `reduced` and `zero`, no shipping, at [`AT`].
pub fn tax_input(destination: Destination, lines: Vec<TaxLineInput>) -> TaxInput {
    TaxInput {
        currency: currency("EUR"),
        origin: Some("NL".parse().expect("an assigned country")),
        destination,
        buyer: Buyer::Consumer,
        categories: vec!["standard".into(), "reduced".into(), "zero".into()],
        lines,
        shipping: None,
        at: at(AT),
    }
}
