//! Exchange rates (spec `catalog.md` 8): the writes `SetExchangeRate` and `ClearExchangeRate`
//! ([`actions`]), [`store_provider_rates`] for the import of C-04, and the read
//! `commerce_exchange_rate_list` ([`reads`]).
//!
//! Every rate is a row of `commerce_exchange_rates`: units of `quote` per unit of `base`, with its
//! source (`manual` or `provider:<name>`) and the moment it was observed. Rows are only added and,
//! for manual rates, cleared; the effective rate of a pair is chosen from them by
//! [`oxleaf_commerce_pricing::RateSet`], which `crate::prices::loader::load_rates` builds in
//! insertion order.

pub(crate) mod actions;
pub(crate) mod reads;

use laravel::model::create;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::RateSource;
use oxleaf_money::{Currency, Rate};
use serde::Serialize;

use crate::catalog::db_failed;
use crate::models::ExchangeRate;
use crate::ops::OpCx;
use crate::ops::errors;
use crate::ops::input::WireTime;
use crate::prices::{canonical, stored_currency};

/// The rate provider whose rates are legs of cross rates: its name, as in the source
/// `provider:<name>`, and its base currency.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Provider {
    pub(crate) name: &'static str,
    pub(crate) base: Currency,
}

/// The provider the effective rates are read with. Until C-04 adds `c.rate_provider(..)`, it is
/// always ECB, with base EUR (spec 8.2, TC-CAT-04).
pub(crate) fn configured_provider() -> Provider {
    Provider {
        name: "ecb",
        base: Currency::from_code("EUR").expect("EUR is an ISO 4217 currency"),
    }
}

/// One rate a provider published: units of `quote` per unit of the provider's base, as observed
/// at `observed_at`. C-04's `RateProvider::fetch` returns these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ObservedRate {
    pub(crate) quote: Currency,
    pub(crate) rate: Rate,
    pub(crate) observed_at: Timestamp,
}

/// A stored rate as `SetExchangeRate` returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct ExchangeRateView {
    /// The record key.
    pub(crate) id: Uuid,
    pub(crate) base: Currency,
    pub(crate) quote: Currency,
    /// Units of `quote` per unit of `base`.
    pub(crate) rate: Rate,
    pub(crate) source: RateSource,
    pub(crate) pinned: bool,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) observed_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
}

/// The audit label and record key of a pair: `EUR/USD` (spec 11).
pub(crate) fn pair(base: Currency, quote: Currency) -> String {
    format!("{base}/{quote}")
}

/// Whether `rate` can convert: a decimal above zero (spec 3, rule 4).
pub(crate) fn is_valid_rate(rate: Rate) -> bool {
    rate.value().is_sign_positive() && !rate.value().is_zero()
}

/// The view of a stored rate.
///
/// # Errors
///
/// `Internal` when the row holds a code, rate or source no view can show.
pub(crate) fn rate_view(row: &ExchangeRate) -> Result<ExchangeRateView, Error> {
    Ok(ExchangeRateView {
        id: row.id,
        base: stored_currency(&row.base)?,
        quote: stored_currency(&row.quote)?,
        rate: row.rate.parse().map_err(errors::internal)?,
        source: row.source.parse().map_err(errors::internal)?,
        pinned: row.pinned,
        observed_at: row.observed_at,
        created_at: row.created_at,
    })
}

/// Stores the rates `provider` published from its `base`, unpinned, with the source
/// `provider:<name>` and `created_at` the operation's now, in the order given. C-04's
/// `ImportExchangeRates` calls it inside its `execute`; it writes nothing else and no audit entry.
/// A rate observed at the same moment as a stored one is stored too: the newer row wins
/// (spec 8.1, rule 4).
///
/// Returns how many rates were stored.
///
/// # Errors
///
/// `Internal`, storing nothing, when a rate is not above zero or quotes the base itself: the
/// provider's data is wrong, and the caller's transaction rolls back. `Internal` when the
/// database fails.
pub(crate) async fn store_provider_rates(
    cx: &OpCx<'_>,
    provider: &str,
    base: Currency,
    rates: &[ObservedRate],
) -> Result<usize, Error> {
    if let Some(wrong) = rates
        .iter()
        .find(|observed| observed.quote == base || !is_valid_rate(observed.rate))
    {
        return Err(errors::internal(format!(
            "the provider {provider} gave the rate {} for {}",
            wrong.rate.value(),
            pair(base, wrong.quote)
        )));
    }
    let source = RateSource::Provider(provider.to_owned()).to_string();
    for observed in rates {
        create!(ExchangeRate {
            base: base.code(),
            quote: observed.quote.code(),
            rate: canonical(observed.rate),
            source: source.as_str(),
            pinned: false,
            observed_at: observed.observed_at,
            created_at: cx.now,
        })
        .await
        .map_err(db_failed)?;
    }
    Ok(rates.len())
}
