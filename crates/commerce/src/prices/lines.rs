//! Line pricing: [`price_lines`] prices each line of an order-like input as
//! `commerce_price_resolve` prices it for an anonymous customer, and gives it the measures of its
//! variant. The tax calculation and the shipping quote both start from it.

use std::collections::HashMap;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::{
    CustomerContext, MarketHandle, PriceError, PriceQuery, Quantity, VariantId, resolve_price,
};
use oxleaf_money::Currency;
use serde::Deserialize;

use super::loader::{load_price_lists, load_rates};
use super::resolve::no_price_found;
use crate::access::ListScope;
use crate::catalog::{Variants, db_failed};
use crate::markets::{CommerceSettings, ConfiguredMarket};
use crate::models::Variant;
use crate::ops::errors;

/// A line: `quantity` units of `variant`.
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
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

/// The variant's tax category and weight, as a line needs them.
struct Measures {
    tax_category: String,
    weight_g: Option<i32>,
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
    let measures = measures(&ids).await?;
    let provider = settings.provider();
    let lists = load_price_lists(Variants::Ids(&ids), CustomerContext::Anonymous, scope).await?;
    let rates = load_rates(provider.name, provider.base).await?;
    let mut priced = Vec::with_capacity(lines.len());
    for (index, (line, measures)) in lines.iter().zip(measures).enumerate() {
        let query = PriceQuery {
            variant: line.variant,
            quantity: line.quantity,
            currency,
            market: MarketHandle::new(market.handle.as_str()),
            customer: CustomerContext::Anonymous,
            at,
            // Resolution only copies it into its result, which a priced line does not carry.
            sellable: true,
        };
        let price = resolve_price(&query, &lists, &rates).map_err(|error| match error {
            PriceError::NoPrice(no_price) => no_price_found(&no_price),
            failed @ PriceError::CalculationFailed { .. } => errors::internal(failed),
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
        priced.push(PricedLine {
            variant: line.variant,
            quantity: line.quantity,
            amount,
            includes_tax: price.prices_include_tax,
            tax_category: measures.tax_category,
            weight_g: measures.weight_g,
        });
    }
    Ok(priced)
}

/// The tax category and weight of each variant of `ids`, in their order, read in one query.
///
/// # Errors
///
/// `NotFound` for the first variant that does not exist.
async fn measures(ids: &[Uuid]) -> Result<Vec<Measures>, Error> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let found: HashMap<Uuid, Variant> = Variant::query()
        .use_write_connection()
        .filter(Variant::id.is_in(ids))
        .get()
        .await
        .map_err(db_failed)?
        .into_iter()
        .map(|variant| (variant.id, variant))
        .collect();
    ids.iter()
        .map(|id| {
            found
                .get(id)
                .map(|variant| Measures {
                    tax_category: variant.tax_category.clone(),
                    weight_g: variant.weight_g,
                })
                .ok_or_else(|| errors::not_found("variant", id))
        })
        .collect()
}
