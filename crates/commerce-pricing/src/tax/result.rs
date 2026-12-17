//! The result of a tax calculation, which explains itself line by line.

use oxleaf_money::Currency;

use super::percent::TaxPercent;

/// The tax of a set of lines and a shipping cost for one destination.
///
/// Amounts are whole minor units of `currency`. The totals are the sums of the lines and
/// the shipping.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaxResult {
    /// The currency of every amount.
    pub currency: Currency,
    /// Whether reverse charge applies: a business with a verified VAT number in another EU
    /// member state than the origin. Every line and the shipping then carry tax 0.
    pub reverse_charge: bool,
    /// The lines, in the order they were given.
    pub lines: Vec<TaxLine>,
    /// The shipping, all zero without parts when there is none.
    pub shipping: ShippingResult,
    /// The lines and shipping parts summed per zone, category and rate, in the order the
    /// categories are declared.
    pub taxes: Vec<TaxSummary>,
    /// The net of the lines and the shipping.
    pub net: i64,
    /// The tax of the lines and the shipping.
    pub tax: i64,
    /// The gross of the lines and the shipping.
    pub gross: i64,
}

/// The tax of one line.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaxLine {
    /// The line's key, as given.
    pub key: String,
    /// The line's tax category.
    pub category: String,
    /// The handle of the destination's zone the rate comes from.
    pub zone: String,
    /// The rate applied: the destination's rate, or 0 under reverse charge.
    pub rate: TaxPercent,
    /// The origin's rate the amount included, or `None` for an amount that excludes tax.
    pub origin_rate: Option<TaxPercent>,
    /// The amount without tax.
    pub net: i64,
    /// The tax.
    pub tax: i64,
    /// `net + tax`.
    pub gross: i64,
}

/// The tax of the shipping: the sums of its parts.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ShippingResult {
    /// The net of the parts.
    pub net: i64,
    /// The tax of the parts.
    pub tax: i64,
    /// The gross of the parts.
    pub gross: i64,
    /// The shipping amount split over the categories of the lines, each taxed as a line of
    /// its category. A category whose share is zero has no part.
    pub parts: Vec<ShippingPart>,
}

/// The part of the shipping that falls to one tax category.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ShippingPart {
    /// The tax category.
    pub category: String,
    /// The part of the shipping amount, as given: including or excluding tax as the shipping.
    pub amount: i64,
    /// The handle of the destination's zone the rate comes from.
    pub zone: String,
    /// The rate applied: the destination's rate, or 0 under reverse charge.
    pub rate: TaxPercent,
    /// The origin's rate the amount included, or `None` for shipping that excludes tax.
    pub origin_rate: Option<TaxPercent>,
    /// The part without tax.
    pub net: i64,
    /// The tax.
    pub tax: i64,
    /// `net + tax`.
    pub gross: i64,
}

/// The net and tax of every line and shipping part with one zone, category and rate.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct TaxSummary {
    /// The zone's handle.
    pub zone: String,
    /// The tax category.
    pub category: String,
    /// The rate applied.
    pub rate: TaxPercent,
    /// The summed net.
    pub net: i64,
    /// The summed tax.
    pub tax: i64,
}
