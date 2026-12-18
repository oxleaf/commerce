//! The pure calculations of Oxleaf Commerce: price resolution, exchange-rate selection,
//! tax and shipping, later discounts.
//!
//! Nothing in this crate does IO. Every input, including the moment a calculation is
//! made for, is passed in, so the same input always gives the same output. The loader
//! of `oxleaf-commerce` reads [`PriceListSnapshot`]s and [`ExchangeRate`]s, and
//! [`resolve_price`] turns a [`PriceQuery`] into a [`ResolvedPrice`] that explains itself,
//! or into a [`PriceError`]: [`NoPrice`] with every list it passed over, or a calculation
//! that failed on stored data.
//!
//! For tax, a [`TaxTable`] holds the [`TaxZone`]s of a site and finds the [`TaxRate`] in
//! effect for a [`Destination`], a tax category and a moment, and [`calculate_tax`] turns a
//! [`TaxInput`] of lines and shipping into a [`TaxResult`] with the net, tax and gross of
//! each, or into a [`TaxError`].
//!
//! For shipping, [`quote_shipping`] turns a [`ShippingQuoteInput`] (a market, currency,
//! destination country, goods total and [`ShipmentWeight`]) and the market's
//! [`ShippingMethodSnapshot`]s into one [`ShippingOption`] per method: its amount, or the
//! first [`UnavailableReason`] it does not apply.
//!
//! Instants are [`jiff::Timestamp`], the type `laravel::time::Timestamp` re-exports.

mod ids;
mod query;
mod rates;
mod resolve;
mod shipping;
mod snapshot;
mod tax;
mod wire;

pub use ids::{CompanyId, CustomerGroupId, MarketHandle, PriceListId, VariantId};
pub use jiff::Timestamp;
pub use query::{CustomerContext, InvalidQuantity, PriceQuery, Quantity};
pub use rates::{EffectiveRate, ExchangeRate, RateLookup, RateSet, RateSource};
pub use resolve::{
    Derivation, NoPrice, PriceError, PriceListRef, PriceSource, ResolvedPrice, SkipReason,
    SkippedList, Tier, needs_rates, resolve_price,
};
pub use shipping::{
    ShipmentWeight, ShippingMethodSnapshot, ShippingMethodStatus, ShippingOption,
    ShippingQuoteInput, UnavailableReason, WeightTier, quote_shipping,
};
pub use snapshot::{
    CurrencyMode, CurrencyOffer, PriceListAudience, PriceListKind, PriceListSnapshot,
    PriceListStatus, PriceRow,
};
pub use tax::{
    Buyer, Country, Destination, EU_MEMBER_STATES, InvalidTaxPercent, PlaceError, RatePeriod,
    RateRole, Region, STANDARD_CATEGORY, ShippingInput, ShippingPart, ShippingResult, TaxError,
    TaxInput, TaxLine, TaxLineInput, TaxPercent, TaxRate, TaxRates, TaxResult, TaxSummary,
    TaxTable, TaxZone, ZoneRate, calculate_tax, periods_overlap,
};
