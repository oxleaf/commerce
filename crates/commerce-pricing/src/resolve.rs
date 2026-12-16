//! Price resolution: the first list that gives a price wins, and the result explains
//! itself.

use std::cmp::Reverse;

use jiff::Timestamp;
use oxleaf_money::{Currency, Decimal, Money, MoneyError, Rate, RoundingRule};

use crate::ids::{MarketHandle, PriceListId};
use crate::query::{CustomerContext, PriceQuery, Quantity};
use crate::rates::{RateLookup, RateSource};
use crate::snapshot::{
    CurrencyMode, PriceListAudience, PriceListKind, PriceListSnapshot, PriceListStatus, PriceRow,
};
use crate::wire::{WireDecimal, WireTime};

/// A resolved unit price and how it was found.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ResolvedPrice {
    /// The price of one unit.
    pub unit_price: Money,
    /// The winning list's flag: whether the amounts were entered including tax.
    pub prices_include_tax: bool,
    /// The winning list.
    pub price_list: PriceListRef,
    /// The quantity tier the price comes from.
    pub tier: Tier,
    /// Whether the price is stored or derived through an exchange rate.
    pub source: PriceSource,
    /// How a derived price was calculated; `None` for a stored one.
    pub derivation: Option<Derivation>,
    /// Whether the variant is sellable where the price is asked, as the query gives it. A price is
    /// resolved either way: the caller decides what an unsellable variant may do.
    pub sellable: bool,
    /// Every list for the customer that was passed over: the candidates walked before the winner, and the lists
    /// that were not candidates, in order of precedence.
    pub skipped: Vec<SkippedList>,
}

/// A price list as an explanation names it.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct PriceListRef {
    /// The list's id.
    pub id: PriceListId,
    /// The list's handle.
    pub handle: String,
    /// The list's kind.
    pub kind: PriceListKind,
}

/// A quantity tier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct Tier {
    /// The smallest quantity of the tier.
    pub min_quantity: Quantity,
}

/// Where a price comes from. Its wire form is `"stored"` or `"derived"`.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PriceSource {
    /// A stored price in the currency asked for.
    Stored,
    /// The base-currency price through an exchange rate.
    Derived,
}

/// How a derived price was calculated.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct Derivation {
    /// The stored price in the list's base currency.
    pub base_amount: Money,
    /// The effective rate from the base currency to the currency asked for.
    pub rate: Rate,
    /// Where the rate comes from.
    pub rate_source: RateSource,
    /// The rate's own date or time.
    #[serde(serialize_with = "crate::wire::serialize_time")]
    #[schemars(with = "WireTime")]
    pub rate_observed_at: Timestamp,
    /// Whether the rate was more than 96 hours old.
    pub stale: bool,
    /// The margin of a `derived_margin` currency; `None` for `derived`.
    pub margin: Option<Rate>,
    /// The unrounded amount in minor units of the unit price's currency, such as
    /// 2160.984, without trailing zeros.
    #[serde(with = "rust_decimal::serde::str")]
    #[schemars(with = "WireDecimal")]
    pub exact: Decimal,
    /// The rule that rounded `exact` to the unit price.
    pub rounding: RoundingRule,
}

/// A list that did not give the price, and why.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct SkippedList {
    /// The list's handle.
    pub handle: String,
    /// The list's kind.
    pub kind: PriceListKind,
    /// Why it was passed over.
    pub reason: SkipReason,
}

/// Why a list did not give the price. Its wire form is the snake-case name.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The list is inactive, or `at` lies outside its dates.
    NotInEffect,
    /// The list does not price for the market asked for.
    NotInMarket,
    /// The list does not offer the currency asked for.
    CurrencyNotOffered,
    /// The list has no tier for the variant and quantity.
    NoPrice,
    /// The currency is derived and the pair has no effective rate.
    NoRate,
}

/// No list gives a price. Carries every list passed over, in order of precedence.
#[derive(
    Clone,
    Debug,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
    thiserror::Error,
)]
#[error("no price list gives a price")]
pub struct NoPrice {
    /// Every list and why it did not give the price.
    pub skipped: Vec<SkippedList>,
}

/// Why [`resolve_price`] gives no price.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PriceError {
    /// No list gives a price.
    #[error(transparent)]
    NoPrice(#[from] NoPrice),
    /// A derived price could not be calculated from a list's stored data. Resolution
    /// stops here instead of falling through to a list of lower precedence, which could
    /// silently charge another price.
    #[error("the price of list {handle} cannot be calculated: {cause}")]
    CalculationFailed {
        /// The list whose derivation failed.
        handle: String,
        /// Its kind.
        kind: PriceListKind,
        /// What failed: an invalid stored rate or rounding rule, or an overflow.
        cause: MoneyError,
    },
}

