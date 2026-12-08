//! Exact money: ISO 4217 currencies, `i64` minor units, decimal rates and explicit
//! rounding.
//!
//! An amount is a whole number of minor units ([`Money`]). A calculation works on an
//! unrounded [`Exact`] amount (multiplying by a [`Rate`], converting to another currency)
//! and rounds once, at its edge, with a [`RoundingRule`]. Every step is checked: an
//! overflow or a mix of currencies is an error, never a wrap. The crate does no IO.

mod currency;
mod currency_table;
mod error;
mod money;
mod rate;
mod rounding;

pub use currency::Currency;
pub use error::MoneyError;
pub use money::{Exact, Money};
pub use rate::Rate;
pub use rounding::RoundingRule;
pub use rust_decimal::Decimal;

/// Runs the examples of `README.md` as doc tests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
