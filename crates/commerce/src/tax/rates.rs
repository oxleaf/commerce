//! The tax rate writes: `CreateTaxRate`, `UpdateTaxRate` and `DeleteTaxRate`.

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{RatePeriod, TaxPercent, periods_overlap};
use serde::Deserialize;
use serde_json::json;

use super::reads::{TaxRateView, rate_view};
use super::{RATES, find_rate, lock_zone};
use crate::catalog::{db_failed, next_version};
use crate::events::{TaxRateCreated, TaxRateDeleted, TaxRateUpdated};
use crate::messages;
use crate::models::{TaxRate, TaxZone};
use crate::ops::errors::Problems;
use crate::ops::input::{Change, WireTime, check_base, lost_race};
use crate::ops::{OpCx, Target, changed};

/// The input of `commerce_tax_rate_create`: the percentage a zone charges on a tax category from
/// `starts_at` (always before when left out) until `ends_at` (never when left out). Its period may
/// not overlap that of another rate of the zone and category.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateTaxRate {
    /// The zone's id.
    pub(crate) zone: Uuid,
    /// The handle of a configured tax category.
    pub(crate) category: String,
    pub(crate) rate: TaxPercent,
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) starts_at: Option<Timestamp>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) ends_at: Option<Timestamp>,
}

impl CreateTaxRate {
    /// Checks the zone, the category and the period.
    ///
    /// # Errors
    ///
    /// `NotFound` for a zone that does not exist, then `ValidationFailed` with the problems of
    /// [`check_rate`].
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        self.check(cx).await.map(drop)
    }

    /// Stores the rate at version 1.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<TaxRateView>, Error> {
        let zone = self.check(cx).await?;
        let rate = laravel::model::create!(TaxRate {
            zone_id: zone.id,
            category: self.category,
            rate: self.rate.to_string(),
            starts_at: self.starts_at,
            ends_at: self.ends_at,
            version: 1,
            created_at: cx.now,
            updated_at: cx.now,
            updated_by_kind: cx.updated_by_kind().to_owned(),
            updated_by_id: cx.updated_by_id(),
        })
        .await
        .map_err(db_failed)?;
        let view = rate_view(rate)?;
        let event = TaxRateCreated {
            meta: cx.event_meta(),
            tax_rate: view.id,
            tax_zone: zone.id,
        };
        let label = label(&zone, &view.category);
        Ok(changed(
            view.clone(),
            Target::TaxRate,
            Some(view.id),
            label,
            json!({}),
            event,
        ))
    }

    async fn check(&self, cx: &OpCx<'_>) -> Result<TaxZone, Error> {
        let zone = lock_zone(self.zone).await?;
        let mut problems = Problems::default();
        if !is_configured(cx, &self.category) {
            problems.add("category", messages::TAX_RATE_CATEGORY_UNKNOWN);
        }
        let period = RatePeriod {
            starts_at: self.starts_at,
            ends_at: self.ends_at,
        };
        check_period(&mut problems, zone.id, &self.category, &period, None).await?;
        problems.finish()?;
        Ok(zone)
    }
}

/// The input of `commerce_tax_rate_update`: a new percentage and period. A rate's zone and
/// category are fixed once it is created; `null` clears `starts_at` or `ends_at`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateTaxRate {
    pub(crate) tax_rate: Uuid,
    pub(crate) base_version: Version,
    pub(crate) rate: Option<TaxPercent>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    #[schemars(with = "Option<WireTime>")]
    #[serde(deserialize_with = "crate::ops::time::deserialize_change")]
    pub(crate) starts_at: Change<Timestamp>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    #[schemars(with = "Option<WireTime>")]
    #[serde(deserialize_with = "crate::ops::time::deserialize_change")]
    pub(crate) ends_at: Change<Timestamp>,
}

/// A stored rate, its locked zone and the period an update leaves.
struct Updated {
    rate: TaxRate,
    zone: TaxZone,
    period: RatePeriod,
}

