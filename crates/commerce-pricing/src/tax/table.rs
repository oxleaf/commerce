//! Tax zones and their rates, and the rate in effect for a destination.

use std::collections::HashMap;

use jiff::Timestamp;

use super::percent::TaxPercent;
use super::place::Destination;

/// Finds the tax rate for a destination, a tax category and a moment.
///
/// [`TaxTable`] is the implementation over the zones of a site; the tax calculation takes
/// any, such as an external tax provider.
pub trait TaxRates {
    /// The rate in effect for `category` at `destination` at `at`, with the zone it comes
    /// from, or `None` when there is none.
    fn rate(&self, destination: &Destination, category: &str, at: Timestamp) -> Option<TaxRate>;
}

/// A tax rate and the zone it comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaxRate {
    /// The rate.
    pub rate: TaxPercent,
    /// The handle of the zone the rate belongs to, such as `de`.
    pub zone: String,
}

/// When a rate is in effect: from `starts_at`, inclusive, up to `ends_at`, exclusive.
/// `None` leaves that side open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RatePeriod {
    /// The first moment the rate is in effect, or `None` for always before `ends_at`.
    pub starts_at: Option<Timestamp>,
    /// The first moment the rate is no longer in effect, or `None` for never.
    pub ends_at: Option<Timestamp>,
}

impl RatePeriod {
    /// A period open on both sides: always in effect.
    pub const OPEN: RatePeriod = RatePeriod {
        starts_at: None,
        ends_at: None,
    };

    /// Whether `at` lies in the period: `starts_at <= at` (or no start) and `at < ends_at`
    /// (or no end).
    #[must_use]
    pub fn contains(&self, at: Timestamp) -> bool {
        self.starts_at.is_none_or(|starts_at| starts_at <= at)
            && self.ends_at.is_none_or(|ends_at| at < ends_at)
    }
}

/// Whether two periods share a moment. A period that ends where the other starts does not
/// overlap it, and a period that ends at or before its start holds no moment, so it
/// overlaps nothing.
///
/// Two rates of one zone and category whose periods overlap are refused, so at most one
/// rate is in effect at a time.
#[must_use]
pub fn periods_overlap(a: &RatePeriod, b: &RatePeriod) -> bool {
    !is_empty(a) && !is_empty(b) && starts_before_end(a, b) && starts_before_end(b, a)
}

/// Whether `period` starts before `other` ends.
fn starts_before_end(period: &RatePeriod, other: &RatePeriod) -> bool {
    match (period.starts_at, other.ends_at) {
        (Some(starts_at), Some(ends_at)) => starts_at < ends_at,
        _ => true,
    }
}

/// Whether `period` holds no moment: it ends at or before it starts.
fn is_empty(period: &RatePeriod) -> bool {
    !starts_before_end(period, period)
}

/// A tax zone: the destinations it covers and its rates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaxZone {
    /// The zone's handle, such as `de`.
    pub handle: String,
    /// The destinations the zone covers: a country without a region covers the country,
    /// one with a region only that region.
    pub members: Vec<Destination>,
    /// The zone's rates, of every category.
    pub rates: Vec<ZoneRate>,
}

/// One rate of a zone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZoneRate {
    /// The tax category the rate applies to, such as `standard`.
    pub category: String,
    /// The rate.
    pub rate: TaxPercent,
    /// When the rate is in effect.
    pub period: RatePeriod,
}

/// The tax zones of a site, which find the rate for a destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaxTable {
    zones: Vec<TaxZone>,
    members: HashMap<Destination, usize>,
}

impl TaxTable {
    /// The table of `zones`.
    ///
    /// A destination belongs to at most one zone, and the rates of one zone and category
    /// do not overlap; stored zones keep both. Should the given zones break either anyway,
    /// the zone given first and, within a zone, the rate given first win.
    pub fn new(zones: impl IntoIterator<Item = TaxZone>) -> TaxTable {
        let zones: Vec<TaxZone> = zones.into_iter().collect();
        let mut members = HashMap::new();
        for (index, zone) in zones.iter().enumerate() {
            for member in &zone.members {
                members.entry(member.clone()).or_insert(index);
            }
        }
        TaxTable { zones, members }
    }

    /// The zone a destination belongs to: a destination with a region is looked up as
    /// (country, region) first, then as (country, no region); one without a region only as
    /// (country, no region). So a region's own zone beats its country's.
    fn zone(&self, destination: &Destination) -> Option<&TaxZone> {
        let index = match destination.region() {
            Some(_) => self.members.get(destination),
            None => None,
        }
        .or_else(|| {
            self.members
                .get(&Destination::in_country(destination.country()))
        })?;
        self.zones.get(*index)
    }
}

impl TaxRates for TaxTable {
    /// The rate of the destination's zone for `category` whose period contains `at`. The
    /// zone decides: a region zone without a rate for the category gives none, without
    /// falling back to the country's zone.
    fn rate(&self, destination: &Destination, category: &str, at: Timestamp) -> Option<TaxRate> {
        let zone = self.zone(destination)?;
        let rate = zone
            .rates
            .iter()
            .find(|rate| rate.category == category && rate.period.contains(at))?;
        Some(TaxRate {
            rate: rate.rate,
            zone: zone.handle.clone(),
        })
    }
}
