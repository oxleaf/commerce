//! The reads of shipping methods: `commerce_shipping_method_list` and
//! `commerce_shipping_method_get`.

use std::collections::BTreeMap;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::query::Page;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{Country, WeightTier};
use oxleaf_money::Currency;
use serde::{Deserialize, Serialize};

use super::{MethodRows, find_method, rows_of};
use crate::catalog::db_failed;
use crate::models::{ShippingMethod, ShippingMethodStatus, ShippingNames};
use crate::ops::input::{Paging, WireTime, stored_version};

/// A shipping method as the reads and the method actions return it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct ShippingMethodView {
    /// The record key.
    pub(crate) id: Uuid,
    pub(crate) handle: String,
    /// The handle of the market the method belongs to.
    pub(crate) market: String,
    /// The name by locale, in the order it was stored: `{ "en": "Pick up in store", "nl":
    /// "Afhalen in de winkel" }`. A quote shows the site's locale, else the first one.
    pub(crate) names: ShippingNames,
    /// The carrier's name; `null` for none.
    pub(crate) carrier: Option<String>,
    pub(crate) status: ShippingMethodStatus,
    /// Methods are listed by `position`, then `handle`.
    pub(crate) position: i32,
    /// Whether the amounts include tax.
    pub(crate) prices_include_tax: bool,
    /// The heaviest shipment in grams; `null` for no maximum.
    pub(crate) max_weight_g: Option<i64>,
    /// The countries the method serves, by code; `[]` for every country of its market.
    pub(crate) countries: Vec<Country>,
    /// The weight tiers per currency, lightest first: `{ "EUR": [{ "min_weight_g": 0, "amount":
    /// 495 }] }`.
    pub(crate) rates: BTreeMap<Currency, Vec<WeightTier>>,
    /// Per currency, the goods total from which a shipment costs nothing: `{ "EUR": 10000 }`.
    pub(crate) free_from: BTreeMap<Currency, i64>,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) updated_at: Timestamp,
}

/// The view of a stored method with its countries, rates and free-from amounts.
///
/// # Errors
///
/// `Internal` when the stored row holds no version.
pub(crate) fn method_view(
    method: ShippingMethod,
    rows: MethodRows,
) -> Result<ShippingMethodView, Error> {
    Ok(ShippingMethodView {
        id: method.id,
        handle: method.handle,
        market: method.market,
        names: method.names,
        carrier: method.carrier,
        status: method.status,
        position: method.position,
        prices_include_tax: method.prices_include_tax,
        max_weight_g: method.max_weight_g,
        countries: rows.countries,
        rates: rows.rates,
        free_from: rows.free_from,
        version: stored_version(method.version)?,
        created_at: method.created_at,
        updated_at: method.updated_at,
    })
}

/// The view of the stored method `id`, with its rows as they are stored now.
///
/// # Errors
///
/// `NotFound` for a method that does not exist; `Internal` when the database fails.
pub(crate) async fn stored_method_view(id: Uuid) -> Result<ShippingMethodView, Error> {
    let method = find_method(id).await?;
    let rows = rows_of(&[id]).await?.remove(&id).unwrap_or_default();
    method_view(method, rows)
}

/// The input of `commerce_shipping_method_get`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShippingMethodGet {
    pub(crate) shipping_method: Uuid,
}

impl ShippingMethodGet {
    /// The method with its countries, rates, free-from amounts and `version`.
    ///
    /// # Errors
    ///
    /// `NotFound` for a method that does not exist; `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<ShippingMethodView, Error> {
        stored_method_view(self.shipping_method).await
    }
}

/// The order of `commerce_shipping_method_list`: by position (the default), by handle, or the most
/// recently changed first. The handle breaks every tie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
pub(crate) enum ShippingMethodSort {
    #[default]
    #[serde(rename = "position")]
    Position,
    #[serde(rename = "handle")]
    Handle,
    #[serde(rename = "-updated_at")]
    UpdatedAtDesc,
}

/// The input of `commerce_shipping_method_list`: a page of methods in the order of `sort`,
/// filtered by market and found by `q`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShippingMethodList {
    /// The handle of a market.
    pub(crate) market: Option<String>,
    /// The start of the handle or of any name, case sensitive.
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) sort: ShippingMethodSort,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl ShippingMethodList {
    /// The page of matching methods.
    ///
    /// The methods are filtered, ordered and paged in memory: a shop has a handful, and a name is
    /// a value of the `names` object, which neither database compares the same way.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a page or page size out of range; `Internal` when the database fails or
    /// holds a row no view can show.
    pub(crate) async fn run(self) -> Result<Page<ShippingMethodView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let mut methods: Vec<ShippingMethod> = ShippingMethod::query()
            .use_write_connection()
            .get()
            .await
            .map_err(db_failed)?;
        methods.retain(|method| self.matches(method));
        match self.sort {
            ShippingMethodSort::Position => {
                methods.sort_by(|a, b| (a.position, &a.handle).cmp(&(b.position, &b.handle)));
            }
            ShippingMethodSort::Handle => methods.sort_by(|a, b| a.handle.cmp(&b.handle)),
            ShippingMethodSort::UpdatedAtDesc => methods.sort_by(|a, b| {
                b.updated_at
                    .cmp(&a.updated_at)
                    .then_with(|| a.handle.cmp(&b.handle))
            }),
        }
        let total = u64::try_from(methods.len()).unwrap_or(u64::MAX);
        let page: Vec<ShippingMethod> = methods
            .into_iter()
            .skip(usize::try_from(paging.offset()).unwrap_or(usize::MAX))
            .take(usize::try_from(paging.limit()).unwrap_or(usize::MAX))
            .collect();
        let ids: Vec<Uuid> = page.iter().map(|method| method.id).collect();
        let mut rows = rows_of(&ids).await?;
        let items = page
            .into_iter()
            .map(|method| {
                let of_method = rows.remove(&method.id).unwrap_or_default();
                method_view(method, of_method)
            })
            .collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }

    /// Whether `method` is of the filter's market and its handle or a name starts with `q`,
    /// compared by code point.
    fn matches(&self, method: &ShippingMethod) -> bool {
        if self
            .market
            .as_deref()
            .is_some_and(|market| market != method.market)
        {
            return false;
        }
        match self.q.as_deref().filter(|prefix| !prefix.is_empty()) {
            None => true,
            Some(prefix) => {
                method.handle.starts_with(prefix)
                    || method
                        .names
                        .iter()
                        .any(|(_, text)| text.starts_with(prefix))
            }
        }
    }
}
