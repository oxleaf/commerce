//! Shipping: the methods of a market that price a shipment, their reads, and the snapshots the
//! quote reads them as.
//!
//! The writes `CreateShippingMethod`, `UpdateShippingMethod` and `DeleteShippingMethod`
//! ([`methods`]) follow the tax zone writes: each checks its input in `validate` and again in
//! `execute`, inside the same transaction, and an update or delete first locks the method's row and
//! writes only when the stored `version` still is the input's `base_version`. A method's
//! countries, rates and free-from amounts are rows of their own, each set replaced as a whole.
//!
//! The read `commerce_shipping_quote` ([`quote`]) prices the lines of a shipment, sums their
//! goods total and weight, and leaves what each method costs to the pricing crate's
//! [`oxleaf_commerce_pricing::quote_shipping`]; [`loader`] reads a market's methods as its
//! snapshots, each named for the quote's locale.

pub(crate) mod loader;
pub(crate) mod methods;
pub(crate) mod quote;
pub(crate) mod reads;

use std::collections::BTreeMap;

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf_commerce_pricing::{Country, WeightTier};
use oxleaf_money::Currency;

use crate::catalog::db_failed;
use crate::models::{ShippingFreeFrom, ShippingMethod, ShippingMethodCountry, ShippingRate};
use crate::ops::errors;
use crate::prices::stored_currency;

/// The table of shipping methods.
const METHODS: &str = "commerce_shipping_methods";
/// The table of the countries a method serves.
const COUNTRIES: &str = "commerce_shipping_method_countries";
/// The table of a method's weight tiers.
const RATES: &str = "commerce_shipping_rates";
/// The table of a method's free-from amounts.
const FREE_FROM: &str = "commerce_shipping_free_from";

/// The rows of a method beside its own: the countries it serves, by code (none for every country
/// of its market), its weight tiers per currency, lightest first, and its free-from amount per
/// currency.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct MethodRows {
    pub(crate) countries: Vec<Country>,
    pub(crate) rates: BTreeMap<Currency, Vec<WeightTier>>,
    pub(crate) free_from: BTreeMap<Currency, i64>,
}

/// The method `id`, read from the write connection.
///
/// # Errors
///
/// `NotFound` for a method that does not exist.
pub(crate) async fn find_method(id: Uuid) -> Result<ShippingMethod, Error> {
    ShippingMethod::query()
        .use_write_connection()
        .filter(ShippingMethod::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("shipping_method", id))
}

/// The method `id`, with its row locked until the transaction ends, so that the writes of one
/// method run one after the other. SQLite, which has no row locks, runs one writer at a time
/// anyway.
///
/// # Errors
///
/// `NotFound` for a method that does not exist.
pub(crate) async fn lock_method(id: Uuid) -> Result<ShippingMethod, Error> {
    ShippingMethod::query()
        .lock_for_update()
        .filter(ShippingMethod::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("shipping_method", id))
}

/// Whether a method other than `except` has the handle `handle`.
pub(crate) async fn handle_taken(handle: &str, except: Option<Uuid>) -> Result<bool, Error> {
    let holder: Option<ShippingMethod> = ShippingMethod::query()
        .use_write_connection()
        .filter(ShippingMethod::handle.eq(handle))
        .first()
        .await
        .map_err(db_failed)?;
    Ok(holder.is_some_and(|holder| Some(holder.id) != except))
}

