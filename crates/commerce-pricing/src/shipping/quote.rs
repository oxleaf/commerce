//! The shipping quote: what each method of a market costs for one shipment, or the first
//! reason it does not apply.

use oxleaf_money::Currency;

use super::method::{ShippingMethodSnapshot, ShippingMethodStatus, WeightTier};
use crate::ids::MarketHandle;
use crate::tax::Country;

/// The shipment a quote is made for.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ShippingQuoteInput {
    /// The market whose methods are quoted.
    pub market: MarketHandle,
    /// The currency of the goods total and the shipping amounts.
    pub currency: Currency,
    /// The destination country.
    pub country: Country,
    /// The sum of the lines' amounts as price resolution gives them, before tax and
    /// shipping, in minor units of `currency`.
    pub goods_total: i64,
    /// The weight of the shipment.
    pub weight: ShipmentWeight,
}

/// The weight of a shipment: the sum of each line's weight times its quantity.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ShipmentWeight {
    /// The weight in grams.
    Known(i64),
    /// A line's variant has no weight, so the shipment's weight is not known.
    Unknown,
}

/// What one shipping method costs for the shipment, or why it does not apply.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ShippingOption {
    /// The method's handle.
    pub method: String,
    /// The method's name.
    pub name: String,
    /// The carrier's name.
    pub carrier: Option<String>,
    /// Whether the method applies to the shipment.
    pub available: bool,
    /// The amount in minor units of `currency`, or `None` when the method does not apply.
    pub amount: Option<i64>,
    /// The currency of the quote.
    pub currency: Currency,
    /// Whether the amount includes tax.
    pub prices_include_tax: bool,
    /// Whether the shipment is free because the goods total reaches the method's
    /// free-from amount.
    pub free: bool,
    /// Why the method does not apply, or `None` when it does.
    pub reason: Option<UnavailableReason>,
}

/// Why a shipping method does not apply to a shipment. When several hold, the quote gives
/// the first in this order.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum UnavailableReason {
    /// The method is switched off.
    Inactive,
    /// The method does not serve the destination country.
    CountryNotServed,
    /// The method has no rate in the currency for the weight.
    NoPriceInCurrency,
    /// The weight is unknown and the method's price or maximum depends on it.
    WeightUnknown,
    /// The shipment is heavier than the method's maximum.
    TooHeavy,
}

/// Quotes every method of the input's market for the shipment.
///
/// Methods of other markets are left out. The options follow the methods' `position`, then
/// their `handle`. A method that does not apply gives an option without an amount and the
/// first [`UnavailableReason`] that holds, in the order the enum declares them.
#[must_use]
pub fn quote_shipping(
    input: &ShippingQuoteInput,
    methods: &[ShippingMethodSnapshot],
) -> Vec<ShippingOption> {
    let mut methods: Vec<&ShippingMethodSnapshot> = methods
        .iter()
        .filter(|method| method.market == input.market)
        .collect();
    methods.sort_by(|a, b| (a.position, &a.handle).cmp(&(b.position, &b.handle)));
    methods
        .into_iter()
        .map(|method| option(input, method))
        .collect()
}

/// The option of one method for the shipment.
fn option(input: &ShippingQuoteInput, method: &ShippingMethodSnapshot) -> ShippingOption {
    let (amount, free, reason) = match price(input, method) {
        Ok(_) if is_free(input, method) => (Some(0), true, None),
        Ok(amount) => (Some(amount), false, None),
        Err(reason) => (None, false, Some(reason)),
    };
    ShippingOption {
        method: method.handle.clone(),
        name: method.name.clone(),
        carrier: method.carrier.clone(),
        available: amount.is_some(),
        amount,
        currency: input.currency,
        prices_include_tax: method.prices_include_tax,
        free,
        reason,
    }
}

/// Whether the goods total reaches the method's free-from amount in the quote's currency.
fn is_free(input: &ShippingQuoteInput, method: &ShippingMethodSnapshot) -> bool {
    method
        .free_from
        .get(&input.currency)
        .is_some_and(|&threshold| input.goods_total >= threshold)
}

/// The amount of the shipment by `method`, or the first reason the method does not apply.
fn price(
    input: &ShippingQuoteInput,
    method: &ShippingMethodSnapshot,
) -> Result<i64, UnavailableReason> {
    if method.status == ShippingMethodStatus::Inactive {
        return Err(UnavailableReason::Inactive);
    }
    if !method.countries.is_empty() && !method.countries.contains(&input.country) {
        return Err(UnavailableReason::CountryNotServed);
    }
    let tiers = method
        .rates
        .get(&input.currency)
        .map(Vec::as_slice)
        .unwrap_or_default();
    if tiers.is_empty() {
        return Err(UnavailableReason::NoPriceInCurrency);
    }
    match input.weight {
        ShipmentWeight::Known(weight) => {
            let amount = rate(tiers, weight).ok_or(UnavailableReason::NoPriceInCurrency)?;
            if method.max_weight_g.is_some_and(|max| weight > max) {
                return Err(UnavailableReason::TooHeavy);
            }
            Ok(amount)
        }
        // Without a weight, only a method whose price and limit do not depend on it applies:
        // tiers at 0 alone and no maximum.
        ShipmentWeight::Unknown => {
            if method.max_weight_g.is_some() || tiers.iter().any(|tier| tier.min_weight_g > 0) {
                return Err(UnavailableReason::WeightUnknown);
            }
            rate(tiers, 0).ok_or(UnavailableReason::NoPriceInCurrency)
        }
    }
}

/// The amount of the tier with the greatest `min_weight_g` at or below `weight`, or `None`
/// when every tier starts above it.
fn rate(tiers: &[WeightTier], weight: i64) -> Option<i64> {
    tiers
        .iter()
        .filter(|tier| tier.min_weight_g <= weight)
        .max_by_key(|tier| tier.min_weight_g)
        .map(|tier| tier.amount)
}
