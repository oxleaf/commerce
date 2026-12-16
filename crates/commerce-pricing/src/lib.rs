//! The pure calculations of Oxleaf Commerce: price resolution and exchange-rate
//! selection, later tax and discounts.
//!
//! Nothing in this crate does IO. Every input, including the moment a calculation is
//! made for, is passed in, so the same input always gives the same output. The loader
//! of `oxleaf-commerce` reads [`PriceListSnapshot`]s and [`ExchangeRate`]s, and
//! [`resolve_price`] turns a [`PriceQuery`] into a [`ResolvedPrice`] that explains itself,
//! or into a [`PriceError`]: [`NoPrice`] with every list it passed over, or a calculation
//! that failed on stored data.
//!
//! Instants are [`jiff::Timestamp`], the type `laravel::time::Timestamp` re-exports.

mod ids;
mod query;
mod rates;
mod resolve;
mod snapshot;
mod wire;

pub use ids::{CompanyId, CustomerGroupId, MarketHandle, PriceListId, VariantId};
pub use jiff::Timestamp;
pub use query::{CustomerContext, InvalidQuantity, PriceQuery, Quantity};
pub use rates::{EffectiveRate, ExchangeRate, RateLookup, RateSet, RateSource};
pub use resolve::{
    Derivation, NoPrice, PriceError, PriceListRef, PriceSource, ResolvedPrice, SkipReason,
    SkippedList, Tier, needs_rates, resolve_price,
};
pub use snapshot::{
    CurrencyMode, CurrencyOffer, PriceListAudience, PriceListKind, PriceListSnapshot,
    PriceListStatus, PriceRow,
};
