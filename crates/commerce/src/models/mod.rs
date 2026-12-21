//! The crate-private models of commerce's tables. No model type is public: a site reads and writes
//! commerce's records only through its operations, which check their rules.
//!
//! A table with an `id` has a `#[model]`. A table whose primary key is several columns has a row
//! struct deriving `db::FromRow` instead, since a model is addressed by one key; an operation
//! writes those rows with `db::table(..).insert(values! {..})` and deletes them by filter.
//!
//! Reads chain `.use_write_connection()`, as core's stores do, so an operation sees the writes of
//! its own transaction. Ids are [`laravel::str::Uuid`], the `uuid` crate's type, which an operation
//! turns into the pricing crate's ids at the edge (`VariantId::from(variant.id)`). Decimals (a
//! margin, a rate) are canonical decimal strings: an operation parses them with the money crate.

mod cart;
mod catalog;
mod customers;
mod order;
mod payment;
mod prices;
mod rates;
mod shipping;
mod tax;

pub(crate) use cart::Cart;
pub(crate) use catalog::{
    LeafSite, LeafState, OptionValue, ProductOption, Variant, VariantOptionValue, VariantStatus,
};
pub(crate) use customers::{Company, CustomerGroup};
pub(crate) use order::{Order, OrderMail, OrderStatus};
pub(crate) use payment::{PaymentAttempt, PaymentRefund};
pub(crate) use prices::{
    CurrencyMode, Price, PriceList, PriceListCurrency, PriceListKind, PriceListMarket,
    PriceListStatus,
};
pub(crate) use rates::ExchangeRate;
pub(crate) use shipping::{
    ShippingFreeFrom, ShippingMethod, ShippingMethodCountry, ShippingMethodStatus, ShippingNames,
    ShippingRate,
};
pub(crate) use tax::{TaxRate, TaxZone, TaxZoneMember};
