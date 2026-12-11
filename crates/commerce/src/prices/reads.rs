//! The reads of price lists and prices (spec `catalog.md` 12): `commerce_price_list_list`,
//! `commerce_price_list_get` and `commerce_price_list_prices`.

use laravel::db::{self, col};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::query::Page;
use oxleaf_commerce_pricing::{PriceListId, Quantity, VariantId};
use oxleaf_money::Currency;
use serde::{Deserialize, Serialize};

use super::{PriceListView, find_list, list_view, markets_of, stored_currency};
use crate::catalog::db_failed;
use crate::models::{Price, PriceList, PriceListKind, PriceListStatus};
use crate::ops::errors;
use crate::ops::input::{Paging, WireTime};

/// The input of `commerce_price_list_get`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PriceListGet {
    pub(crate) price_list: PriceListId,
}

impl PriceListGet {
    /// The markets of the list, whose sites the read is authorized on.
    ///
    /// # Errors
    ///
    /// `NotFound` for a list that does not exist; `Internal` when the database fails.
    pub(crate) async fn markets(&self) -> Result<Vec<String>, Error> {
        list_markets(self.price_list).await
    }

    /// The list with its markets, currencies and `version`.
    ///
    /// # Errors
    ///
    /// `NotFound` for a list that does not exist; `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<PriceListView, Error> {
        list_view(find_list(self.price_list.0).await?).await
    }
}

/// The order of `commerce_price_list_list`: by handle (the default), by name, the highest
/// priority first, or the most recently changed first. The handle breaks every tie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
pub(crate) enum PriceListSort {
    #[default]
    #[serde(rename = "handle")]
    Handle,
    #[serde(rename = "name")]
    Name,
    #[serde(rename = "-priority")]
    PriorityDesc,
    #[serde(rename = "-updated_at")]
    UpdatedAtDesc,
}

/// The input of `commerce_price_list_list`: a page of lists, filtered by kind, market, status and
/// the moment they are in effect at (spec 7.2, rule 6).
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PriceListList {
    pub(crate) kind: Option<PriceListKind>,
    /// A market handle.
    pub(crate) market: Option<String>,
    pub(crate) status: Option<PriceListStatus>,
    /// Only the lists that are active, started at or before it and not ended at it.
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) in_effect_at: Option<Timestamp>,
    /// The start of the handle or of the name, case sensitive.
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) sort: PriceListSort,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl PriceListList {
    /// The page of matching lists on at least one of the `visible` markets, each with its markets
    /// and currencies: the lists the principal may view (spec 10, rule 1). `total` counts only
    /// those.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a page or page size out of range; `Internal` when the database fails.
    pub(crate) async fn run(self, visible: &[String]) -> Result<Page<PriceListView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let total = self.matching(visible).count().await.map_err(db_failed)?;
        let matching = self.matching(visible);
        let ordered = match self.sort {
            PriceListSort::Handle => matching,
            PriceListSort::Name => matching.order_by(PriceList::name.asc()),
            PriceListSort::PriorityDesc => matching.order_by(PriceList::priority.desc()),
            PriceListSort::UpdatedAtDesc => matching.order_by(PriceList::updated_at.desc()),
        };
        let lists = ordered
            .order_by(PriceList::handle.asc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        let mut items = Vec::with_capacity(lists.len());
        for list in lists {
            items.push(list_view(list).await?);
        }
        Ok(paging.page(items, total))
    }

    /// The lists on at least one of the `visible` markets that match the filters.
    fn matching(&self, visible: &[String]) -> db::Builder<PriceList> {
        let on_visible = db::table("commerce_price_list_markets")
            .use_write_connection()
            .select(["price_list_id"])
            .filter(col("market").is_in(visible));
        let mut query = PriceList::query()
            .use_write_connection()
            .filter(PriceList::id.is_in(on_visible));
        if let Some(kind) = self.kind {
            query = query.filter(PriceList::kind.eq(kind));
        }
        if let Some(market) = &self.market {
            let lists = db::table("commerce_price_list_markets")
                .use_write_connection()
                .select(["price_list_id"])
                .filter(col("market").eq(market.as_str()));
            query = query.filter(PriceList::id.is_in(lists));
        }
        if let Some(status) = self.status {
            query = query.filter(PriceList::status.eq(status));
        }
        if let Some(at) = self.in_effect_at {
            query = query.filter(
                PriceList::status.eq(PriceListStatus::Active)
                    & (PriceList::starts_at.is_null() | PriceList::starts_at.le(at))
                    & (PriceList::ends_at.is_null() | PriceList::ends_at.gt(at)),
            );
        }
        if let Some(prefix) = self.q.as_deref().filter(|prefix| !prefix.is_empty()) {
            // As in `CustomerGroupList::matching`: compared by code point on both databases.
            let length = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
            query = query.filter(
                db::raw!("substr(handle, 1, cast({length} as integer)) = {prefix}")
                    | db::raw!("substr(name, 1, cast({length} as integer)) = {prefix}"),
            );
        }
        query
    }
}

