//! The read `commerce_exchange_rate_list` (spec `catalog.md` 12): the effective rate per pair.

use std::collections::BTreeMap;

use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::query::Page;
use oxleaf_commerce_pricing::{RateLookup, RateSet, RateSource};
use oxleaf_money::{Currency, Rate};
use serde::{Deserialize, Serialize};

use super::{configured_provider, pair};
use crate::ops::OpCx;
use crate::ops::input::{Paging, WireTime};
use crate::prices::loader::stored_rates;

/// The order of `commerce_exchange_rate_list`: by pair, base then quote, in code order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
pub(crate) enum ExchangeRateSort {
    #[default]
    #[serde(rename = "pair")]
    Pair,
}

/// The input of `commerce_exchange_rate_list`: the effective rate at `at` (the operation's now when
/// left out) of every pair with a stored rate, leaving out the pairs that have none at `at`. With
/// both `base` and `quote` it is that one pair, so a cross rate through the provider's base can be
/// read too.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExchangeRateList {
    pub(crate) base: Option<Currency>,
    pub(crate) quote: Option<Currency>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) at: Option<Timestamp>,
    /// The start of the pair, `EUR/USD`, case sensitive.
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) sort: ExchangeRateSort,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

/// The effective rate of one pair, as `commerce_exchange_rate_list` returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct EffectiveRateView {
    /// The record key: the pair, `EUR/USD`.
    pub(crate) id: String,
    pub(crate) base: Currency,
    pub(crate) quote: Currency,
    pub(crate) rate: Rate,
    pub(crate) source: RateSource,
    /// For a cross rate, the older of its two legs.
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) observed_at: Timestamp,
    /// Whether a pinned manual rate gives it.
    pub(crate) pinned: bool,
    /// Whether it was more than 96 hours old at `at`.
    pub(crate) stale: bool,
}

impl ExchangeRateList {
    /// The page of effective rates.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a page or page size out of range; `Internal` when the database fails or
    /// holds a rate that cannot be read.
    pub(crate) async fn run(self, cx: &OpCx<'_>) -> Result<Page<EffectiveRateView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        // The only order: the pairs are keyed by their id below.
        let ExchangeRateSort::Pair = self.sort;
        let at = self.at.unwrap_or(cx.now);
        let provider = configured_provider();
        let stored = stored_rates().await?;
        // Keyed by the pair's id, so the pairs come in code order.
        let pairs: BTreeMap<String, (Currency, Currency)> = match (self.base, self.quote) {
            (Some(base), Some(quote)) => [(pair(base, quote), (base, quote))].into(),
            (base, quote) => stored
                .iter()
                .filter(|rate| base.is_none_or(|base| rate.base == base))
                .filter(|rate| quote.is_none_or(|quote| rate.quote == quote))
                .map(|rate| (pair(rate.base, rate.quote), (rate.base, rate.quote)))
                .collect(),
        };
        let prefix = self.q.as_deref().unwrap_or_default();
        let pinned = |base: Currency, quote: Currency| {
            // Only a manual rate is ever stored pinned.
            stored.iter().any(|rate| {
                rate.pinned && rate.base == base && rate.quote == quote && rate.observed_at <= at
            })
        };
        let set = RateSet::new(provider.name, provider.base, stored.iter().cloned());
        let views: Vec<EffectiveRateView> = pairs
            .into_iter()
            .filter(|(id, _)| id.starts_with(prefix))
            .filter_map(|(id, (base, quote))| {
                let effective = set.effective_rate(base, quote, at)?;
                Some(EffectiveRateView {
                    id,
                    base,
                    quote,
                    rate: effective.rate,
                    source: effective.source,
                    observed_at: effective.observed_at,
                    pinned: pinned(base, quote),
                    stale: effective.stale,
                })
            })
            .collect();
        let total = views.len() as u64;
        let items = views
            .into_iter()
            .skip(usize::try_from(paging.offset()).unwrap_or(usize::MAX))
            .take(usize::try_from(paging.limit()).unwrap_or(usize::MAX))
            .collect();
        Ok(paging.page(items, total))
    }
}
