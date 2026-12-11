//! The import of the configured provider's rates (spec `catalog.md` 8.2 and 11): fetching them
//! with [`fetch_provider_rates`], outside any transaction, and storing them with
//! `ImportExchangeRates`, which takes them as its input.
//!
//! The fetch is a separate step so that no database transaction stays open while the provider
//! answers (decided 2026-12-10). [`import_now`], which the daily task and the command
//! `commerce:exchange-rates-import` run, fetches first and then dispatches the import with the
//! result.

use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{Dispatcher, Outcome, Principal};
use oxleaf_money::{Currency, Rate};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{is_valid_rate, store_provider_rates};
use crate::Commerce;
use crate::events::ExchangeRatesImported;
use crate::fx::ObservedRate;
use crate::markets::CommerceSettings;
use crate::messages;
use crate::ops::errors::{self, Problems};
use crate::ops::input::{BoundedVec, WireTime};
use crate::ops::{OpCx, Target, changed};

/// The most rates one import takes.
pub(crate) const MAX_RATES: usize = 500;

/// One rate of an import: units of `quote` per unit of the provider's base, as the provider
/// observed it at `observed_at`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportedRate {
    pub(crate) quote: Currency,
    /// A decimal above zero.
    pub(crate) rate: Rate,
    #[schemars(with = "WireTime")]
    #[serde(deserialize_with = "crate::ops::time::deserialize")]
    pub(crate) observed_at: Timestamp,
}

impl From<ObservedRate> for ImportedRate {
    fn from(observed: ObservedRate) -> Self {
        ImportedRate {
            quote: observed.quote,
            rate: observed.rate,
            observed_at: observed.observed_at,
        }
    }
}

/// The input of `commerce_exchange_rates_import`: the latest rates of the site's rate provider,
/// at most 500, which it stores unpinned with the source `provider:<name>`. They convert from the
/// provider's base. [`fetch_provider_rates`] gives them as the provider publishes them.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportExchangeRates {
    pub(crate) rates: BoundedVec<ImportedRate, MAX_RATES>,
}

/// What `ImportExchangeRates` returns: the provider, its base, the newest moment among the rates
/// and how many rates were stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct ImportedRates {
    /// The provider's name, such as `ecb`.
    pub(crate) provider: &'static str,
    pub(crate) base: Currency,
    /// The newest `observed_at` of the stored rates; none when there were none.
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    pub(crate) observed_at: Option<Timestamp>,
    pub(crate) count: usize,
}

/// Fetches the latest rates of the site's provider, outside any transaction, as the input of
/// `ImportExchangeRates`.
///
/// A failed fetch reports the [`crate::fx::ProviderError`] with [`laravel::report`] (spec 8.2),
/// so nothing is imported and the effective rates stay as they were. Its error is `Unavailable`,
/// which neither the dispatcher nor the framework reports again.
///
/// # Errors
///
/// `Unavailable`, naming the provider, when the fetch fails or the provider publishes more than
/// 500 rates.
pub(crate) async fn fetch_provider_rates(
    settings: &CommerceSettings,
) -> Result<ImportExchangeRates, Error> {
    let provider = settings.rate_provider();
    let failed = || {
        errors::unavailable(format!(
            "The rate provider {} could not give its rates.",
            provider.name()
        ))
    };
    let rates = provider.fetch().await.map_err(|error| {
        laravel::report(error);
        failed()
    })?;
    let rates = rates.into_iter().map(ImportedRate::from).collect();
    let rates = BoundedVec::new(rates).ok_or_else(|| {
        laravel::report(laravel::Error::msg(format!(
            "oxleaf-commerce: the rate provider {} published more than {MAX_RATES} rates",
            provider.name()
        )));
        failed()
    })?;
    Ok(ImportExchangeRates { rates })
}

/// Imports the latest rates of the site's provider now: fetches them with
/// [`fetch_provider_rates`], outside any transaction, then dispatches `ImportExchangeRates` with
/// them as commerce itself (`Principal::extension::<Commerce>()`), so the audit entry's actor is
/// `{ "kind": "extension", "namespace": "commerce" }` and its source `extension`.
///
/// It needs the app's context, which the console commands and the scheduler give.
///
/// # Errors
///
/// The `Unavailable` of [`fetch_provider_rates`], whose cause is already reported, then the errors
/// of the dispatch; `Internal` when the settings or the dispatcher cannot be resolved.
pub(crate) async fn import_now() -> Result<ImportedRates, Error> {
    let settings = crate::reads::settings().await?;
    let dispatcher = laravel::resolve::<Dispatcher>()
        .await
        .map_err(errors::internal)?;
    let import = fetch_provider_rates(&settings).await?;
    dispatcher
        .dispatch(&Principal::extension::<Commerce>(), import)
        .await
}

impl ImportExchangeRates {
    /// Checks every rate against the site's provider.
    ///
    /// # Errors
    ///
    /// `ValidationFailed` with, per rate, `rates.<i>.quote` / `commerce.rate.same_currency` for a
    /// rate that quotes the provider's base, and `rates.<i>.rate` / `commerce.rate.invalid` for a
    /// rate of zero or below.
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "every validate is async, as C-05's actions call it"
    )]
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        let base = cx.settings.rate_provider().base();
        let mut problems = Problems::default();
        for (index, rate) in self.rates.iter().enumerate() {
            if rate.quote == base {
                problems.add(format!("rates.{index}.quote"), messages::RATE_SAME_CURRENCY);
            }
            if !is_valid_rate(rate.rate) {
                problems.add(format!("rates.{index}.rate"), messages::RATE_INVALID);
            }
        }
        problems.finish()
    }

    /// Stores the rates with [`store_provider_rates`]. The audit target is the provider by name,
    /// with no id, and its details the provider and the count:
    /// `{ "provider": "ecb", "count": 29 }`.
    /// Without rates the import changes nothing, so it is then unchanged, with no audit entry.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<ImportedRates>, Error> {
        self.validate(cx).await?;
        let provider = cx.settings.rate_provider();
        let (name, base) = (provider.name(), provider.base());
        let rates: Vec<ObservedRate> = self
            .rates
            .into_inner()
            .into_iter()
            .map(|rate| ObservedRate {
                quote: rate.quote,
                rate: rate.rate,
                observed_at: rate.observed_at,
            })
            .collect();
        let count = store_provider_rates(cx, name, base, &rates).await?;
        let imported = ImportedRates {
            provider: name,
            base,
            observed_at: rates.iter().map(|observed| observed.observed_at).max(),
            count,
        };
        if count == 0 {
            return Ok(Outcome::unchanged(imported));
        }
        let event = ExchangeRatesImported {
            meta: cx.event_meta(),
            provider: name.to_owned(),
            count,
        };
        Ok(changed(
            imported,
            Target::ExchangeRate,
            None,
            name,
            json!({ "provider": name, "count": count }),
            event,
        ))
    }
}
