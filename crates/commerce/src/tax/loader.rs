//! The loader that feeds [`oxleaf_commerce_pricing::calculate_tax`]: [`load_tax_table`] reads
//! every zone with its members and rates into a [`TaxTable`], commerce's [`TaxRates`]. It only
//! reads and converts; which rate applies is the pricing crate's rule.
//!
//! [`TaxRates`]: oxleaf_commerce_pricing::TaxRates

use std::collections::BTreeMap;

use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf_commerce_pricing::{RatePeriod, TaxPercent, TaxTable, TaxZone, ZoneRate};

use super::members_of;
use crate::catalog::db_failed;
use crate::models::{TaxRate, TaxZone as StoredZone};
use crate::ops::errors;

/// Every zone with its members and its rates, as a [`TaxTable`]: three queries, however many
/// zones there are. The zones are read by handle and the rates by category and start, so a table
/// built from data that breaks a uniqueness rule anyway still picks the same rate every time.
///
/// # Errors
///
/// `Internal` when the database fails or holds a member that is no destination, or a rate that is
/// no percentage.
pub(crate) async fn load_tax_table() -> Result<TaxTable, Error> {
    let zones: Vec<StoredZone> = StoredZone::query()
        .use_write_connection()
        .order_by(StoredZone::handle.asc())
        .get()
        .await
        .map_err(db_failed)?;
    let ids: Vec<Uuid> = zones.iter().map(|zone| zone.id).collect();
    let mut members = members_of(&ids).await?;
    let rows: Vec<TaxRate> = TaxRate::query()
        .use_write_connection()
        .order_by(TaxRate::category.asc())
        .order_by(TaxRate::starts_at.asc())
        .get()
        .await
        .map_err(db_failed)?;
    let mut rates: BTreeMap<Uuid, Vec<ZoneRate>> = BTreeMap::new();
    for row in rows {
        let rate: TaxPercent = row.rate.parse().map_err(errors::internal)?;
        rates.entry(row.zone_id).or_default().push(ZoneRate {
            category: row.category,
            rate,
            period: RatePeriod {
                starts_at: row.starts_at,
                ends_at: row.ends_at,
            },
        });
    }
    Ok(TaxTable::new(zones.into_iter().map(|zone| TaxZone {
        members: members.remove(&zone.id).unwrap_or_default(),
        rates: rates.remove(&zone.id).unwrap_or_default(),
        handle: zone.handle,
    })))
}
