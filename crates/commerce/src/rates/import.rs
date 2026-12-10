//! The import of the configured provider's rates (spec `catalog.md` 8.2 and 11):
//! `ImportExchangeRates`, and [`run_scheduled`], the daily task that runs it.

use std::sync::Arc;

use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{Actor, ErrorKind, Outcome};
use oxleaf::storage::Storage;
use oxleaf_money::Currency;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::store_provider_rates;
use crate::markets::CommerceSettings;
use crate::ops::errors;
use crate::ops::input::WireTime;
use crate::ops::{OpCx, Target, changed, run_in_transaction};

/// The input of `commerce_exchange_rates_import`: fetches the latest rates of the site's rate
/// provider and stores them, unpinned, with the source `provider:<name>`. It takes no fields.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportExchangeRates {}

/// What `ImportExchangeRates` returns: the provider, its base, the newest moment among the rates
/// it published and how many rates were stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct ImportedRates {
    /// The provider's name, such as `ecb`.
    pub(crate) provider: &'static str,
    pub(crate) base: Currency,
    /// The newest `observed_at` of the stored rates; none when the provider published none.
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    pub(crate) observed_at: Option<Timestamp>,
    pub(crate) count: usize,
}

impl ImportExchangeRates {
    /// The audit code of the import (spec 11).
    pub(crate) const AUDIT_CODE: &str = "commerce.exchange_rates_imported";

    /// Checks nothing: the import has no input.
    ///
    /// # Errors
    ///
    /// None.
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "every validate is async, as C-05's actions call it"
    )]
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        Ok(())
    }

    /// Fetches the rates of the site's provider and stores them with [`store_provider_rates`].
    /// The audit target is the provider by name, with no id, and its details the provider and
    /// the count: `{ "provider": "ecb", "count": 29 }`. A provider that publishes no rate changes
    /// nothing, so the import is then unchanged, with no audit entry.
    ///
    /// A failed fetch writes nothing and reports the [`crate::fx::ProviderError`] with
    /// [`laravel::report`] (spec 8.2), so the effective rates stay as they were. Its error is
    /// `Unavailable` rather than `Internal` on purpose: the dispatcher reports the cause of an
    /// `Internal` error, so the provider's failure is reported exactly once on every entry point.
    ///
    /// # Errors
    ///
    /// `Unavailable`, naming the provider, when the fetch fails; the errors of
    /// [`store_provider_rates`].
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<ImportedRates>, Error> {
        let provider = cx.settings.rate_provider();
        let (name, base) = (provider.name(), provider.base());
        let rates = match provider.fetch().await {
            Ok(rates) => rates,
            Err(error) => {
                laravel::report(error);
                return Err(errors::unavailable(format!(
                    "The rate provider {name} could not give its rates."
                )));
            }
        };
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
        Ok(changed(
            imported,
            Target::ExchangeRate,
            None,
            name,
            json!({ "provider": name, "count": count }),
        ))
    }
}

/// The daily import of the site's rate provider, which the scheduler runs as the task
/// `commerce:exchange-rates-import` (spec 8.2). It runs [`ImportExchangeRates`] through
/// [`run_in_transaction`] as the extension `commerce`, inside the application's scope the
/// scheduler gives it.
///
/// A failed import fails the task, so the scheduler's `on_failure` hooks and
/// `ScheduledTaskFailed` listeners see it. Each failure is still reported once: the operation
/// already reported the provider's error behind its `Unavailable`, this reports any other error
/// as a message, and Oxleaf tells the framework not to report the returned [`oxleaf::Error`]
/// itself. C-05 replaces the body with a dispatch as the extension's principal, whose dispatcher
/// reports an `Internal` error itself; the task keeps returning the error.
///
/// # Errors
///
/// The [`oxleaf::Error`] of the failed import.
pub(crate) async fn run_scheduled(
    storage: Arc<dyn Storage>,
    settings: Arc<CommerceSettings>,
) -> laravel::Result<()> {
    let actor = Actor::Extension {
        namespace: "commerce",
    };
    let imported = run_in_transaction(&*storage, &settings, actor, async |cx| {
        let import = ImportExchangeRates {};
        import.validate(&cx).await?;
        import.execute(&cx).await
    })
    .await;
    if let Err(error) = imported {
        if error.kind != ErrorKind::Unavailable {
            laravel::report(laravel::Error::msg(format!(
                "oxleaf-commerce: the scheduled rate import failed: {error}"
            )));
        }
        return Err(error.into());
    }
    Ok(())
}
