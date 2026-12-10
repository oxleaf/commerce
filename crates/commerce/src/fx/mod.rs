//! Exchange-rate providers (spec `catalog.md` 8.2): where imported rates come from.
//!
//! A [`RateProvider`] publishes rates from its base currency to quote currencies. A site picks one
//! with [`crate::CommerceBuilder::rate_provider`]; without that call commerce uses
//! [`EcbProvider`]. Its rates are stored with the source `provider:<name>`, and they are the legs
//! of every cross rate.
//!
//! ```ignore
//! CommerceServiceProvider::new(|c| {
//!     c.rate_provider(EcbProvider::default());
//! })
//! ```

mod ecb;

pub use ecb::EcbProvider;

use laravel::http::client;
use laravel::time::Timestamp;
use oxleaf_money::{Currency, Rate};

/// A source of exchange rates from one base currency.
#[async_trait::async_trait]
pub trait RateProvider: Send + Sync + 'static {
    /// The provider's name, such as `"ecb"`: its rates are stored with the source
    /// `provider:<name>`. It must match `^[a-z][a-z0-9_]*$`, or the app refuses to boot.
    fn name(&self) -> &'static str;

    /// The provider's base currency: every rate it publishes converts from it.
    fn base(&self) -> Currency;

    /// The time of day, `HH:MM` in UTC, at which the daily import runs unless the site picks
    /// another with [`crate::CommerceBuilder::rate_import_at`]: shortly after the provider
    /// publishes. A value outside `00:00` to `23:59` refuses the boot.
    fn import_at(&self) -> &'static str;

    /// The latest published rates from the base to each quote currency, with the moment each was
    /// observed. The import fetches them before it opens its transaction, so a slow provider
    /// holds no database connection.
    ///
    /// # Errors
    ///
    /// A [`ProviderError`] when the rates cannot be fetched or read. The import then stores
    /// nothing.
    async fn fetch(&self) -> Result<Vec<ObservedRate>, ProviderError>;
}

/// One rate a provider published: units of `quote` per unit of the provider's base, as observed
/// at `observed_at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObservedRate {
    /// The currency converted to.
    pub quote: Currency,
    /// Units of `quote` per unit of the provider's base.
    pub rate: Rate,
    /// When the provider observed the rate.
    pub observed_at: Timestamp,
}

/// Why a provider could not give its rates.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum ProviderError {
    /// The request to the provider failed: no response, or a status outside `2xx`.
    #[error("the rate provider's request failed: {0}")]
    Request(#[from] client::Error),
    /// The response is empty or not what the provider publishes.
    #[error("the rate provider's response is malformed: {0}")]
    Malformed(String),
    /// Any other failure, for a site's own provider.
    #[error(transparent)]
    Other(Box<dyn std::error::Error + Send + Sync>),
}
