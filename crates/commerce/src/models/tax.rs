//! Tax zones and their rates.

use laravel::db;
use laravel::model::model;
use laravel::str::Uuid;
use laravel::time::Timestamp;

/// A row of `commerce_tax_zones`: the places that share one set of tax rates.
#[model(table = "commerce_tax_zones")]
pub(crate) struct TaxZone {
    pub(crate) id: Uuid,
    pub(crate) handle: String,
    pub(crate) name: String,
    pub(crate) version: i64,
    /// The kind of actor that last changed the row: `user`, `token`, `system` or `extension`.
    pub(crate) updated_by_kind: String,
    /// The user or token that last changed the row; `None` for the system and an extension.
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

/// A row of `commerce_tax_zone_members`: a country, or a region of it, that belongs to a zone.
/// A (`country`, `region`) pair belongs to at most one zone.
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct TaxZoneMember {
    pub(crate) zone_id: Uuid,
    /// An ISO 3166-1 alpha-2 code in upper case.
    pub(crate) country: String,
    /// An ISO 3166-2 subdivision code of `country`, or `""` for the whole country.
    pub(crate) region: String,
}

/// A row of `commerce_tax_rates`: the percentage a zone charges on a tax category during a
/// period. Of the rates of one zone and category, the periods do not overlap.
#[model(table = "commerce_tax_rates")]
pub(crate) struct TaxRate {
    pub(crate) id: Uuid,
    pub(crate) zone_id: Uuid,
    /// The handle of a tax category.
    pub(crate) category: String,
    /// A canonical decimal string from 0 up to but not including 100, with at most four decimals.
    pub(crate) rate: String,
    /// When the rate starts, inclusive; `None` for always before.
    pub(crate) starts_at: Option<Timestamp>,
    /// When the rate ends, exclusive; `None` for never.
    pub(crate) ends_at: Option<Timestamp>,
    pub(crate) version: i64,
    /// The kind of actor that last changed the row: `user`, `token`, `system` or `extension`.
    pub(crate) updated_by_kind: String,
    /// The user or token that last changed the row; `None` for the system and an extension.
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}
