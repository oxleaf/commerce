//! The reads of tax zones and rates: `commerce_tax_zone_list`, `commerce_tax_zone_get` and
//! `commerce_tax_rate_list`.

use laravel::db::{self, col};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::query::Page;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{Destination, TaxPercent};
use serde::{Deserialize, Serialize};

use super::{RATES, ZONES, find_zone, members_of};
use crate::catalog::db_failed;
use crate::models::{TaxRate, TaxZone};
use crate::ops::errors;
use crate::ops::input::{Paging, WireTime, stored_version};

/// A tax zone as the reads and the zone actions return it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct TaxZoneView {
    /// The record key.
    pub(crate) id: Uuid,
    pub(crate) handle: String,
    pub(crate) name: String,
    /// The places the zone covers, by country, then region, the whole country first: `{ "country":
    /// "ES", "region": "ES-CN" }`, with `region` `null` for the whole country.
    pub(crate) members: Vec<Destination>,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) updated_at: Timestamp,
}

/// The view of a stored zone with its members.
///
/// # Errors
///
/// `Internal` when the stored row holds no version.
pub(crate) fn zone_view(zone: TaxZone, members: Vec<Destination>) -> Result<TaxZoneView, Error> {
    Ok(TaxZoneView {
        id: zone.id,
        handle: zone.handle,
        name: zone.name,
        members,
        version: stored_version(zone.version)?,
        created_at: zone.created_at,
        updated_at: zone.updated_at,
    })
}

/// The view of the stored zone `id`, with its members as they are stored now.
///
/// # Errors
///
/// `NotFound` for a zone that does not exist; `Internal` when the database fails.
pub(crate) async fn stored_zone_view(id: Uuid) -> Result<TaxZoneView, Error> {
    let zone = find_zone(id).await?;
    let members = members_of(&[id]).await?.remove(&id).unwrap_or_default();
    zone_view(zone, members)
}

/// A tax rate as the reads and the rate actions return it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct TaxRateView {
    /// The record key.
    pub(crate) id: Uuid,
    /// The zone's id.
    pub(crate) zone: Uuid,
    /// The handle of a tax category.
    pub(crate) category: String,
    /// The percentage, canonical: `"21"`, `"5.5"`.
    pub(crate) rate: TaxPercent,
    /// When the rate starts, inclusive; `null` for always before.
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    pub(crate) starts_at: Option<Timestamp>,
    /// When the rate ends, exclusive; `null` for never.
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    pub(crate) ends_at: Option<Timestamp>,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) updated_at: Timestamp,
}

/// The view of a stored rate.
///
/// # Errors
///
/// `Internal` when the stored row holds no version or no valid rate.
pub(crate) fn rate_view(rate: TaxRate) -> Result<TaxRateView, Error> {
    Ok(TaxRateView {
        id: rate.id,
        zone: rate.zone_id,
        rate: rate.rate.parse().map_err(errors::internal)?,
        category: rate.category,
        starts_at: rate.starts_at,
        ends_at: rate.ends_at,
        version: stored_version(rate.version)?,
        created_at: rate.created_at,
        updated_at: rate.updated_at,
    })
}

/// The input of `commerce_tax_zone_get`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaxZoneGet {
    pub(crate) tax_zone: Uuid,
}

impl TaxZoneGet {
    /// The zone with its members and its `version`.
    ///
    /// # Errors
    ///
    /// `NotFound` for a zone that does not exist; `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<TaxZoneView, Error> {
        stored_zone_view(self.tax_zone).await
    }
}

/// The order of `commerce_tax_zone_list`: by handle (the default), by name, or the most recently
/// changed first. The handle breaks every tie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
pub(crate) enum TaxZoneSort {
    #[default]
    #[serde(rename = "handle")]
    Handle,
    #[serde(rename = "name")]
    Name,
    #[serde(rename = "-updated_at")]
    UpdatedAtDesc,
}

