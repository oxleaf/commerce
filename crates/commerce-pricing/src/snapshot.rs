//! A price list as `resolve_price` reads it: its settings and its stored prices.

use jiff::Timestamp;
use oxleaf_money::{Currency, Money, Rate, RoundingRule};

use crate::ids::{CompanyId, CustomerGroupId, MarketHandle, PriceListId, VariantId};
use crate::query::Quantity;

/// One price list with everything price resolution needs (spec `catalog.md` 7).
///
/// The loader of `oxleaf-commerce` builds it from `commerce_price_lists` and its
/// markets, currencies and prices. A snapshot may hold the prices of every variant or
/// only those of the variant asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriceListSnapshot {
    /// The list's id.
    pub id: PriceListId,
    /// The list's unique handle; breaks ties of precedence in byte order.
    pub handle: String,
    /// Whom the list prices for.
    pub audience: PriceListAudience,
    /// The currency with stored prices; always offered.
    pub base_currency: Currency,
    /// Whether the amounts were entered including tax.
    pub prices_include_tax: bool,
    /// Higher first among lists of the same kind.
    pub priority: i32,
    /// Whether the list is switched on.
    pub status: PriceListStatus,
    /// From when the list is in effect; `None` is always.
    pub starts_at: Option<Timestamp>,
    /// Until when the list is in effect, exclusive; `None` is forever.
    pub ends_at: Option<Timestamp>,
    /// The markets the list prices for.
    pub markets: Vec<MarketHandle>,
    /// The currencies offered besides the base currency, each with its mode.
    pub currencies: Vec<CurrencyOffer>,
    /// The stored price rows, of the base currency and of `fixed` currencies.
    pub prices: Vec<PriceRow>,
}

/// Whom a price list prices for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriceListAudience {
    /// Everyone.
    Default,
    /// The customers of one group, and the companies in it.
    Group(CustomerGroupId),
    /// One company.
    Company(CompanyId),
}

impl PriceListAudience {
    /// The kind of list this audience makes.
    #[must_use]
    pub fn kind(&self) -> PriceListKind {
        match self {
            PriceListAudience::Default => PriceListKind::Default,
            PriceListAudience::Group(_) => PriceListKind::Group,
            PriceListAudience::Company(_) => PriceListKind::Company,
        }
    }
}

/// The kind of a price list. Its wire form is `"default"`, `"group"` or `"company"`.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum PriceListKind {
    /// A list for everyone.
    Default,
    /// A list for a customer group.
    Group,
    /// A list for one company.
    Company,
}

/// Whether a price list is switched on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PriceListStatus {
    /// In effect within its dates.
    Active,
    /// Never in effect.
    Inactive,
}

/// A currency a list offers besides its base currency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CurrencyOffer {
    /// The currency.
    pub currency: Currency,
    /// Where its prices come from.
    pub mode: CurrencyMode,
}

/// Where the prices of an offered currency come from (spec `catalog.md` 7.2 rule 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurrencyMode {
    /// Stored prices in that currency.
    Fixed,
    /// The base price × the exchange rate, rounded with `rounding`.
    Derived {
        /// The rule that turns the exact amount into the price.
        rounding: RoundingRule,
    },
    /// The base price × the exchange rate × (1 + `margin`), rounded with `rounding`.
    DerivedMargin {
        /// The margin, from `-0.99` to `10`.
        margin: Rate,
        /// The rule that turns the exact amount into the price.
        rounding: RoundingRule,
    },
}

/// One stored price: a variant's unit price from `min_quantity` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PriceRow {
    /// The variant priced.
    pub variant: VariantId,
    /// The smallest quantity the price applies to.
    pub min_quantity: Quantity,
    /// The unit price, in the base currency or a `fixed` currency.
    pub amount: Money,
}
