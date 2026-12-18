//! The read `commerce_tax_calculate`: resolves each line's price for an anonymous customer, loads
//! the tax zones, and lets [`oxleaf_commerce_pricing::calculate_tax`] compute the tax of the lines
//! and the shipping at a destination.

use std::collections::HashMap;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::{
    Buyer, CustomerContext, Destination, MarketHandle, PriceError, PriceQuery, Quantity, RateRole,
    Region, ShippingInput, TaxError, TaxInput, TaxLineInput, TaxResult, VariantId, calculate_tax,
    resolve_price,
};
use oxleaf_money::Currency;
use serde::Deserialize;

use super::loader::load_tax_table;
use crate::access::ListScope;
use crate::catalog::{Variants, db_failed};
use crate::markets::CommerceSettings;
use crate::messages::{TAX_NO_ORIGIN, TAX_NO_RATE};
use crate::models::Variant;
use crate::ops::errors::{self, problem};
use crate::ops::input::WireTime;
use crate::prices::loader::{load_price_lists, load_rates};
use crate::prices::resolve::{configured_market, no_price_found};

/// The input of `commerce_tax_calculate`: the tax of `lines` and `shipping` in `currency`, for a
/// market given as the market itself or as one of its sites, sold to `buyer` at `destination`, at
/// `at` (the read's now when left out).
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaxCalculate {
    /// A site handle; the tax is for the market the site is in. Give a site or a market.
    pub(crate) site: Option<String>,
    /// A market handle; its tax origin is the country whose rates its prices that include tax
    /// contain.
    pub(crate) market: Option<String>,
    /// Where the goods go: a country, and optionally a region of it.
    pub(crate) destination: Destination,
    pub(crate) buyer: BuyerInput,
    /// The variants bought; each line's amount is its unit price times its quantity.
    pub(crate) lines: Vec<LineInput>,
    pub(crate) currency: Currency,
    /// The shipping cost, split over the lines' tax categories.
    pub(crate) shipping: Option<ShippingCost>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) at: Option<Timestamp>,
}

/// Who buys: a consumer, or a business whose VAT number is verified or not. Only a verified number
/// lets reverse charge apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum BuyerInput {
    Consumer,
    Business { vat_number_verified: bool },
}

impl From<BuyerInput> for Buyer {
    fn from(buyer: BuyerInput) -> Buyer {
        match buyer {
            BuyerInput::Consumer => Buyer::Consumer,
            BuyerInput::Business {
                vat_number_verified,
            } => Buyer::Business {
                vat_number_verified,
            },
        }
    }
}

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

/// A shipping cost in minor units of the input's currency, and whether it includes tax.
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShippingCost {
    pub(crate) amount: i64,
    pub(crate) includes_tax: bool,
}

