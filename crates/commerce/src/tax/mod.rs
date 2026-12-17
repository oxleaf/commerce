//! Tax: the categories a site configures, which a variant's tax category and a rate name, the
//! zones with their members and rates, and their reads.
//!
//! The writes `CreateTaxZone`, `UpdateTaxZone`, `DeleteTaxZone` ([`zones`]), `CreateTaxRate`,
//! `UpdateTaxRate` and `DeleteTaxRate` ([`rates`]) follow the customer group writes: each checks
//! its input in `validate` and again in `execute`, inside the same transaction, and an update or
//! delete writes only when the stored `version` still is the input's `base_version`. A write that
//! changes a zone's members or rates first locks the zone's row, so the writes of one zone run one
//! after the other and two rates of one zone and category cannot overlap through a race.
//!
//! The calculation itself is the pricing crate's [`oxleaf_commerce_pricing::calculate_tax`]; the
//! read `commerce_tax_calculate` ([`calculate`]) feeds it the lines' resolved prices and the zones
//! that [`loader`] reads.

pub(crate) mod calculate;
mod categories;
pub(crate) mod loader;
pub(crate) mod rates;
pub(crate) mod reads;
pub(crate) mod zones;

use std::collections::BTreeMap;

use laravel::db::{self, col};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf_commerce_pricing::{Country, Destination, Region};

pub(crate) use categories::{TaxCategory, TaxCategoryList, TaxCategoryListView};

use crate::catalog::db_failed;
use crate::models::{TaxRate, TaxZone, TaxZoneMember};
use crate::ops::errors;

/// The table of tax zones.
const ZONES: &str = "commerce_tax_zones";
/// The table of zone members.
const MEMBERS: &str = "commerce_tax_zone_members";
/// The table of tax rates.
const RATES: &str = "commerce_tax_rates";

/// The zone `id`, read from the write connection.
///
/// # Errors
///
/// `NotFound` for a zone that does not exist.
pub(crate) async fn find_zone(id: Uuid) -> Result<TaxZone, Error> {
    TaxZone::query()
        .use_write_connection()
        .filter(TaxZone::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("tax_zone", id))
}

/// The zone `id`, with its row locked until the transaction ends, so that the writes of one zone's
/// members and rates run one after the other. SQLite, which has no row locks, runs one writer at a
/// time anyway.
///
/// # Errors
///
/// `NotFound` for a zone that does not exist.
pub(crate) async fn lock_zone(id: Uuid) -> Result<TaxZone, Error> {
    TaxZone::query()
        .lock_for_update()
        .filter(TaxZone::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("tax_zone", id))
}

/// The rate `id`, read from the write connection.
///
/// # Errors
///
/// `NotFound` for a rate that does not exist.
pub(crate) async fn find_rate(id: Uuid) -> Result<TaxRate, Error> {
    TaxRate::query()
        .use_write_connection()
        .filter(TaxRate::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("tax_rate", id))
}

/// Whether a zone other than `except` has the handle `handle`.
pub(crate) async fn handle_taken(handle: &str, except: Option<Uuid>) -> Result<bool, Error> {
    let holder: Option<TaxZone> = TaxZone::query()
        .use_write_connection()
        .filter(TaxZone::handle.eq(handle))
        .first()
        .await
        .map_err(db_failed)?;
    Ok(holder.is_some_and(|holder| Some(holder.id) != except))
}

/// A member as it is stored: its country, and its region or `""` for the whole country.
pub(crate) fn stored_member(member: &Destination) -> (String, String) {
    (
        member.country().as_str().to_owned(),
        member
            .region()
            .map(Region::as_str)
            .unwrap_or_default()
            .to_owned(),
    )
}

/// The members of the zones `zones`, each zone's by country, then region, the whole country first.
///
/// # Errors
///
/// `Internal` when the database fails or holds a member that is no destination.
pub(crate) async fn members_of(zones: &[Uuid]) -> Result<BTreeMap<Uuid, Vec<Destination>>, Error> {
    let rows: Vec<TaxZoneMember> = db::table(MEMBERS)
        .use_write_connection()
        .select(["zone_id", "country", "region"])
        .filter(col("zone_id").is_in(zones))
        .order_by(col("country"))
        .order_by(col("region"))
        .get()
        .await
        .map_err(db_failed)?;
    let mut members: BTreeMap<Uuid, Vec<Destination>> = BTreeMap::new();
    for row in rows {
        let destination = stored_destination(&row.country, &row.region)?;
        members.entry(row.zone_id).or_default().push(destination);
    }
    Ok(members)
}

/// The destination of a stored member.
///
/// # Errors
///
/// `Internal` when the stored codes are no country, or no region of it.
fn stored_destination(country: &str, region: &str) -> Result<Destination, Error> {
    let country: Country = country.parse().map_err(errors::internal)?;
    let region = match region {
        "" => None,
        code => Some(code.parse::<Region>().map_err(errors::internal)?),
    };
    Destination::new(country, region).map_err(errors::internal)
}
