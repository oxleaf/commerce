//! Exact decimal factors.

use rust_decimal::Decimal;

/// An exact decimal factor: an exchange rate, a margin, later a tax rate.
///
/// Its wire form is a decimal string (`"1.0832"`), so no float ever touches it.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(transparent)]
pub struct Rate(#[serde(with = "rust_decimal::serde::str")] Decimal);

impl Rate {
    /// Wraps a decimal.
    #[must_use]
    pub fn new(value: Decimal) -> Rate {
        Rate(value)
    }

    /// The decimal value.
    #[must_use]
    pub fn value(&self) -> Decimal {
        self.0
    }
}

impl std::str::FromStr for Rate {
    type Err = rust_decimal::Error;

    fn from_str(value: &str) -> Result<Rate, Self::Err> {
        Decimal::from_str_exact(value).map(Rate)
    }
}

impl schemars::JsonSchema for Rate {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Rate".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^-?[0-9]+(\\.[0-9]+)?$",
            "description": "An exact decimal, such as \"1.0832\"."
        })
    }
}