impl TaxCalculate {
    /// The tax of the lines and the shipping. Each line is priced as `commerce_price_resolve`
    /// prices it for an anonymous customer: its amount is the unit price times the quantity, it
    /// includes tax when the winning list's prices do, and its key is its variant's id. Its tax
    /// category is its variant's.
    ///
    /// # Errors
    ///
    /// - `InvalidInput` when neither or both of `site` and `market` are given, or when an amount
    ///   leaves the range of `i64` minor units.
    /// - `ValidationFailed` at `shipping.amount` with `validation.intMin` when the shipping cost is
    ///   below 0: a shipping cost never lowers an order's total.
    /// - `NotFound` for a market, a site in no market or a variant that does not exist; `NotFound`
    ///   with the resource `price` when no list gives a line a price.
    /// - `ValidationFailed` with `commerce.tax.noRate` (the arguments `country`, `region`,
    ///   `category` and `role`) when no rate is in effect for a line's category at the destination,
    ///   or at the origin for an amount that includes tax; with `commerce.tax.noOrigin` when an
    ///   amount includes tax and the market has no tax origin. The problem is at the first line it
    ///   concerns, or at `shipping` when no line does.
    /// - `Internal` when a derived price cannot be calculated from a list's stored data, or the
    ///   database fails.
    pub(crate) async fn run(
        self,
        settings: &CommerceSettings,
        now: Timestamp,
    ) -> Result<TaxResult, Error> {
        if self.shipping.is_some_and(|shipping| shipping.amount < 0) {
            return Err(errors::validation_failed(vec![
                problem("shipping.amount", "validation.intMin").with("min", 0_i64),
            ]));
        }
        let market = configured_market(settings, self.site.as_deref(), self.market.as_deref())?;
        let at = self.at.unwrap_or(now);
        let categories = self.categories().await?;
        let ids: Vec<Uuid> = self.lines.iter().map(|line| line.variant.0).collect();
        let provider = settings.provider();
        let lists = load_price_lists(
            Variants::Ids(&ids),
            CustomerContext::Anonymous,
            &ListScope::All,
        )
        .await?;
        let rates = load_rates(provider.name, provider.base).await?;
        let mut lines = Vec::with_capacity(self.lines.len());
        for (index, (line, category)) in self.lines.iter().zip(categories).enumerate() {
            let query = PriceQuery {
                variant: line.variant,
                quantity: line.quantity,
                currency: self.currency,
                market: MarketHandle::new(market.handle.as_str()),
                customer: CustomerContext::Anonymous,
                at,
                // Resolution only copies it into its result, which this read does not return.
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
                .ok_or_else(|| overflow(&format!("/lines/{index}/quantity")))?;
            lines.push(TaxLineInput {
                key: line.variant.0.to_string(),
                category,
                amount,
                includes_tax: price.prices_include_tax,
            });
        }
        let input = TaxInput {
            currency: self.currency,
            origin: market.tax_origin,
            destination: self.destination,
            buyer: self.buyer.into(),
            categories: settings
                .tax_categories()
                .iter()
                .map(|category| category.handle.clone())
                .collect(),
            lines,
            shipping: self.shipping.map(|shipping| ShippingInput {
                amount: shipping.amount,
                includes_tax: shipping.includes_tax,
            }),
            at,
        };
        let table = load_tax_table().await?;
        calculate_tax(&input, &table).map_err(|error| tax_failed(&input, error))
    }

    /// The tax category of each line's variant, in line order, read in one query.
    ///
    /// # Errors
    ///
    /// `NotFound` for the first line whose variant does not exist.
    async fn categories(&self) -> Result<Vec<String>, Error> {
        let ids: Vec<Uuid> = self.lines.iter().map(|line| line.variant.0).collect();
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let found: HashMap<Uuid, String> = Variant::query()
            .use_write_connection()
            .filter(Variant::id.is_in(&ids))
            .get()
            .await
            .map_err(db_failed)?
            .into_iter()
            .map(|variant| (variant.id, variant.tax_category))
            .collect();
        ids.iter()
            .map(|id| {
                found
                    .get(id)
                    .cloned()
                    .ok_or_else(|| errors::not_found("variant", id))
            })
            .collect()
    }
}

/// `InvalidInput` for an amount that leaves the range of `i64` minor units, at `pointer`.
fn overflow(pointer: &str) -> Error {
    errors::invalid_input(pointer, "range", "An amount is too large.")
}

/// The error of a calculation that failed on `input`, at the first line it concerns.
fn tax_failed(input: &TaxInput, error: TaxError) -> Error {
    match error {
        TaxError::NoTaxOrigin => {
            let at = path_of(input, |line| line.includes_tax);
            errors::validation_failed(vec![problem(at, TAX_NO_ORIGIN)])
        }
        TaxError::NoTaxRate {
            country,
            region,
            category,
            role,
        } => {
            let at = path_of(input, |line| {
                line.category == category && (role == RateRole::Destination || line.includes_tax)
            });
            errors::validation_failed(vec![
                problem(at, TAX_NO_RATE)
                    .with("country", country.as_str())
                    .with("region", region.as_ref().map(Region::as_str))
                    .with("category", category.as_str())
                    .with("role", role.as_str()),
            ])
        }
        TaxError::Overflow => overflow(""),
    }
}

/// The path of the first line of `input` that `concerns`, `lines.<index>`, or `shipping` when
/// none does: the failure then comes from a part of the shipping.
fn path_of(input: &TaxInput, concerns: impl Fn(&TaxLineInput) -> bool) -> String {
    input
        .lines
        .iter()
        .position(concerns)
        .map_or_else(|| "shipping".to_owned(), |index| format!("lines.{index}"))
}
