//! Amounts of money: whole minor units, and exact amounts that still have to be rounded.

use rust_decimal::Decimal;

use crate::currency::Currency;
use crate::error::MoneyError;
use crate::rate::Rate;
use crate::rounding::RoundingRule;

/// A whole number of minor units of one currency: 1995 EUR is €19.95.
///
/// Its wire form is `{ "amount": 1995, "currency": "EUR" }`. Arithmetic is checked:
/// an overflow or a mix of currencies is an error, never a wrap.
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
#[serde(deny_unknown_fields)]
pub struct Money {
    /// The count of minor units.
    #[serde(rename = "amount")]
    pub minor: i64,
    /// The currency.
    pub currency: Currency,
}

impl Money {
    /// An amount of `minor` units of `currency`.
    #[must_use]
    pub fn new(minor: i64, currency: Currency) -> Money {
        Money { minor, currency }
    }

    /// Adds an amount of the same currency.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] when `other` has another currency, and
    /// [`MoneyError::Overflow`] when the sum does not fit an `i64`.
    pub fn checked_add(self, other: Money) -> Result<Money, MoneyError> {
        self.same_currency(other)?;
        self.with_minor(self.minor.checked_add(other.minor))
    }

    /// Subtracts an amount of the same currency.
    ///
    /// # Errors
    ///
    /// [`MoneyError::CurrencyMismatch`] when `other` has another currency, and
    /// [`MoneyError::Overflow`] when the difference does not fit an `i64`.
    pub fn checked_sub(self, other: Money) -> Result<Money, MoneyError> {
        self.same_currency(other)?;
        self.with_minor(self.minor.checked_sub(other.minor))
    }

    /// Multiplies by a whole quantity.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] when the product does not fit an `i64`.
    pub fn checked_mul(self, quantity: i64) -> Result<Money, MoneyError> {
        self.with_minor(self.minor.checked_mul(quantity))
    }

    /// The same amount as an exact value, to calculate with before rounding once.
    #[must_use]
    pub fn to_exact(self) -> Exact {
        Exact {
            minor: Decimal::from(self.minor),
            currency: self.currency,
        }
    }

    /// The same amount in currency `to` at `rate` (units of `to` per unit of this
    /// currency), still unrounded.
    ///
    /// # Errors
    ///
    /// As [`Exact::convert`].
    pub fn convert(self, rate: Rate, to: Currency) -> Result<Exact, MoneyError> {
        self.to_exact().convert(rate, to)
    }

    fn same_currency(self, other: Money) -> Result<(), MoneyError> {
        if self.currency == other.currency {
            Ok(())
        } else {
            Err(MoneyError::CurrencyMismatch)
        }
    }

    fn with_minor(self, minor: Option<i64>) -> Result<Money, MoneyError> {
        minor
            .map(|minor| Money {
                minor,
                currency: self.currency,
            })
            .ok_or(MoneyError::Overflow)
    }
}

/// An unrounded amount in minor units of one currency. Only [`Exact::round`] turns it
/// into [`Money`], so a calculation rounds once, at its edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exact {
    /// The exact count of minor units, such as 2160.984.
    pub minor: Decimal,
    /// The currency.
    pub currency: Currency,
}

impl Exact {
    /// An exact amount of `minor` units of `currency`.
    #[must_use]
    pub fn new(minor: Decimal, currency: Currency) -> Exact {
        Exact { minor, currency }
    }

    /// Rounds to whole minor units with `rule`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::InvalidRule`] when `rule` is invalid ([`RoundingRule::validate`]), and
    /// [`MoneyError::Overflow`] when the result does not fit an `i64`.
    pub fn round(&self, rule: RoundingRule) -> Result<Money, MoneyError> {
        Ok(Money {
            minor: rule.apply(self.minor)?,
            currency: self.currency,
        })
    }

    /// Multiplies by an exact factor, such as `1 + margin`, without rounding.
    ///
    /// # Errors
    ///
    /// [`MoneyError::Overflow`] when the product exceeds the range of a decimal.
    pub fn scaled(&self, factor: Rate) -> Result<Exact, MoneyError> {
        let minor = self
            .minor
            .checked_mul(factor.value())
            .ok_or(MoneyError::Overflow)?;
        Ok(Exact {
            minor,
            currency: self.currency,
        })
    }

    /// Converts to currency `to` at `rate` (units of `to` per unit of this currency),
    /// without rounding: `minor / 10^exponent(from) × rate × 10^exponent(to)`.
    ///
    /// # Errors
    ///
    /// [`MoneyError::InvalidRate`] when `rate` is zero or below, and
    /// [`MoneyError::Overflow`] when the result exceeds the range of a decimal.
    pub fn convert(&self, rate: Rate, to: Currency) -> Result<Exact, MoneyError> {
        if rate.value() <= Decimal::ZERO {
            return Err(MoneyError::InvalidRate);
        }
        let shift = i32::from(to.exponent()) - i32::from(self.currency.exponent());
        let factor = Decimal::from(10_i64.pow(shift.unsigned_abs()));
        let scaled = self
            .minor
            .checked_mul(rate.value())
            .ok_or(MoneyError::Overflow)?;
        let minor = if shift >= 0 {
            scaled.checked_mul(factor)
        } else {
            scaled.checked_div(factor)
        }
        .ok_or(MoneyError::Overflow)?;
        Ok(Exact {
            minor,
            currency: to,
        })
    }
}
