//! Line pricing: [`price_lines`] prices each line of an order-like input as
//! `commerce_price_resolve` prices it for an anonymous customer, and gives it the measures of its
//! variant. The cart, tax calculation and shipping quote share the same line prices.

use std::collections::HashMap;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::{
    CustomerContext, Derivation, MarketHandle, PriceError, PriceQuery, Quantity, RateSet,
    VariantId, resolve_price,
};
use oxleaf_money::Currency;
use serde::Deserialize;

use super::loader::{ListsByVariant, anonymous_rates, load_price_lists};
use super::resolve::no_price_found;
use crate::access::ListScope;
use crate::catalog::{Variants, db_failed};
use crate::markets::{CommerceSettings, ConfiguredMarket};
use crate::models::Variant;
use crate::ops::errors;

/// A line: `quantity` units of `variant`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct LineInput {
    pub(crate) variant: VariantId,
    /// Picks the quantity tier and multiplies the unit price; 1 when left out.
    #[serde(default = "one")]
    pub(crate) quantity: Quantity,
}

fn one() -> Quantity {
    Quantity::ONE
}

/// A priced line: its amount in minor units of the currency it was priced in, whether that amount
/// includes tax, and its variant's tax category and weight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PricedLine {
    pub(crate) variant: VariantId,
    pub(crate) quantity: Quantity,
    /// The unit price times the quantity.
    pub(crate) amount: i64,
    /// Whether the winning list's prices include tax.
    pub(crate) includes_tax: bool,
    /// The handle of the variant's tax category.
    pub(crate) tax_category: String,
    /// The variant's weight in grams; `None` when it is not set.
    pub(crate) weight_g: Option<i32>,
}

/// The anonymous prices of a set of variants in one market and currency.
pub(crate) struct LinePrices {
    market: MarketHandle,
    currency: Currency,
    at: Timestamp,
    lists: ListsByVariant,
    rates: RateSet,
}

/// Prices `lines`, in their order, on `market` in `currency` at `at`, for an anonymous customer,
/// from the price lists in `scope`: a list the caller may not view is never read, so no message
/// names it.
///
/// The variants are read in one query and the price lists and exchange rates are loaded once,
/// before any line is priced: a variant that does not exist fails the call even when an earlier
/// line has no price.
///
/// # Errors
///
/// - `NotFound` for the first line whose variant does not exist; `NotFound` with the resource
///   `price` for the first line no list gives a price.
/// - `InvalidInput` at `/lines/<index>/quantity` when a line's amount leaves the range of `i64`
///   minor units.
/// - `Internal` when a derived price cannot be calculated from a list's stored data, or the
///   database fails.
pub(crate) async fn price_lines(
    settings: &CommerceSettings,
    market: &ConfiguredMarket,
    currency: Currency,
    lines: &[LineInput],
    at: Timestamp,
    scope: &ListScope,
) -> Result<Vec<PricedLine>, Error> {
    let ids: Vec<Uuid> = lines.iter().map(|line| line.variant.0).collect();
    let variants = variants(&ids).await?;
    let found = ids
        .iter()
        .map(|id| {
            variants
                .get(id)
                .ok_or_else(|| errors::not_found("variant", id))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let prices = LinePrices::load(settings, market, currency, &ids, at, scope).await?;
    lines
        .iter()
        .zip(found)
        .enumerate()
        .map(|(index, (line, variant))| prices.price(index, *line, variant))
        .collect()
}

impl LinePrices {
    /// Load the price lists and any necessary rates once, regardless of the number of lines.
    pub(crate) async fn load(
        settings: &CommerceSettings,
        market: &ConfiguredMarket,
        currency: Currency,
        ids: &[Uuid],
        at: Timestamp,
        scope: &ListScope,
    ) -> Result<Self, Error> {
        let lists = load_price_lists(Variants::Ids(ids), CustomerContext::Anonymous, scope).await?;
        let market = MarketHandle::new(market.handle.as_str());
        let rates = anonymous_rates(settings, &lists, &market, &[currency], at).await?;
        Ok(Self {
            market,
            currency,
            at,
            lists: ListsByVariant::new(lists),
            rates,
        })
    }

    /// The variant was already looked up by the caller. Only a missing price can return
    /// `NotFound` here. A cart can remove that line while a quote reports the failure.
    pub(crate) fn price(
        &self,
        index: usize,
        line: LineInput,
        variant: &Variant,
    ) -> Result<PricedLine, Error> {
        self.price_with_derivation(index, line, variant)
            .map(|(price, _)| price)
    }

    /// The same price with the currency conversion the order will retain, if any.
    pub(crate) fn price_with_derivation(
        &self,
        index: usize,
        line: LineInput,
        variant: &Variant,
    ) -> Result<(PricedLine, Option<Derivation>), Error> {
        let query = PriceQuery {
            variant: line.variant,
            quantity: line.quantity,
            currency: self.currency,
            market: self.market.clone(),
            customer: CustomerContext::Anonymous,
            at: self.at,
            sellable: true,
        };
        let price =
            resolve_price(&query, &self.lists.of(variant.id), &self.rates).map_err(|error| {
                match error {
                    PriceError::NoPrice(no_price) => no_price_found(&no_price),
                    failed @ PriceError::CalculationFailed { .. } => errors::internal(failed),
                }
            })?;
        let amount = price
            .unit_price
            .minor
            .checked_mul(line.quantity.get())
            .ok_or_else(|| {
                errors::invalid_input(
                    &format!("/lines/{index}/quantity"),
                    "range",
                    "An amount is too large.",
                )
            })?;
        Ok((
            PricedLine {
                variant: line.variant,
                quantity: line.quantity,
                amount,
                includes_tax: price.prices_include_tax,
                tax_category: variant.tax_category.clone(),
                weight_g: variant.weight_g,
            },
            price.derivation,
        ))
    }
}

/// Read the variants of all lines together, including their stock and measures.
pub(crate) async fn variants(ids: &[Uuid]) -> Result<HashMap<Uuid, Variant>, Error> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(Variant::query()
        .use_write_connection()
        .filter(Variant::id.is_in(ids))
        .get()
        .await
        .map_err(db_failed)?
        .into_iter()
        .map(|variant| (variant.id, variant))
        .collect())
}