impl UpdateTaxRate {
    /// Checks the rate, its version and the period the update leaves.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `ValidationFailed` with the problems of the period.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Writes the percentage and the times that differ from the stored ones, at the next version.
    /// Nothing changes when all are as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<TaxRateView>, Error> {
        let Updated { rate, zone, period } = self.check().await?;
        let id = rate.id;
        let row = || db::table(RATES).filter(col("id").eq(id) & col("version").eq(rate.version));
        let mut changes = Vec::new();
        if let Some(percent) = self
            .rate
            .map(|percent| percent.to_string())
            .filter(|percent| *percent != rate.rate)
        {
            changes.push("rate");
            row()
                .update(values! { rate: percent.as_str() })
                .await
                .map_err(db_failed)?;
        }
        if period.starts_at != rate.starts_at {
            changes.push("starts_at");
            row()
                .update(values! { starts_at: period.starts_at })
                .await
                .map_err(db_failed)?;
        }
        if period.ends_at != rate.ends_at {
            changes.push("ends_at");
            row()
                .update(values! { ends_at: period.ends_at })
                .await
                .map_err(db_failed)?;
        }
        if changes.is_empty() {
            return Ok(Outcome::unchanged(rate_view(rate)?));
        }
        let written = row()
            .update(values! { version: next_version(rate.version)?, updated_at: cx.now, updated_by_kind: cx.updated_by_kind(), updated_by_id: cx.updated_by_id() })
            .await
            .map_err(db_failed)?;
        if written == 0 {
            return Err(lost_race(RATES, "tax_rate", id, self.base_version).await);
        }
        let view = rate_view(find_rate(id).await?)?;
        let event = TaxRateUpdated {
            meta: cx.event_meta(),
            tax_rate: id,
            tax_zone: zone.id,
        };
        let label = label(&zone, &view.category);
        Ok(changed(
            view,
            Target::TaxRate,
            Some(id),
            label,
            json!({ "changed": changes }),
            event,
        ))
    }

    async fn check(&self) -> Result<Updated, Error> {
        let rate = find_rate(self.tax_rate).await?;
        let zone = lock_zone(rate.zone_id).await?;
        // Read again under the zone's lock, so that the version checked is the one written over.
        let rate = find_rate(rate.id).await?;
        check_base("tax_rate", self.base_version, &rate)?;
        let period = RatePeriod {
            starts_at: updated_time(self.starts_at, rate.starts_at),
            ends_at: updated_time(self.ends_at, rate.ends_at),
        };
        let mut problems = Problems::default();
        check_period(
            &mut problems,
            zone.id,
            &rate.category,
            &period,
            Some(rate.id),
        )
        .await?;
        problems.finish()?;
        Ok(Updated { rate, zone, period })
    }
}

/// The input of `commerce_tax_rate_delete`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteTaxRate {
    pub(crate) tax_rate: Uuid,
    pub(crate) base_version: Version,
}

impl DeleteTaxRate {
    /// Checks the rate and its version.
    ///
    /// # Errors
    ///
    /// `NotFound`, then `StaleVersion`.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Deletes the rate.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<TaxRateView>, Error> {
        let (rate, zone) = self.check().await?;
        let id = rate.id;
        let deleted = db::table(RATES)
            .filter(col("id").eq(id) & col("version").eq(rate.version))
            .delete()
            .await
            .map_err(db_failed)?;
        if deleted == 0 {
            return Err(lost_race(RATES, "tax_rate", id, self.base_version).await);
        }
        let view = rate_view(rate)?;
        let event = TaxRateDeleted {
            meta: cx.event_meta(),
            tax_rate: id,
            tax_zone: zone.id,
        };
        let label = label(&zone, &view.category);
        Ok(changed(
            view,
            Target::TaxRate,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }

    async fn check(&self) -> Result<(TaxRate, TaxZone), Error> {
        let rate = find_rate(self.tax_rate).await?;
        let zone = lock_zone(rate.zone_id).await?;
        let rate = find_rate(rate.id).await?;
        check_base("tax_rate", self.base_version, &rate)?;
        Ok((rate, zone))
    }
}

/// Checks the period of a rate of the zone `zone` and the category `category`, `except` the rate
/// itself on an update: `ends_at` after `starts_at` (`ends_at` /
/// `commerce.taxRate.endsBeforeStart`), and no other rate of the zone and category in effect
/// during it (`starts_at` / `commerce.taxRate.overlaps`). The caller holds the zone's lock, so no
/// rate of the zone is added or changed meanwhile.
async fn check_period(
    problems: &mut Problems,
    zone: Uuid,
    category: &str,
    period: &RatePeriod,
    except: Option<Uuid>,
) -> Result<(), Error> {
    if let (Some(starts_at), Some(ends_at)) = (period.starts_at, period.ends_at)
        && ends_at <= starts_at
    {
        problems.add("ends_at", messages::TAX_RATE_ENDS_BEFORE_START);
        return Ok(());
    }
    let mut others = TaxRate::query()
        .use_write_connection()
        .filter(TaxRate::zone_id.eq(zone) & TaxRate::category.eq(category));
    if let Some(except) = except {
        others = others.filter(TaxRate::id.ne(except));
    }
    let others = others.get().await.map_err(db_failed)?;
    let overlaps = others.iter().any(|other| {
        let other = RatePeriod {
            starts_at: other.starts_at,
            ends_at: other.ends_at,
        };
        periods_overlap(period, &other)
    });
    if overlaps {
        problems.add("starts_at", messages::TAX_RATE_OVERLAPS);
    }
    Ok(())
}

/// Whether `category` is a tax category of the configuration.
fn is_configured(cx: &OpCx<'_>, category: &str) -> bool {
    cx.settings
        .tax_categories()
        .iter()
        .any(|configured| configured.handle == category)
}

/// The time an update leaves: the stored one when the field is left out.
fn updated_time(change: Change<Timestamp>, stored: Option<Timestamp>) -> Option<Timestamp> {
    match change {
        Change::Keep => stored,
        Change::Set(time) => time,
    }
}

/// The audit label of a rate: its zone's handle and its category, `nl/standard`.
fn label(zone: &TaxZone, category: &str) -> String {
    format!("{}/{category}", zone.handle)
}
