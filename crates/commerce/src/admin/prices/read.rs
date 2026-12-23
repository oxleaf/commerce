use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, col};
use laravel::str::Uuid;
use oxleaf::action::ReadCx;
use oxleaf::id::LeafId;
use oxleaf::query::Page;
use oxleaf::{Error, ErrorKind};
use oxleaf_commerce_pricing::{PriceListId, VariantId};
use oxleaf_money::Currency;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::access::{ListScope, all_sites, list_scope};
use crate::capabilities::{PRICES_MANAGE, PRICES_VIEW};
use crate::catalog::db_failed;
use crate::markets::CommerceSettings;
use crate::models::{CurrencyMode, PriceList};
use crate::ops::{errors, input::Paging};
use crate::prices::{management_sites, stored_currency, within_scope};
use crate::reads::settings;

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AdminPriceList {
    leaf: Option<LeafId>,
    q: Option<String>,
    page: Option<u32>,
    per_page: Option<u32>,
}

read!(AdminPriceList -> Page<PriceRow>, super::READ, PRICES_VIEW);

#[derive(Serialize, schemars::JsonSchema)]
pub(super) struct PriceRow {
    id: String,
    title: String,
    leaf: LeafId,
    variant: VariantId,
    sku: String,
    price_list: PriceListId,
    list_name: String,
    list_handle: String,
    currency: Currency,
    prices_include_tax: bool,
    min_quantity: String,
    amount: Option<String>,
    can_manage: bool,
}

#[derive(laravel::db::FromRow)]
struct StoredPriceRow {
    leaf: Uuid,
    variant: Uuid,
    sku: String,
    price_list: Uuid,
    list_name: String,
    list_handle: String,
    currency: String,
    prices_include_tax: bool,
    min_quantity: Option<i64>,
    amount: Option<i64>,
}

impl AdminPriceList {
    async fn run(self, cx: &ReadCx<'_>) -> Result<Page<PriceRow>, Error> {
        let settings = settings().await?;
        let principal = cx.principal();
        let access = cx.access();
        let scope = list_scope(access, principal, &settings).await?;
        if scope.is_empty() || all_sites(&settings).is_empty() {
            access
                .capability(principal, PRICES_VIEW.into(), None)
                .await?;
        }
        let paging = Paging::checked(self.page, self.per_page)?;
        let Some(leaf) = self.leaf else {
            return Ok(paging.page(vec![], 0));
        };
        let matching = rows(leaf, self.q.as_deref(), &scope);
        let total = matching.count().await.map_err(db_failed)?;
        let page: Vec<StoredPriceRow> = matching
            .select([
                col("v.leaf_id").alias("leaf"),
                col("v.id").alias("variant"),
                col("v.sku").alias("sku"),
                col("l.id").alias("price_list"),
                col("l.name").alias("list_name"),
                col("l.handle").alias("list_handle"),
                col("c.currency").alias("currency"),
                col("l.prices_include_tax").alias("prices_include_tax"),
                col("p.min_quantity").alias("min_quantity"),
                col("p.amount").alias("amount"),
            ])
            .order_by(col("v.sku"))
            .order_by(col("l.name"))
            .order_by(col("l.handle"))
            .order_by(col("c.currency"))
            .order_by(col("p.min_quantity"))
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;

        let editable = editable_lists(&page, cx, &settings).await?;
        let items = page
            .into_iter()
            .map(|row| {
                let can_manage = editable.contains(&row.price_list);
                row.view(can_manage)
            })
            .collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }
}