/// A stored price as `commerce_price_list_prices` returns it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct PriceView {
    /// The record key: `<variant>:<currency>:<min_quantity>`.
    pub(crate) id: String,
    pub(crate) variant: VariantId,
    pub(crate) currency: Currency,
    pub(crate) min_quantity: Quantity,
    /// The unit price in minor units.
    pub(crate) amount: i64,
}

/// The order of `commerce_price_list_prices`: by SKU (the default), by currency, or by amount,
/// lowest first. SKU, currency and quantity break every tie, so the order is the same on both
/// databases.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
pub(crate) enum PriceSort {
    #[default]
    #[serde(rename = "sku")]
    Sku,
    #[serde(rename = "currency")]
    Currency,
    #[serde(rename = "amount")]
    Amount,
}

/// The input of `commerce_price_list_prices`: a page of a list's stored prices, filtered by
/// `variant`, `currency` and `q`, a prefix of the SKU compared case sensitively.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PriceListPrices {
    pub(crate) price_list: PriceListId,
    pub(crate) variant: Option<VariantId>,
    pub(crate) currency: Option<Currency>,
    /// The start of the SKU, case sensitive.
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) sort: PriceSort,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl PriceListPrices {
    /// The markets of the list, whose sites the read is authorized on.
    ///
    /// # Errors
    ///
    /// `NotFound` for a list that does not exist; `Internal` when the database fails.
    pub(crate) async fn markets(&self) -> Result<Vec<String>, Error> {
        list_markets(self.price_list).await
    }

    /// The page of the list's matching prices.
    ///
    /// # Errors
    ///
    /// `NotFound` for a list that does not exist; `InvalidInput` for a page or page size out of
    /// range; `Internal` when the database fails or holds a row no view can show.
    pub(crate) async fn run(self) -> Result<Page<PriceView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let list = find_list(self.price_list.0).await?;
        let total = self.matching(list.id).count().await.map_err(db_failed)?;
        let query = self.matching(list.id).select([
            "p.price_list_id",
            "p.variant_id",
            "p.currency",
            "p.min_quantity",
            "p.amount",
        ]);
        let query = match self.sort {
            PriceSort::Sku => query,
            PriceSort::Currency => query.order_by(col("p.currency")),
            PriceSort::Amount => query.order_by(col("p.amount")),
        };
        let rows: Vec<Price> = query
            .order_by(col("v.sku"))
            .order_by(col("p.currency"))
            .order_by(col("p.min_quantity"))
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        let items = rows.iter().map(price_view).collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }

    /// The list's prices that match the filters, with their variants as `v`.
    fn matching(&self, list: Uuid) -> db::Builder {
        let mut query = db::table("commerce_prices as p")
            .use_write_connection()
            .join(
                "commerce_variants as v",
                col("v.id").eq(col("p.variant_id")),
            )
            .filter(col("p.price_list_id").eq(list));
        if let Some(variant) = self.variant {
            query = query.filter(col("p.variant_id").eq(variant.0));
        }
        if let Some(currency) = self.currency {
            query = query.filter(col("p.currency").eq(currency.code()));
        }
        if let Some(prefix) = self.q.as_deref().filter(|prefix| !prefix.is_empty()) {
            // As the SKU prefix of `commerce_variant_list`: `substr` and `=` compare code points
            // on both databases, and Postgres has no `substr(text, integer, bigint)`.
            let length = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
            query = query.filter(db::raw!(
                "substr(v.sku, 1, cast({length} as integer)) = {prefix}"
            ));
        }
        query
    }
}

/// The markets of the list `id`.
async fn list_markets(id: PriceListId) -> Result<Vec<String>, Error> {
    let list = find_list(id.0).await?;
    markets_of(list.id).await
}

/// The view of a stored price.
fn price_view(price: &Price) -> Result<PriceView, Error> {
    let min_quantity = Quantity::new(price.min_quantity).map_err(errors::internal)?;
    let currency = stored_currency(&price.currency)?;
    Ok(PriceView {
        id: format!("{}:{}:{}", price.variant_id, currency, min_quantity.get()),
        variant: VariantId(price.variant_id),
        currency,
        min_quantity,
        amount: price.amount,
    })
}