/// The input of `commerce_tax_zone_list`: a page of zones with their members, found by `q`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaxZoneList {
    /// The start of the handle or of the name, case sensitive.
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) sort: TaxZoneSort,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl TaxZoneList {
    /// The page of zones.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a page or page size out of range; `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<Page<TaxZoneView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let total = self.matching().count().await.map_err(db_failed)?;
        let ordered = match self.sort {
            TaxZoneSort::Handle => self.matching(),
            TaxZoneSort::Name => self.matching().order_by(TaxZone::name.asc()),
            TaxZoneSort::UpdatedAtDesc => self.matching().order_by(TaxZone::updated_at.desc()),
        };
        let zones = ordered
            .order_by(TaxZone::handle.asc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        let ids: Vec<Uuid> = zones.iter().map(|zone| zone.id).collect();
        let mut members = members_of(&ids).await?;
        let items = zones
            .into_iter()
            .map(|zone| {
                let of_zone = members.remove(&zone.id).unwrap_or_default();
                zone_view(zone, of_zone)
            })
            .collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }

    /// The zones that match `q`.
    fn matching(&self) -> db::Builder<TaxZone> {
        let mut query = TaxZone::query().use_write_connection();
        if let Some(prefix) = self.q.as_deref().filter(|prefix| !prefix.is_empty()) {
            // Compared by code point on both databases, as `commerce_customer_group_list`'s `q`
            // is: `like` ignores case on Postgres, and `glob` on SQLite reads `*`, `?` and `[` as
            // patterns. Integers bind as `bigint`, and Postgres has no
            // `substr(text, integer, bigint)`.
            let length = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
            query = query.filter(
                db::raw!("substr(handle, 1, cast({length} as integer)) = {prefix}")
                    | db::raw!("substr(name, 1, cast({length} as integer)) = {prefix}"),
            );
        }
        query
    }
}

/// The input of `commerce_tax_rate_list`: a page of rates, filtered by zone, category and the
/// moment they are in effect at, ordered by the zone's handle, the category, then the start, the
/// rate without a start first.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaxRateList {
    /// The zone's id.
    pub(crate) zone: Option<Uuid>,
    /// The handle of a tax category.
    pub(crate) category: Option<String>,
    /// Only the rates in effect at this moment: `starts_at <= at` (or no start) and `at < ends_at`
    /// (or no end).
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) at: Option<Timestamp>,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl TaxRateList {
    /// The page of matching rates.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a page or page size out of range; `Internal` when the database fails or
    /// holds a row no view can show.
    pub(crate) async fn run(self) -> Result<Page<TaxRateView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let total = self.matching().count().await.map_err(db_failed)?;
        let rows: Vec<TaxRate> = self
            .matching()
            .select([
                "r.id",
                "r.zone_id",
                "r.category",
                "r.rate",
                "r.starts_at",
                "r.ends_at",
                "r.version",
                "r.updated_by_kind",
                "r.updated_by_id",
                "r.created_at",
                "r.updated_at",
            ])
            .order_by(col("z.handle"))
            .order_by(col("r.category"))
            // Without a start first on both databases: SQLite sorts nulls first, Postgres last.
            .order_by(db::raw!("case when r.starts_at is null then 0 else 1 end"))
            .order_by(col("r.starts_at"))
            .order_by(col("r.id"))
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        let items = rows.into_iter().map(rate_view).collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }

    /// The rates that match the filters, with their zones as `z`.
    fn matching(&self) -> db::Builder {
        let mut query = db::table(format!("{RATES} as r"))
            .use_write_connection()
            .join(format!("{ZONES} as z"), col("z.id").eq(col("r.zone_id")));
        if let Some(zone) = self.zone {
            query = query.filter(col("r.zone_id").eq(zone));
        }
        if let Some(category) = &self.category {
            query = query.filter(col("r.category").eq(category.as_str()));
        }
        if let Some(at) = self.at {
            query = query.filter(
                (col("r.starts_at").is_null() | col("r.starts_at").le(at))
                    & (col("r.ends_at").is_null() | col("r.ends_at").gt(at)),
            );
        }
        query
    }
}
