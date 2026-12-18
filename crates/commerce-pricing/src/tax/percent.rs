//! A tax rate as a percentage.

use std::borrow::Cow;

use oxleaf_money::Decimal;

/// A tax rate in percent, such as 21 or 5.5: from 0 up to but not including 100, with at
/// most four decimals.
///
/// It is kept canonical, without trailing zeros, so `21.0` is `21` and `5.50` is `5.5`.
/// Its wire form is the canonical decimal string (`"21"`, `"5.5"`, `"0"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaxPercent(Decimal);

impl TaxPercent {
    /// The most decimals a tax rate may have.
    const MAX_DECIMALS: u32 = 4;

    /// A rate of 0%.
    pub const ZERO: TaxPercent = TaxPercent(Decimal::ZERO);

    /// The tax rate `value`, made canonical.
    ///
    /// # Errors
    ///
    /// [`InvalidTaxPercent::OutOfRange`] when `value` is below 0 or 100 or above, and
    /// [`InvalidTaxPercent::TooManyDecimals`] when it has more than four decimals once
    /// trailing zeros are dropped.
    pub fn new(value: Decimal) -> Result<TaxPercent, InvalidTaxPercent> {
        let value = value.normalize();
        if value.is_sign_negative() || value >= Decimal::ONE_HUNDRED {
            return Err(InvalidTaxPercent::OutOfRange);
        }
        if value.scale() > TaxPercent::MAX_DECIMALS {
            return Err(InvalidTaxPercent::TooManyDecimals);
        }
        Ok(TaxPercent(value))
    }

    /// The percentage, such as 21 for 21%.
    #[must_use]
    pub fn value(self) -> Decimal {
        self.0
    }
}

impl std::str::FromStr for TaxPercent {
    type Err = InvalidTaxPercent;

    /// Reads a plain decimal string such as `"21"` or `"5.5"`: one or two digits, then
    /// optionally a point and one to four digits, without sign, separators or exponent.
    ///
    /// # Errors
    ///
    /// [`InvalidTaxPercent::NotADecimal`] when `value` is not a plain decimal,
    /// [`InvalidTaxPercent::OutOfRange`] when it has more than two whole digits, and
    /// [`InvalidTaxPercent::TooManyDecimals`] when it has more than four decimals, trailing
    /// zeros included.
    fn from_str(value: &str) -> Result<TaxPercent, InvalidTaxPercent> {
        let (whole, fraction) = match value.split_once('.') {
            Some((whole, fraction)) => (whole, Some(fraction)),
            None => (value, None),
        };
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if !digits(whole) || fraction.is_some_and(|fraction| !digits(fraction)) {
            return Err(InvalidTaxPercent::NotADecimal);
        }
        if whole.len() > 2 {
            return Err(InvalidTaxPercent::OutOfRange);
        }
        if fraction.is_some_and(|fraction| fraction.len() > TaxPercent::MAX_DECIMALS as usize) {
            return Err(InvalidTaxPercent::TooManyDecimals);
        }
        let decimal = Decimal::from_str_exact(value).map_err(|_| InvalidTaxPercent::NotADecimal)?;
        TaxPercent::new(decimal)
    }
}

impl std::fmt::Display for TaxPercent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

/// A tax rate that is not valid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InvalidTaxPercent {
    /// Not a plain decimal string.
    #[error("a tax rate must be a decimal, such as \"21\" or \"5.5\"")]
    NotADecimal,
    /// Below 0, or 100 or above.
    #[error("a tax rate must be from 0 up to but not including 100")]
    OutOfRange,
    /// More than four decimals.
    #[error("a tax rate has at most four decimals")]
    TooManyDecimals,
}

impl serde::Serialize for TaxPercent {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for TaxPercent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<TaxPercent, D::Error> {
        let value = Cow::<str>::deserialize(deserializer)?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for TaxPercent {
    fn schema_name() -> Cow<'static, str> {
        "TaxPercent".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^[0-9]{1,2}(\\.[0-9]{1,4})?$",
            "description": "A tax rate in percent, from 0 up to but not including 100, with at most four decimals, such as \"21\" or \"5.5\"."
        })
    }
}
