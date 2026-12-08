//! The errors of money arithmetic.

/// Why a money operation failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MoneyError {
    /// The code is not an active ISO 4217 code in upper case.
    #[error("unknown currency: {0:?}")]
    UnknownCurrency(String),
    /// Two amounts of different currencies met in one operation.
    #[error("currency mismatch")]
    CurrencyMismatch,
    /// The result does not fit an `i64` count of minor units.
    #[error("amount overflow")]
    Overflow,
    /// A rounding rule with a step or modulus of zero, or a remainder outside its modulus.
    #[error("invalid rounding rule")]
    InvalidRule,
    /// An exchange rate of zero or below.
    #[error("invalid exchange rate")]
    InvalidRate,
}
