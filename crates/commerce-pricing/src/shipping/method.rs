//! A shipping method as the quote sees it: its countries, rates per currency, free-from
//! amounts and maximum weight.

use std::collections::BTreeMap;

use oxleaf_money::Currency;

use crate::ids::MarketHandle;
use crate::tax::Country;

/// A shipping method of a market, as stored, with its name already chosen for the
/// quote's locale.
///
/// Amounts are whole minor units of their currency and weights whole grams.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct ShippingMethodSnapshot {
    /// The method's handle, such as `postnl`.
    pub handle: String,
    /// The market the method belongs to.
    pub market: MarketHandle,
    /// The name shown to the customer.
    pub name: String,
    /// The carrier's name, only a name.
    pub carrier: Option<String>,
    /// Whether the method is switched on.
    pub status: ShippingMethodStatus,
    /// Where the method is listed among the market's methods.
    pub position: i32,
    /// Whether the amounts include tax.
    pub prices_include_tax: bool,
    /// The heaviest shipment the method takes, or `None` for no maximum.
    pub max_weight_g: Option<i64>,
    /// The countries the method serves. Empty means every country of the market.
    pub countries: Vec<Country>,
    /// The weight tiers per currency. A currency without tiers gives no price in it.
    pub rates: BTreeMap<Currency, Vec<WeightTier>>,
    /// Per currency, the goods total from which the shipment costs 0.
    pub free_from: BTreeMap<Currency, i64>,
}

/// Whether a shipping method is switched on.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ShippingMethodStatus {
    /// Quoted for shipments.
    Active,
    /// Listed in a quote, but never available.
    Inactive,
}

/// One weight tier of a currency's rates: the amount of a shipment of at least
/// `min_weight_g`, up to the next tier.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub struct WeightTier {
    /// The lightest shipment, in grams, the tier applies to.
    pub min_weight_g: i64,
    /// The amount in minor units of the currency, at least 0.
    pub amount: i64,
}