/// List memberships for just this page, evaluated against one capability check per site.
async fn editable_lists(
    page: &[StoredPriceRow],
    cx: &ReadCx<'_>,
    settings: &CommerceSettings,
) -> Result<BTreeSet<Uuid>, Error> {
    let lists: BTreeSet<_> = page.iter().map(|row| row.price_list).collect();
    if lists.is_empty() {
        return Ok(BTreeSet::new());
    }

    let memberships: Vec<(Uuid, Option<String>)> = db::table("commerce_price_lists as l")
        .use_write_connection()
        .left_join(
            "commerce_price_list_markets as m",
            col("m.price_list_id").eq(col("l.id")),
        )
        .select(["l.id", "m.market"])
        .filter(col("l.id").is_in(lists))
        .get()
        .await
        .map_err(db_failed)?;
    let mut list_markets = BTreeMap::<Uuid, Vec<String>>::new();
    for (list, market) in memberships {
        list_markets.entry(list).or_default().extend(market);
    }

    let mut editable_sites = BTreeSet::new();
    for site in all_sites(settings) {
        if manages_prices(cx, Some(site)).await? {
            editable_sites.insert(site);
        }
    }
    let can_manage_without_market = !editable_sites.is_empty() || manages_prices(cx, None).await?;
    Ok(list_markets
        .into_iter()
        .filter_map(|(list, markets)| {
            let sites = management_sites(settings, &markets, &[]);
            let allowed = if sites.is_empty() {
                can_manage_without_market
            } else {
                sites.iter().all(|site| editable_sites.contains(site))
            };
            allowed.then_some(list)
        })
        .collect())
}

async fn manages_prices(cx: &ReadCx<'_>, site: Option<&str>) -> Result<bool, Error> {
    match cx
        .access()
        .capability(cx.principal(), PRICES_MANAGE.into(), site)
        .await
    {
        Ok(()) => Ok(true),
        Err(error) if error.kind == ErrorKind::PermissionDenied => Ok(false),
        Err(error) => Err(error),
    }
}

/// A row for each stored tier, or a single empty row to add the price from one unit.
fn rows(leaf: LeafId, sku_prefix: Option<&str>, scope: &ListScope) -> db::Builder {
    let lists = within_scope(PriceList::query(), scope).select_column(PriceList::id);
    let base = db::table("commerce_price_lists").select((
        col("id").alias("price_list_id"),
        col("base_currency").alias("currency"),
    ));
    let fixed = db::table("commerce_price_list_currencies")
        .select(["price_list_id", "currency"])
        .filter(col("mode").eq(CurrencyMode::Fixed));
    let currencies = db::union_all([base, fixed]);
    let mut query = db::table("commerce_variants as v")
        .use_write_connection()
        .cross_join("commerce_price_lists as l")
        .join(
            db::sub(currencies, "c"),
            col("c.price_list_id").eq(col("l.id")),
        )
        .left_join(
            "commerce_prices as p",
            col("p.price_list_id").eq(col("l.id"))
                & col("p.variant_id").eq(col("v.id"))
                & col("p.currency").eq(col("c.currency")),
        )
        .filter(col("v.leaf_id").eq(leaf.as_uuid()) & col("l.id").is_in(lists));
    if let Some(prefix) = sku_prefix.filter(|prefix| !prefix.is_empty()) {
        let length = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
        query = query.filter(db::raw!(
            "substr(v.sku, 1, cast({length} as integer)) = {prefix}"
        ));
    }
    query
}

impl StoredPriceRow {
    fn view(self, can_manage: bool) -> Result<PriceRow, Error> {
        let currency = stored_currency(&self.currency)?;
        let min_quantity = self.min_quantity.unwrap_or(1).to_string();
        let id = format!(
            "{}:{}:{currency}:{min_quantity}",
            self.price_list, self.variant
        );
        let title = format!(
            "{} · {} ({}) · {currency} · {min_quantity}",
            self.sku, self.list_name, self.list_handle
        );
        Ok(PriceRow {
            id,
            title,
            leaf: LeafId::from_uuid(self.leaf).map_err(errors::internal)?,
            variant: self.variant.into(),
            sku: self.sku,
            price_list: self.price_list.into(),
            list_name: self.list_name,
            list_handle: self.list_handle,
            currency,
            prices_include_tax: self.prices_include_tax,
            min_quantity,
            amount: self
                .amount
                .map(|minor| Decimal::new(minor, u32::from(currency.exponent())).to_string()),
            can_manage,
        })
    }
}
