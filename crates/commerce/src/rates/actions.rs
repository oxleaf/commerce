//! The exchange-rate writes (spec `catalog.md` 8 and 11): `SetExchangeRate` and
//! `ClearExchangeRate`.

use laravel::db::{self, col};
use laravel::model::create;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf_commerce_pricing::RateSource;
use oxleaf_money::{Currency, Rate};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{ExchangeRateView, is_valid_rate, pair, rate_view};
use crate::catalog::db_failed;
use crate::events::{ExchangeRateCleared, ExchangeRateSet};
use crate::messages;
use crate::models::ExchangeRate;
use crate::ops::errors::{self, Problems};
use crate::ops::input::WireTime;
use crate::ops::time::wire;
use crate::ops::{OpCx, Target, changed};
use crate::prices::canonical;

/// The input of `commerce_exchange_rate_set`: a manual rate for one pair, units of `quote` per
/// unit of `base`. A pinned rate is the pair's effective rate from `observed_at` on until the pair
/// is cleared; an unpinned one competes with the provider rate by `observed_at` (spec 8.1).
/// `observed_at` is the operation's now when it is left out. The rate counts only for its own
/// pair: its inverse is not derived.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetExchangeRate {
    pub(crate) base: Currency,
    pub(crate) quote: Currency,
    /// A decimal above zero.
    pub(crate) rate: Rate,
    #[serde(default)]
    pub(crate) pinned: bool,
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) observed_at: Option<Timestamp>,
}

impl SetExchangeRate {
    /// Checks the pair and the rate.
    ///
    /// # Errors
    ///
    /// `ValidationFailed` with `quote` / `commerce.rate.same_currency` for a pair of one currency
    /// and `rate` / `commerce.rate.invalid` for a rate of zero or below.
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "every validate is async, as C-05's actions call it"
    )]
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        let mut problems = Problems::default();
        if self.quote == self.base {
            problems.add("quote", messages::RATE_SAME_CURRENCY);
        }
        if !is_valid_rate(self.rate) {
            problems.add("rate", messages::RATE_INVALID);
        }
        problems.finish()
    }

    /// Stores the rate as a new manual row.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<ExchangeRateView>, Error> {
        self.validate(cx).await?;
        let row = create!(ExchangeRate {
            base: self.base.code(),
            quote: self.quote.code(),
            rate: canonical(self.rate),
            source: RateSource::Manual.to_string(),
            pinned: self.pinned,
            observed_at: self.observed_at.unwrap_or(cx.now),
            created_at: cx.now,
        })
        .await
        .map_err(db_failed)?;
        let view = rate_view(&row)?;
        let details = json!({
            "rate": view.rate,
            "pinned": view.pinned,
            "observed_at": wire(view.observed_at),
        });
        let (id, label) = (view.id, pair(view.base, view.quote));
        let event = ExchangeRateSet {
            meta: cx.event_meta(),
            base: view.base,
            quote: view.quote,
        };
        Ok(changed(
            view,
            Target::ExchangeRate,
            Some(id),
            label,
            details,
            event,
        ))
    }
}

/// The input of `commerce_exchange_rate_clear`: removes every manual rate of one pair, pinned or
/// not, so the pair returns to the provider's rate, or has none when the provider publishes none.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClearExchangeRate {
    pub(crate) base: Currency,
    pub(crate) quote: Currency,
}

/// What `ClearExchangeRate` returns: the pair and how many manual rates it removed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct ClearedRates {
    /// The pair: `EUR/USD`.
    pub(crate) id: String,
    pub(crate) base: Currency,
    pub(crate) quote: Currency,
    pub(crate) removed: u64,
}

impl ClearExchangeRate {
    /// Checks that the pair has a manual rate.
    ///
    /// # Errors
    ///
    /// `NotFound` with the resource `exchange_rate` and the pair as id when it has none.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        if self.manual_rates().count().await.map_err(db_failed)? == 0 {
            return Err(errors::not_found(
                "exchange_rate",
                pair(self.base, self.quote),
            ));
        }
        Ok(())
    }

    /// Deletes the pair's manual rates.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `NotFound` as well when another write
    /// removed them meanwhile; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<ClearedRates>, Error> {
        self.validate(cx).await?;
        let removed = self.manual_rates().delete().await.map_err(db_failed)?;
        let id = pair(self.base, self.quote);
        if removed == 0 {
            return Err(errors::not_found("exchange_rate", id));
        }
        let cleared = ClearedRates {
            id: id.clone(),
            base: self.base,
            quote: self.quote,
            removed,
        };
        let event = ExchangeRateCleared {
            meta: cx.event_meta(),
            base: self.base,
            quote: self.quote,
        };
        Ok(changed(
            cleared,
            Target::ExchangeRate,
            None,
            id,
            json!({ "removed": removed }),
            event,
        ))
    }

    /// The pair's manual rates.
    fn manual_rates(&self) -> db::Builder {
        db::table("commerce_exchange_rates")
            .use_write_connection()
            .filter(
                col("base").eq(self.base.code())
                    & col("quote").eq(self.quote.code())
                    & col("source").eq(RateSource::Manual.to_string()),
            )
    }
}
