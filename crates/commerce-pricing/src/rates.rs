//! Exchange rates and the effective rate of a currency pair (spec `catalog.md` 8.1).

use jiff::{SignedDuration, Timestamp};
use oxleaf_money::{Currency, Decimal, Rate};

use crate::wire::WireTime;

/// Where an exchange rate comes from. Its wire form is `"manual"` or
/// `"provider:<name>"`, such as `"provider:ecb"`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RateSource {
    /// Entered by hand.
    Manual,
    /// Imported from the named provider, such as `ecb`.
    Provider(String),
}

/// One stored exchange rate (`commerce_exchange_rates`): units of `quote` per unit of
/// `base`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExchangeRate {
    /// The currency converted from.
    pub base: Currency,
    /// The currency converted to.
    pub quote: Currency,
    /// Units of `quote` per unit of `base`.
    pub rate: Rate,
    /// Where the rate comes from.
    pub source: RateSource,
    /// Whether a manual rate holds until it is cleared. Always false for a provider rate.
    pub pinned: bool,
    /// The rate's own date or time.
    pub observed_at: Timestamp,
}

/// The rate that converts one currency into another at a moment, with where it came
/// from.
#[derive(
    Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
pub struct EffectiveRate {
    /// Units of the quote currency per unit of the base currency.
    pub rate: Rate,
    /// Where the rate comes from.
    pub source: RateSource,
    /// The rate's own date or time; for a cross rate, the older of its two legs.
    #[serde(serialize_with = "crate::wire::serialize_time")]
    #[schemars(with = "WireTime")]
    pub observed_at: Timestamp,
    /// Whether the rate was more than 96 hours old at the moment asked for. A stale rate
    /// is still used.
    pub stale: bool,
}

/// Finds the effective rate of a currency pair at a moment.
///
/// [`RateSet`] is the implementation over stored rates; `resolve_price` takes any.
pub trait RateLookup {
    /// The effective rate that converts `base` into `quote` at `at`, or `None` when the
    /// pair has none.
    fn effective_rate(
        &self,
        base: Currency,
        quote: Currency,
        at: Timestamp,
    ) -> Option<EffectiveRate>;
}

/// The stored exchange rates of a site and the provider whose base derives cross rates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateSet {
    provider: String,
    provider_base: Currency,
    rates: Vec<ExchangeRate>,
}

impl RateSet {
    /// The rates in `rates`, with `provider` (such as `ecb`) the configured provider and
    /// `provider_base` its base currency. Provider rates of another provider are left
    /// out of every effective rate.
    ///
    /// `rates` must come in insertion order, oldest first: among rates of equal
    /// `observed_at` (two imports of the same ECB date, two manual rates of one day) the
    /// one given last wins. The tiebreak never depends on an identifier (core
    /// `architecture.md`, Time).
    pub fn new(
        provider: impl Into<String>,
        provider_base: Currency,
        rates: impl IntoIterator<Item = ExchangeRate>,
    ) -> RateSet {
        RateSet {
            provider: provider.into(),
            provider_base,
            rates: rates.into_iter().collect(),
        }
    }
}

impl RateLookup for RateSet {
    /// The effective rate of spec `catalog.md` 8.1: a pinned manual rate for the pair;
    /// otherwise the newer of the newest unpinned manual rate for the pair and the
    /// provider rate, a manual rate winning a tie. Only rates observed at or before `at`
    /// count. The provider rate of a cross pair is `rate(P→quote) / rate(P→base)` through
    /// the provider base P, observed at the older of its legs.
    fn effective_rate(
        &self,
        base: Currency,
        quote: Currency,
        at: Timestamp,
    ) -> Option<EffectiveRate> {
        let manual = self.rates.iter().filter(|rate| {
            rate.source == RateSource::Manual
                && rate.base == base
                && rate.quote == quote
                && rate.observed_at <= at
        });
        let pinned = newest(manual.clone().filter(|rate| rate.pinned));
        let unpinned = newest(manual.filter(|rate| !rate.pinned));

        let (rate, source, observed_at) =
            match (pinned, unpinned, self.provider_rate(base, quote, at)) {
                (Some(pinned), _, _) => (pinned.rate, RateSource::Manual, pinned.observed_at),
                (None, Some(manual), Some((rate, observed_at)))
                    if observed_at > manual.observed_at =>
                {
                    (rate, self.source(), observed_at)
                }
                (None, Some(manual), _) => (manual.rate, RateSource::Manual, manual.observed_at),
                (None, None, Some((rate, observed_at))) => (rate, self.source(), observed_at),
                (None, None, None) => return None,
            };

        Some(EffectiveRate {
            rate,
            source,
            observed_at,
            stale: at.duration_since(observed_at) > STALE_AFTER,
        })
    }
}

/// How old a rate may be at the moment asked for before it is marked stale (spec
/// `catalog.md` 8.1, TC-CAT-03).
const STALE_AFTER: SignedDuration = SignedDuration::from_hours(96);

impl RateSet {
    /// The provider rate for the pair at `at`, through the provider base, with the
    /// observation of its older leg.
    fn provider_rate(
        &self,
        base: Currency,
        quote: Currency,
        at: Timestamp,
    ) -> Option<(Rate, Timestamp)> {
        let from = self.leg(base, at)?;
        let to = self.leg(quote, at)?;
        let rate = to.0.value().checked_div(from.0.value())?;
        let observed_at = match (from.1, to.1) {
            (Some(from), Some(to)) => from.min(to),
            (Some(observed_at), None) | (None, Some(observed_at)) => observed_at,
            (None, None) => return None,
        };
        Some((Rate::new(rate), observed_at))
    }

    /// The newest provider rate from the provider base to `currency` at `at`; the base
    /// itself is 1, without an observation.
    fn leg(&self, currency: Currency, at: Timestamp) -> Option<(Rate, Option<Timestamp>)> {
        if currency == self.provider_base {
            return Some((Rate::new(Decimal::ONE), None));
        }
        let rate = newest(self.rates.iter().filter(|rate| {
            matches!(&rate.source, RateSource::Provider(name) if *name == self.provider)
                && rate.base == self.provider_base
                && rate.quote == currency
                && rate.observed_at <= at
        }))?;
        Some((rate.rate, Some(rate.observed_at)))
    }

    fn source(&self) -> RateSource {
        RateSource::Provider(self.provider.clone())
    }
}

/// The rate with the latest observation; of several that tie, the last given
/// (`max_by_key` keeps the last maximum).
fn newest<'a>(rates: impl Iterator<Item = &'a ExchangeRate>) -> Option<&'a ExchangeRate> {
    rates.max_by_key(|rate| rate.observed_at)
}

impl std::fmt::Display for RateSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RateSource::Manual => f.write_str("manual"),
            RateSource::Provider(name) => write!(f, "provider:{name}"),
        }
    }
}

impl std::str::FromStr for RateSource {
    type Err = String;

    fn from_str(text: &str) -> Result<RateSource, String> {
        match text.strip_prefix("provider:") {
            Some(name) if !name.is_empty() => Ok(RateSource::Provider(name.to_string())),
            _ if text == "manual" => Ok(RateSource::Manual),
            _ => Err(format!("unknown rate source: {text:?}")),
        }
    }
}

impl serde::Serialize for RateSource {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for RateSource {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<RateSource, D::Error> {
        let text = <std::borrow::Cow<'de, str>>::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for RateSource {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "RateSource".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^(manual|provider:.+)$",
            "description": "Where a rate comes from: \"manual\" or \"provider:<name>\"."
        })
    }
}