/// Resolves the unit price of `query` from `lists`, converting through `rates` for a
/// derived currency.
///
/// Only the lists for `query.customer` take part: a list for another customer group or
/// company is left out entirely, so neither the result nor [`NoPrice`] names it. The
/// candidates are the lists in effect at `query.at` that price for its market and offer
/// its currency. They are walked company before group
/// before default, higher `priority` first, then by `handle` in byte order; the first
/// that has a tier for the variant (the row with the greatest `min_quantity` at or
/// below the quantity) and, for a derived currency, an effective rate, gives the price.
/// A derived price is `base × rate × (1 + margin)`, rounded once with the currency's
/// rule.
///
/// `query.sellable` is copied into the result: a variant that is not sellable is priced all the
/// same.
///
/// Every list for the customer that is passed over is in the result's `skipped`, or in
/// [`NoPrice`] when no list gives a price.
///
/// # Errors
///
/// - [`PriceError::NoPrice`] when no candidate list gives a price; it carries every list
///   passed over with its reason.
/// - [`PriceError::CalculationFailed`] when a derived price cannot be calculated from a
///   list's stored data (an invalid rounding rule, a rate of zero or below, an overflow).
///   Resolution stops there instead of falling through to a list of lower precedence.
pub fn resolve_price(
    query: &PriceQuery,
    lists: &[PriceListSnapshot],
    rates: &dyn RateLookup,
) -> Result<ResolvedPrice, PriceError> {
    let mut ordered: Vec<&PriceListSnapshot> = lists
        .iter()
        .filter(|list| is_for(list.audience, query.customer))
        .collect();
    ordered.sort_by(|a, b| precedence(a).cmp(&precedence(b)));

    let mut winner = None;
    let mut skipped = Vec::new();
    for list in ordered {
        let outcome = match exclusion(list, query) {
            Err(reason) => Err(Failure::Skip(reason)),
            Ok(_) if winner.is_some() => continue,
            Ok(offer) => price_from(list, offer, query, rates),
        };
        match outcome {
            Ok(price) => winner = Some(price),
            Err(Failure::Skip(reason)) => skipped.push(SkippedList {
                handle: list.handle.clone(),
                kind: list.audience.kind(),
                reason,
            }),
            Err(Failure::Calculation(cause)) => {
                return Err(PriceError::CalculationFailed {
                    handle: list.handle.clone(),
                    kind: list.audience.kind(),
                    cause,
                });
            }
        }
    }

    match winner {
        Some(price) => Ok(ResolvedPrice { skipped, ..price }),
        None => Err(NoPrice { skipped }.into()),
    }
}

/// Whether [`resolve_price`] may need an exchange rate to price for `customer` in `market` at `at`
/// in one of `currencies`: whether a list for the customer that is in effect at `at` and prices
/// for the market derives one of them from its base currency. When it does not, every price comes
/// from stored amounts and the rates need not be read.
#[must_use]
pub fn needs_rates(
    lists: &[PriceListSnapshot],
    customer: CustomerContext,
    market: &MarketHandle,
    currencies: &[Currency],
    at: Timestamp,
) -> bool {
    lists
        .iter()
        .filter(|list| {
            is_for(list.audience, customer)
                && is_in_effect(list, at)
                && list.markets.contains(market)
        })
        .any(|list| {
            currencies
                .iter()
                .any(|&currency| matches!(offer(list, currency), Some(Offer::Derived { .. })))
        })
}

/// The order lists are walked in: company, group, default; then higher priority; then
/// handle in byte order.
fn precedence(list: &PriceListSnapshot) -> (u8, Reverse<i32>, &[u8]) {
    let kind = match list.audience.kind() {
        PriceListKind::Company => 0,
        PriceListKind::Group => 1,
        PriceListKind::Default => 2,
    };
    (kind, Reverse(list.priority), list.handle.as_bytes())
}

/// How a candidate `list` offers the query's currency, or why it is not a candidate.
fn exclusion(list: &PriceListSnapshot, query: &PriceQuery) -> Result<Offer, SkipReason> {
    if !is_in_effect(list, query.at) {
        return Err(SkipReason::NotInEffect);
    }
    if !list.markets.contains(&query.market) {
        return Err(SkipReason::NotInMarket);
    }
    offer(list, query.currency).ok_or(SkipReason::CurrencyNotOffered)
}

/// Whether `list` is active and `at` lies within its dates.
fn is_in_effect(list: &PriceListSnapshot, at: Timestamp) -> bool {
    list.status == PriceListStatus::Active
        && list.starts_at.is_none_or(|starts_at| starts_at <= at)
        && list.ends_at.is_none_or(|ends_at| at < ends_at)
}

