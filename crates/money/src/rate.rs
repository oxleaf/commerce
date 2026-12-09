//! Exact decimal factors.

use rust_decimal::Decimal;

/// An exact decimal factor: an exchange rate, a margin, later a tax rate.
///
/// Its wire form is a decimal string (`"1.0832"`), so no float ever touches it. It reads only the
/// form its schema publishes, `^-?[0-9]+(\.[0-9]+)?$`, and exactly: a string with more digits than
/// a decimal holds, or with an exponent (`"1e-2"`), is refused rather than rounded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize)]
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

impl<'de> serde::Deserialize<'de> for Rate {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Rate, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        let refused = || {
            serde::de::Error::invalid_value(
                serde::de::Unexpected::Str(&text),
                &"an exact decimal such as \"1.0832\"",
            )
        };
        if !is_plain_decimal(&text) {
            return Err(refused());
        }
        text.parse().map_err(|_| refused())
    }
}

/// Whether `text` is `^-?[0-9]+(\.[0-9]+)?$`: no sign but `-`, no exponent, no separators.
fn is_plain_decimal(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let all_digits =
        |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    match digits.split_once('.') {
        Some((whole, fraction)) => all_digits(whole) && all_digits(fraction),
        None => all_digits(digits),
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
