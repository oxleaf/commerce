//! Rounding rules that turn exact amounts into whole minor units.

use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};

use crate::error::MoneyError;

/// How an exact amount in minor units becomes a whole number of minor units.
///
/// Wire forms: `{ "kind": "minor" }`, `{ "kind": "increment", "step": 5 }`,
/// `{ "kind": "ending", "modulus": 100, "remainder": 99 }`.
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
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RoundingRule {
    /// To a whole minor unit, half away from zero.
    Minor,
    /// To the nearest multiple of `step` minor units, half away from zero (Swiss cash: 5).
    Increment {
        /// The step in minor units, at least 1.
        step: u32,
    },
    /// Up to the smallest amount at or above the value whose minor units modulo `modulus`
    /// equal `remainder` (`.99` prices: modulus 100, remainder 99). It never rounds down,
    /// so a derived price never falls below its exact value.
    Ending {
        /// What the minor units are taken modulo, at least 1 (100 for a cent ending).
        modulus: u32,
        /// The ending the result has, below `modulus` (99 for .99).
        remainder: u32,
    },
}

impl RoundingRule {
    /// Checks the rule's numbers: a step or modulus of at least 1 and a remainder below
    /// the modulus.
    ///
    /// # Errors
    ///
    /// [`MoneyError::InvalidRule`] when one of those does not hold.
    pub fn validate(&self) -> Result<(), MoneyError> {
        let valid = match *self {
            RoundingRule::Minor => true,
            RoundingRule::Increment { step } => step >= 1,
            RoundingRule::Ending { modulus, remainder } => modulus >= 1 && remainder < modulus,
        };
        if valid {
            Ok(())
        } else {
            Err(MoneyError::InvalidRule)
        }
    }

    /// Rounds an exact count of minor units to a whole one.
    pub(crate) fn apply(&self, minor: Decimal) -> Result<i64, MoneyError> {
        self.validate()?;
        let rounded = match *self {
            RoundingRule::Minor => {
                minor.round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero)
            }
            RoundingRule::Increment { step } => {
                // Rounds on the exact remainder: dividing first can round the quotient to
                // 28 digits and make a midpoint that the amount does not have.
                let step = Decimal::from(step);
                let remainder = minor % step;
                let toward_zero = minor - remainder;
                if remainder.abs() * Decimal::TWO >= step {
                    let away = if minor.is_sign_negative() {
                        -step
                    } else {
                        step
                    };
                    toward_zero.checked_add(away).ok_or(MoneyError::Overflow)?
                } else {
                    toward_zero
                }
            }
            RoundingRule::Ending { modulus, remainder } => {
                let base = minor.ceil().to_i128().ok_or(MoneyError::Overflow)?;
                let gap = (i128::from(remainder) - base).rem_euclid(i128::from(modulus));
                return base
                    .checked_add(gap)
                    .and_then(|value| i64::try_from(value).ok())
                    .ok_or(MoneyError::Overflow);
            }
        };
        rounded.to_i64().ok_or(MoneyError::Overflow)
    }
}
