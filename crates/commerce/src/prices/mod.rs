//! Price lists and their prices: the writes `CreatePriceList`, `UpdatePriceList`, `DeletePriceList`
//! ([`lists`]) and `SetPrices` ([`set_prices`]), and the reads `commerce_price_list_list`,
//! `commerce_price_list_get` and `commerce_price_list_prices` ([`reads`]).
//!
//! Each write checks its input in `validate` and checks it again in `execute`, inside the same
//! transaction, before it writes. An update or delete of a list writes only when the stored
//! `version` still is the input's `base_version`. A list's markets and offered currencies are
//! stored beside it and returned with it; its prices are a separate page. Who may write a list
//! and its prices is checked against its markets' sites ([`access`]).
//!
//! The reads that price several variants at once, such as the tax calculation and the shipping
//! quote, price them through [`lines`].

mod access;
pub(crate) mod lines;
pub(crate) mod lists;
pub(crate) mod loader;
pub(crate) mod prune;
pub(crate) mod reads;
pub(crate) mod resolve;
pub(crate) mod set_prices;

pub(crate) use access::{authorize_price_change, management_sites};

use std::collections::BTreeMap;

use laravel::db::{self, col};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{CompanyId, CustomerGroupId, PriceListId};
use oxleaf_money::{Currency, Rate, RoundingRule};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::catalog::db_failed;
use crate::markets::CommerceSettings;
use crate::messages;
use crate::models::{
    Company, CurrencyMode, PriceList, PriceListCurrency, PriceListKind, PriceListMarket,
    PriceListStatus,
};
use crate::ops::errors::{self, Problems};
use crate::ops::input::{WireTime, stored_version};

/// A currency a list offers beside its base currency, as the inputs and the views carry it: its
/// mode, the margin of `derived_margin`, and the rule that rounds a derived price. `rounding` is
/// `{ "kind": "minor" }` when it is left out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OfferedCurrency {
    pub(crate) mode: CurrencyMode,
    /// A decimal from `-0.99` to `10`, only for `derived_margin`.
    #[serde(default)]
    pub(crate) margin: Option<Rate>,
    #[serde(default = "minor")]
    pub(crate) rounding: RoundingRule,
}

fn minor() -> RoundingRule {
    RoundingRule::Minor
}

/// A price list as the reads and the list actions return it, with its markets and its offered
/// currencies by code.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct PriceListView {
    /// The record key.
    pub(crate) id: PriceListId,
    pub(crate) handle: String,
    pub(crate) name: String,
    pub(crate) kind: PriceListKind,
    pub(crate) customer_group: Option<CustomerGroupId>,
    pub(crate) company: Option<CompanyId>,
    pub(crate) base_currency: Currency,
    pub(crate) prices_include_tax: bool,
    pub(crate) priority: i32,
    pub(crate) status: PriceListStatus,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    pub(crate) starts_at: Option<Timestamp>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    pub(crate) ends_at: Option<Timestamp>,
    /// The market handles, in byte order.
    pub(crate) markets: Vec<String>,
    /// The offered currencies beside the base currency.
    pub(crate) currencies: BTreeMap<Currency, OfferedCurrency>,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) updated_at: Timestamp,
}

/// The price list `id`.
///
/// # Errors
///
/// `NotFound` for a list that does not exist.
pub(crate) async fn find_list(id: Uuid) -> Result<PriceList, Error> {
    PriceList::query()
        .use_write_connection()
        .filter(PriceList::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("price_list", id))
}

/// The stored list `id`, locked for update until the transaction ends (on Postgres; SQLite's
/// single writer already serializes writes).
///
/// Every write to a list or its prices takes this lock first, so the checks that span several of
/// its rows (a tier from 1, no stored price in a derived currency) still hold when the write
/// commits, also against a concurrent `SetPrices` or `UpdatePriceList`.
///
/// # Errors
///
/// `NotFound` when there is no such list; `Internal` when the database fails.
pub(crate) async fn lock_list(id: Uuid) -> Result<PriceList, Error> {
    PriceList::query()
        .lock_for_update()
        .filter(PriceList::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("price_list", id))
}

