//! Exchange rates (spec catalog.md 8.1).

use laravel::model::model;
use laravel::str::Uuid;
use laravel::time::Timestamp;

/// A row of `commerce_exchange_rates`: units of `quote` per unit of `base`, as observed at
/// `observed_at`.
#[model(table = "commerce_exchange_rates")]
pub(crate) struct ExchangeRate {
    pub(crate) id: Uuid,
    /// The insertion order, assigned by the database: of two rates observed at once, the one with
    /// the higher `seq` was stored last and wins (spec 8.1, rule 4).
    #[default]
    pub(crate) seq: i64,
    pub(crate) base: String,
    pub(crate) quote: String,
    /// A canonical decimal string above zero.
    pub(crate) rate: String,
    /// `provider:<name>` or `manual`.
    pub(crate) source: String,
    /// Only a manual rate is pinned.
    pub(crate) pinned: bool,
    pub(crate) observed_at: Timestamp,
    pub(crate) created_at: Timestamp,
}