/// The countries, rates and free-from amounts of the methods `methods`: three queries, however
/// many methods there are. A method without any such rows has none in the map.
///
/// # Errors
///
/// `Internal` when the database fails or holds a code that is no country or currency.
pub(crate) async fn rows_of(methods: &[Uuid]) -> Result<BTreeMap<Uuid, MethodRows>, Error> {
    let mut rows: BTreeMap<Uuid, MethodRows> = BTreeMap::new();
    let countries: Vec<ShippingMethodCountry> = db::table(COUNTRIES)
        .use_write_connection()
        .select(["method_id", "country"])
        .filter(col("method_id").is_in(methods))
        .order_by(col("country"))
        .get()
        .await
        .map_err(db_failed)?;
    for row in countries {
        let country: Country = row.country.parse().map_err(errors::internal)?;
        rows.entry(row.method_id)
            .or_default()
            .countries
            .push(country);
    }
    let rates: Vec<ShippingRate> = db::table(RATES)
        .use_write_connection()
        .select(["method_id", "currency", "min_weight_g", "amount"])
        .filter(col("method_id").is_in(methods))
        .order_by(col("min_weight_g"))
        .get()
        .await
        .map_err(db_failed)?;
    for row in rates {
        let currency = stored_currency(&row.currency)?;
        rows.entry(row.method_id)
            .or_default()
            .rates
            .entry(currency)
            .or_default()
            .push(WeightTier {
                min_weight_g: row.min_weight_g,
                amount: row.amount,
            });
    }
    let free_from: Vec<ShippingFreeFrom> = db::table(FREE_FROM)
        .use_write_connection()
        .select(["method_id", "currency", "amount"])
        .filter(col("method_id").is_in(methods))
        .get()
        .await
        .map_err(db_failed)?;
    for row in free_from {
        let currency = stored_currency(&row.currency)?;
        rows.entry(row.method_id)
            .or_default()
            .free_from
            .insert(currency, row.amount);
    }
    Ok(rows)
}

/// Stores `countries` as the countries of the method `id`, in place of the stored ones.
///
/// # Errors
///
/// `Internal` when the database fails.
pub(crate) async fn write_countries(id: Uuid, countries: &[Country]) -> Result<(), Error> {
    clear(COUNTRIES, id).await?;
    for country in countries {
        db::table(COUNTRIES)
            .insert(values! { method_id: id, country: country.as_str() })
            .await
            .map_err(db_failed)?;
    }
    Ok(())
}

/// Stores `rates` as the weight tiers of the method `id`, in place of the stored ones.
///
/// # Errors
///
/// `Internal` when the database fails.
pub(crate) async fn write_rates(
    id: Uuid,
    rates: &BTreeMap<Currency, Vec<WeightTier>>,
) -> Result<(), Error> {
    clear(RATES, id).await?;
    for (currency, tiers) in rates {
        for tier in tiers {
            db::table(RATES)
                .insert(values! {
                    method_id: id,
                    currency: currency.code(),
                    min_weight_g: tier.min_weight_g,
                    amount: tier.amount,
                })
                .await
                .map_err(db_failed)?;
        }
    }
    Ok(())
}

/// Stores `free_from` as the free-from amounts of the method `id`, in place of the stored ones.
///
/// # Errors
///
/// `Internal` when the database fails.
pub(crate) async fn write_free_from(
    id: Uuid,
    free_from: &BTreeMap<Currency, i64>,
) -> Result<(), Error> {
    clear(FREE_FROM, id).await?;
    for (currency, amount) in free_from {
        db::table(FREE_FROM)
            .insert(values! { method_id: id, currency: currency.code(), amount: *amount })
            .await
            .map_err(db_failed)?;
    }
    Ok(())
}

/// Deletes the rows of the method `id` in `table`.
async fn clear(table: &str, id: Uuid) -> Result<(), Error> {
    db::table(table)
        .filter(col("method_id").eq(id))
        .delete()
        .await
        .map(drop)
        .map_err(db_failed)
}

/// `tiers` lightest first, as the views list them and as they are compared.
pub(crate) fn sorted_tiers(
    mut rates: BTreeMap<Currency, Vec<WeightTier>>,
) -> BTreeMap<Currency, Vec<WeightTier>> {
    for tiers in rates.values_mut() {
        tiers.sort_by_key(|tier| tier.min_weight_g);
    }
    rates
}

/// `countries` by code, as the views list them and as they are compared.
pub(crate) fn sorted_countries(mut countries: Vec<Country>) -> Vec<Country> {
    countries.sort();
    countries
}