/// Whether a list other than `except` has the handle `handle`.
pub(crate) async fn handle_taken(handle: &str, except: Option<Uuid>) -> Result<bool, Error> {
    let holder: Option<PriceList> = PriceList::query()
        .use_write_connection()
        .filter(PriceList::handle.eq(handle))
        .first()
        .await
        .map_err(db_failed)?;
    Ok(holder.is_some_and(|holder| Some(holder.id) != except))
}

/// The stored markets of the list `id`, in byte order.
pub(crate) async fn markets_of(id: Uuid) -> Result<Vec<String>, Error> {
    let rows: Vec<PriceListMarket> = db::table("commerce_price_list_markets")
        .use_write_connection()
        .filter(col("price_list_id").eq(id))
        .order_by(col("market"))
        .get()
        .await
        .map_err(db_failed)?;
    Ok(rows.into_iter().map(|row| row.market).collect())
}

/// `query` restricted to the lists of `scope`: those on at least one viewable market and on no
/// market the configuration no longer has.
pub(crate) fn within_scope(
    query: db::Builder<PriceList>,
    scope: &crate::access::ListScope,
) -> db::Builder<PriceList> {
    let crate::access::ListScope::Markets {
        viewable,
        configured,
    } = scope
    else {
        return query;
    };
    let on_viewable = db::table("commerce_price_list_markets")
        .use_write_connection()
        .select(["price_list_id"])
        .filter(col("market").is_in(viewable));
    let query = query.filter(PriceList::id.is_in(on_viewable));
    if configured.is_empty() {
        return query;
    }
    let on_removed = db::table("commerce_price_list_markets")
        .use_write_connection()
        .select(["price_list_id"])
        .filter(col("market").is_not_in(configured));
    query.filter(PriceList::id.is_not_in(on_removed))
}

/// The stored offered currencies of the list `id`.
///
/// # Errors
///
/// `Internal` when a stored code or margin cannot be read.
pub(crate) async fn currencies_of(id: Uuid) -> Result<BTreeMap<Currency, OfferedCurrency>, Error> {
    let rows: Vec<PriceListCurrency> = db::table("commerce_price_list_currencies")
        .use_write_connection()
        .filter(col("price_list_id").eq(id))
        .get()
        .await
        .map_err(db_failed)?;
    rows.iter().map(offered_currency).collect()
}

/// The offered currency a stored row describes.
///
/// # Errors
///
/// `Internal` when the stored code or margin cannot be read.
pub(crate) fn offered_currency(
    row: &PriceListCurrency,
) -> Result<(Currency, OfferedCurrency), Error> {
    let margin = row
        .margin
        .as_deref()
        .map(str::parse::<Rate>)
        .transpose()
        .map_err(errors::internal)?;
    let offered = OfferedCurrency {
        mode: row.mode,
        margin,
        rounding: row.rounding,
    };
    Ok((stored_currency(&row.currency)?, offered))
}

/// The currency of a stored code.
///
/// # Errors
///
/// `Internal` for a code that is not a currency: the table is corrupt.
pub(crate) fn stored_currency(code: &str) -> Result<Currency, Error> {
    Currency::from_code(code).map_err(errors::internal)
}

/// The canonical decimal string of a margin: `0.050` is stored as `0.05`.
pub(crate) fn canonical(rate: Rate) -> String {
    rate.value().normalize().to_string()
}

/// The view of a stored list with its markets and currencies.
///
/// # Errors
///
/// `Internal` when the database fails or holds a row no view can show.
pub(crate) async fn list_view(list: PriceList) -> Result<PriceListView, Error> {
    let markets = markets_of(list.id).await?;
    let currencies = currencies_of(list.id).await?;
    Ok(PriceListView {
        id: PriceListId(list.id),
        base_currency: stored_currency(&list.base_currency)?,
        version: stored_version(list.version)?,
        handle: list.handle,
        name: list.name,
        kind: list.kind,
        customer_group: list.customer_group_id.map(CustomerGroupId),
        company: list.company_id.map(CompanyId),
        prices_include_tax: list.prices_include_tax,
        priority: list.priority,
        status: list.status,
        starts_at: list.starts_at,
        ends_at: list.ends_at,
        markets,
        currencies,
        created_at: list.created_at,
        updated_at: list.updated_at,
    })
}