/// Whether a list for `audience` prices for `customer`.
fn is_for(audience: PriceListAudience, customer: CustomerContext) -> bool {
    match (audience, customer) {
        (PriceListAudience::Default, _) => true,
        (PriceListAudience::Group(group), CustomerContext::Group(customer_group)) => {
            group == customer_group
        }
        (
            PriceListAudience::Group(group),
            CustomerContext::Company {
                group: company_group,
                ..
            },
        ) => company_group == Some(group),
        (PriceListAudience::Company(company), CustomerContext::Company { id, .. }) => company == id,
        _ => false,
    }
}

/// How `list` offers `currency`: stored prices, or derived from the base currency.
fn offer(list: &PriceListSnapshot, currency: Currency) -> Option<Offer> {
    if currency == list.base_currency {
        return Some(Offer::Stored);
    }
    let mode = list
        .currencies
        .iter()
        .find(|offer| offer.currency == currency)?
        .mode;
    Some(match mode {
        CurrencyMode::Fixed => Offer::Stored,
        CurrencyMode::Derived { rounding } => Offer::Derived {
            margin: None,
            rounding,
        },
        CurrencyMode::DerivedMargin { margin, rounding } => Offer::Derived {
            margin: Some(margin),
            rounding,
        },
    })
}

/// Why a candidate list gives no price: a reason to skip it, or a calculation that
/// failed on its stored data.
enum Failure {
    Skip(SkipReason),
    Calculation(MoneyError),
}

impl From<SkipReason> for Failure {
    fn from(reason: SkipReason) -> Failure {
        Failure::Skip(reason)
    }
}

impl From<MoneyError> for Failure {
    fn from(cause: MoneyError) -> Failure {
        Failure::Calculation(cause)
    }
}

#[derive(Clone, Copy)]
enum Offer {
    Stored,
    Derived {
        margin: Option<Rate>,
        rounding: RoundingRule,
    },
}

/// The price a candidate list gives through its `offer` of the query's currency, or why
/// it gives none.
fn price_from(
    list: &PriceListSnapshot,
    offer: Offer,
    query: &PriceQuery,
    rates: &dyn RateLookup,
) -> Result<ResolvedPrice, Failure> {
    let stored_in = match offer {
        Offer::Stored => query.currency,
        Offer::Derived { .. } => list.base_currency,
    };
    let row = tier(list, query, stored_in).ok_or(SkipReason::NoPrice)?;

    let (unit_price, source, derivation) = match offer {
        Offer::Stored => (row.amount, PriceSource::Stored, None),
        Offer::Derived { margin, rounding } => {
            let (unit_price, derivation) = derive(row.amount, query, margin, rounding, rates)?;
            (unit_price, PriceSource::Derived, Some(derivation))
        }
    };

    Ok(ResolvedPrice {
        unit_price,
        prices_include_tax: list.prices_include_tax,
        price_list: PriceListRef {
            id: list.id,
            handle: list.handle.clone(),
            kind: list.audience.kind(),
        },
        tier: Tier {
            min_quantity: row.min_quantity,
        },
        source,
        derivation,
        sellable: query.sellable,
        skipped: Vec::new(),
    })
}

/// The row of `list` in `currency` for the query's variant with the greatest
/// `min_quantity` at or below its quantity.
fn tier<'a>(
    list: &'a PriceListSnapshot,
    query: &PriceQuery,
    currency: Currency,
) -> Option<&'a PriceRow> {
    list.prices
        .iter()
        .filter(|row| {
            row.variant == query.variant
                && row.amount.currency == currency
                && row.min_quantity <= query.quantity
        })
        .max_by_key(|row| row.min_quantity)
}

/// Converts the base-currency `amount` to the query's currency at the effective rate,
/// applies the margin and rounds once.
fn derive(
    amount: Money,
    query: &PriceQuery,
    margin: Option<Rate>,
    rounding: RoundingRule,
    rates: &dyn RateLookup,
) -> Result<(Money, Derivation), Failure> {
    let effective = rates
        .effective_rate(amount.currency, query.currency, query.at)
        .ok_or(SkipReason::NoRate)?;
    let converted = amount.convert(effective.rate, query.currency)?;
    let exact = match margin {
        Some(margin) => {
            let factor = Decimal::ONE
                .checked_add(margin.value())
                .ok_or(MoneyError::Overflow)?;
            converted.scaled(Rate::new(factor))?
        }
        None => converted,
    };
    let unit_price = exact.round(rounding)?;

    let derivation = Derivation {
        base_amount: amount,
        rate: effective.rate,
        rate_source: effective.source,
        rate_observed_at: effective.observed_at,
        stale: effective.stale,
        margin,
        exact: exact.minor.normalize(),
        rounding,
    };
    Ok((unit_price, derivation))
}
