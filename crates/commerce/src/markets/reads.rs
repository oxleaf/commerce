//! The read `commerce_market_list`: the markets of the configuration. Any principal may run it: it
//! describes the site's code and holds no record.

use std::collections::BTreeMap;

use oxleaf_commerce_pricing::Country;
use oxleaf_money::Currency;
use serde::{Deserialize, Serialize};

use super::{CommerceSettings, ConfiguredMarket};

/// The input of `commerce_market_list`: no fields (`{}`).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub(crate) struct MarketList {}

/// What `commerce_market_list` returns: every market, in declaration order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct MarketListView {
    pub(crate) items: Vec<MarketView>,
}

/// One market of the configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct MarketView {
    /// The record key: the market's handle.
    pub(crate) id: String,
    pub(crate) handle: String,
    /// The market's label: one member per language, `{ "en": …, "nl": … }`.
    pub(crate) label: BTreeMap<String, String>,
    /// The handles of its sites, in declaration order.
    pub(crate) sites: Vec<String>,
    /// Its currencies, in declaration order.
    pub(crate) currencies: Vec<Currency>,
    pub(crate) default_currency: Currency,
    /// The country whose tax rates its prices that include tax contain; `null` when not set.
    pub(crate) tax_origin: Option<Country>,
    /// The countries it delivers to, in declaration order; `[]` when not set.
    pub(crate) countries: Vec<Country>,
}

impl MarketList {
    /// The markets of `settings`.
    pub(crate) fn run(self, settings: &CommerceSettings) -> MarketListView {
        let MarketList {} = self;

        MarketListView {
            items: settings.markets().iter().map(MarketView::from).collect(),
        }
    }
}

impl From<&ConfiguredMarket> for MarketView {
    fn from(market: &ConfiguredMarket) -> MarketView {
        MarketView {
            id: market.handle.clone(),
            handle: market.handle.clone(),
            label: market
                .label
                .languages()
                .map(|(language, text)| (language.to_owned(), text.to_owned()))
                .collect(),
            sites: market.sites.clone(),
            currencies: market.currencies.clone(),
            default_currency: market.default_currency,
            tax_origin: market.tax_origin,
            countries: market.countries.clone(),
        }
    }
}