/// Whether the company `id` exists.
pub(crate) async fn company_exists(id: Uuid) -> Result<bool, Error> {
    let count = Company::query()
        .use_write_connection()
        .filter(Company::id.eq(id))
        .count()
        .await
        .map_err(db_failed)?;
    Ok(count > 0)
}

/// What a list prices for once a create or an update is applied: checked as a whole by
/// [`check_offer`].
pub(crate) struct Offer<'a> {
    pub(crate) markets: &'a [String],
    pub(crate) base_currency: Currency,
    pub(crate) currencies: &'a BTreeMap<Currency, OfferedCurrency>,
    pub(crate) starts_at: Option<Timestamp>,
    pub(crate) ends_at: Option<Timestamp>,
}

/// Checks a list's markets, currencies and dates on `offer`:
///
/// - `markets`: at least one (`validation.required`), each configured
///   (`markets.<i>` / `commerce.market.unknown`) and named once (`validation.duplicate`);
/// - the base currency and every offered currency is a currency of each known market
///   (`base_currency` or `currencies.<code>` / `commerce.currency.not_in_market`);
/// - the base currency has no mode (`commerce.currency.base_has_mode`);
/// - a `derived_margin` currency has a margin from `-0.99` to `10` (`currencies.<code>.margin` /
///   `validation.required` or `commerce.margin.range`), and no other mode has one
///   (`commerce.margin.not_allowed`);
/// - the rounding rule is valid (`currencies.<code>.rounding` / `commerce.rounding.invalid`);
/// - `ends_at` is after `starts_at` (`commerce.price_list.ends_before_start`).
pub(crate) fn check_offer(problems: &mut Problems, settings: &CommerceSettings, offer: &Offer<'_>) {
    if offer.markets.is_empty() {
        problems.add("markets", "validation.required");
    }
    let mut known = Vec::new();
    for (index, handle) in offer.markets.iter().enumerate() {
        if offer.markets[..index].contains(handle) {
            problems.add(format!("markets.{index}"), "validation.duplicate");
        } else if let Some(market) = settings.market(handle) {
            known.push(market);
        } else {
            problems.add(format!("markets.{index}"), messages::MARKET_UNKNOWN);
        }
    }
    let in_markets = |currency: &Currency| {
        known
            .iter()
            .all(|market| market.currencies.contains(currency))
    };
    if !in_markets(&offer.base_currency) {
        problems.add("base_currency", messages::CURRENCY_NOT_IN_MARKET);
    }
    for (currency, offered) in offer.currencies {
        let path = format!("currencies.{currency}");
        if *currency == offer.base_currency {
            problems.add(path, messages::CURRENCY_BASE_HAS_MODE);
            continue;
        }
        if !in_markets(currency) {
            problems.add(path.as_str(), messages::CURRENCY_NOT_IN_MARKET);
        }
        match (offered.mode, offered.margin) {
            (CurrencyMode::DerivedMargin, None) => {
                problems.add(format!("{path}.margin"), "validation.required");
            }
            (CurrencyMode::DerivedMargin, Some(margin)) if !margin_in_range(margin) => {
                problems.add(format!("{path}.margin"), messages::MARGIN_RANGE);
            }
            (CurrencyMode::Fixed | CurrencyMode::Derived, Some(_)) => {
                problems.add(format!("{path}.margin"), messages::MARGIN_NOT_ALLOWED);
            }
            _ => {}
        }
        if offered.rounding.validate().is_err() {
            problems.add(format!("{path}.rounding"), messages::ROUNDING_INVALID);
        }
    }
    if let (Some(starts_at), Some(ends_at)) = (offer.starts_at, offer.ends_at)
        && ends_at <= starts_at
    {
        problems.add("ends_at", messages::PRICE_LIST_ENDS_BEFORE_START);
    }
}

/// Whether `margin` is from `-0.99` to `10`, both included.
fn margin_in_range(margin: Rate) -> bool {
    (Decimal::new(-99, 2)..=Decimal::TEN).contains(&margin.value())
}
