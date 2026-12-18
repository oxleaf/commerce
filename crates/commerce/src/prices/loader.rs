//! The loaders that feed [`oxleaf_commerce_pricing::resolve_price`]: [`load_price_lists`] reads
//! the price lists as snapshots with the prices of some variants, [`load_rates`] reads every
//! stored exchange rate into a [`RateSet`], and [`load_effective_rates`] only the rates that can
//! decide a rate at one moment. They only read and convert; the price arithmetic stays in the
//! pricing crate.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use laravel::db::{self, col};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::{
    CompanyId, CurrencyMode as PricingMode, CurrencyOffer, CustomerContext, CustomerGroupId,
    ExchangeRate as Stored, MarketHandle, PriceListAudience, PriceListId, PriceListSnapshot,
    PriceListStatus as Status, PriceRow, Quantity, RateSet, VariantId,
};
use oxleaf_money::{Currency, Money};

use super::{offered_currency, stored_currency, within_scope};
use crate::access::ListScope;
use crate::catalog::{Variants, db_failed};
use crate::markets::CommerceSettings;
use crate::models::{
    CurrencyMode, ExchangeRate, Price, PriceList, PriceListCurrency, PriceListKind,
    PriceListMarket, PriceListStatus,
};
use crate::ops::errors;

/// Every price list for `customer` as a snapshot with only the prices of `variants`, by handle:
/// the `default` lists, and the lists of the customer's group and company, of those the caller may
/// view (`scope`). A list for another customer or one the caller may not view is never read, so no
/// explanation can name it. Of the lists read, `resolve_price` decides which are candidates, and
/// names every other one in its explanation.
///
/// Their markets, currencies and prices of `variants` are read for all of them at once: four
/// queries, however many variants and lists there are.
///
/// # Errors
///
/// `Internal` when the database fails or holds a list that is not valid: an audience id that
/// does not match its kind, a `derived_margin` currency without a margin, a code or a quantity no
/// snapshot can hold.
pub(crate) async fn load_price_lists(
    variants: Variants<'_>,
    customer: CustomerContext,
    scope: &ListScope,
) -> Result<Vec<PriceListSnapshot>, Error> {
    let default = PriceList::kind.eq(PriceListKind::Default);
    let group_list = |group: CustomerGroupId| {
        PriceList::kind.eq(PriceListKind::Group) & PriceList::customer_group_id.eq(group.0)
    };
    let audience = match customer {
        CustomerContext::Anonymous => default,
        CustomerContext::Group(group) => default | group_list(group),
        CustomerContext::Company { id, group } => {
            let own = default
                | (PriceList::kind.eq(PriceListKind::Company) & PriceList::company_id.eq(id.0));
            match group {
                Some(group) => own | group_list(group),
                None => own,
            }
        }
    };
    let lists = within_scope(PriceList::query().use_write_connection(), scope)
        .filter(audience)
        .order_by(PriceList::handle.asc())
        .get()
        .await
        .map_err(db_failed)?;
    let ids: Vec<Uuid> = lists.iter().map(|list| list.id).collect();
    let mut children = Children::load(variants, &ids).await?;
    lists
        .into_iter()
        .map(|list| {
            let id = list.id;
            snapshot(
                list,
                children.markets.remove(&id).unwrap_or_default(),
                &children.currencies.remove(&id).unwrap_or_default(),
                children.prices.remove(&id).unwrap_or_default(),
            )
        })
        .collect()
}

/// The markets, offered currencies and prices of some variants of some price lists, by list id.
struct Children {
    markets: HashMap<Uuid, Vec<String>>,
    currencies: HashMap<Uuid, Vec<PriceListCurrency>>,
    prices: HashMap<Uuid, Vec<Price>>,
}

impl Children {
    /// The markets in market order and the offered currencies of the lists `ids`, and their
    /// prices of `variants` by variant, currency and quantity.
    async fn load(variants: Variants<'_>, ids: &[Uuid]) -> Result<Children, Error> {
        if ids.is_empty() {
            return Ok(Children {
                markets: HashMap::new(),
                currencies: HashMap::new(),
                prices: HashMap::new(),
            });
        }
        let markets: Vec<PriceListMarket> = db::table("commerce_price_list_markets")
            .use_write_connection()
            .filter(col("price_list_id").is_in(ids))
            .order_by(col("market"))
            .get()
            .await
            .map_err(db_failed)?;
        let currencies: Vec<PriceListCurrency> = db::table("commerce_price_list_currencies")
            .use_write_connection()
            .filter(col("price_list_id").is_in(ids))
            .get()
            .await
            .map_err(db_failed)?;
        let prices: Vec<Price> = db::table("commerce_prices")
            .use_write_connection()
            .filter(variants.condition("variant_id") & col("price_list_id").is_in(ids))
            .order_by(col("variant_id"))
            .order_by(col("currency"))
            .order_by(col("min_quantity"))
            .get()
            .await
            .map_err(db_failed)?;
        Ok(Children {
            markets: by_list(markets, |row| row.price_list_id, |row| row.market),
            currencies: by_list(currencies, |row| row.price_list_id, |row| row),
            prices: by_list(prices, |row| row.price_list_id, |row| row),
        })
    }
}

/// `rows` grouped by the list `list` names, in their order, each turned into `item`.
fn by_list<R, T>(
    rows: Vec<R>,
    list: impl Fn(&R) -> Uuid,
    item: impl Fn(R) -> T,
) -> HashMap<Uuid, Vec<T>> {
    let mut grouped: HashMap<Uuid, Vec<T>> = HashMap::new();
    for row in rows {
        grouped.entry(list(&row)).or_default().push(item(row));
    }
    grouped
}

/// The snapshot of `list` with its stored `markets`, `currencies` and `rows`.
fn snapshot(
    list: PriceList,
    markets: Vec<String>,
    currencies: &[PriceListCurrency],
    rows: Vec<Price>,
) -> Result<PriceListSnapshot, Error> {
    let audience = match (list.kind, list.customer_group_id, list.company_id) {
        (PriceListKind::Default, None, None) => PriceListAudience::Default,
        (PriceListKind::Group, Some(group), None) => {
            PriceListAudience::Group(CustomerGroupId(group))
        }
        (PriceListKind::Company, None, Some(company)) => {
            PriceListAudience::Company(CompanyId(company))
        }
        _ => {
            return Err(errors::internal(format!(
                "the price list {} has an audience that does not match its kind",
                list.handle
            )));
        }
    };
    let markets = markets.into_iter().map(MarketHandle::new).collect();
    // Through a map by currency, as `currencies_of` returns them for every other read.
    let currencies = currencies
        .iter()
        .map(offered_currency)
        .collect::<Result<BTreeMap<_, _>, Error>>()?
        .into_iter()
        .map(|(currency, offered)| {
            let mode = match (offered.mode, offered.margin) {
                (CurrencyMode::Fixed, _) => PricingMode::Fixed,
                (CurrencyMode::Derived, _) => PricingMode::Derived {
                    rounding: offered.rounding,
                },
                (CurrencyMode::DerivedMargin, Some(margin)) => PricingMode::DerivedMargin {
                    margin,
                    rounding: offered.rounding,
                },
                (CurrencyMode::DerivedMargin, None) => {
                    return Err(errors::internal(format!(
                        "the price list {} offers {currency} derived_margin without a margin",
                        list.handle
                    )));
                }
            };
            Ok(CurrencyOffer { currency, mode })
        })
        .collect::<Result<_, Error>>()?;
    let prices = rows
        .into_iter()
        .map(|row| {
            Ok(PriceRow {
                variant: VariantId(row.variant_id),
                min_quantity: Quantity::new(row.min_quantity).map_err(errors::internal)?,
                amount: Money {
                    minor: row.amount,
                    currency: stored_currency(&row.currency)?,
                },
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(PriceListSnapshot {
        id: PriceListId(list.id),
        base_currency: stored_currency(&list.base_currency)?,
        audience,
        prices_include_tax: list.prices_include_tax,
        priority: list.priority,
        status: match list.status {
            PriceListStatus::Active => Status::Active,
            PriceListStatus::Inactive => Status::Inactive,
        },
        starts_at: list.starts_at,
        ends_at: list.ends_at,
        markets,
        currencies,
        prices,
        handle: list.handle,
    })
}

/// The price lists of a quote, split once by variant: resolving a variant then scans only its own
/// rows, so the work grows with the rows of the quote, not with them times its variants.
pub(crate) struct ListsByVariant {
    /// Every list in play, without its rows.
    lists: Vec<PriceListSnapshot>,
    /// Per variant, its rows of each list, in the order of `lists`.
    rows: HashMap<Uuid, Vec<Vec<PriceRow>>>,
}

impl ListsByVariant {
    pub(crate) fn new(mut lists: Vec<PriceListSnapshot>) -> Self {
        let count = lists.len();
        let mut rows: HashMap<Uuid, Vec<Vec<PriceRow>>> = HashMap::new();
        for (index, list) in lists.iter_mut().enumerate() {
            for row in std::mem::take(&mut list.prices) {
                rows.entry(row.variant.0)
                    .or_insert_with(|| vec![Vec::new(); count])[index]
                    .push(row);
            }
        }
        Self { lists, rows }
    }

    /// Every list in play, each with only the rows of the variant `id`.
    pub(crate) fn of(&self, id: Uuid) -> Vec<PriceListSnapshot> {
        let rows = self.rows.get(&id);
        self.lists
            .iter()
            .enumerate()
            .map(|(index, list)| PriceListSnapshot {
                prices: rows.map(|rows| rows[index].clone()).unwrap_or_default(),
                ..list.clone()
            })
            .collect()
    }
}

/// Only exchange rates that can affect anonymous prices for these currencies and this market.
pub(crate) async fn anonymous_rates(
    settings: &CommerceSettings,
    lists: &[PriceListSnapshot],
    market: &MarketHandle,
    currencies: &[Currency],
    at: Timestamp,
) -> Result<RateSet, Error> {
    let provider = settings.provider();
    if !oxleaf_commerce_pricing::needs_rates(
        lists,
        CustomerContext::Anonymous,
        market,
        currencies,
        at,
    ) {
        return Ok(RateSet::new(provider.name, provider.base, Vec::new()));
    }
    let in_play: BTreeSet<Currency> = currencies
        .iter()
        .copied()
        .chain(lists.iter().map(|list| list.base_currency))
        .collect();
    let quotes: Vec<Currency> = in_play.into_iter().collect();
    load_effective_rates(provider.name, provider.base, at, &quotes).await
}

/// Every stored exchange rate in insertion order, oldest first, as the [`RateSet`] of the
/// provider `provider` with base `base`: of two rates observed at once, the one stored last wins.
///
/// # Errors
///
/// `Internal` when the database fails or holds a rate that cannot be read.
pub(crate) async fn load_rates(provider: &str, base: Currency) -> Result<RateSet, Error> {
    Ok(RateSet::new(provider, base, stored_rates().await?))
}

/// The stored exchange rates that can decide an effective rate at `at` into one of `quotes`,
/// oldest first, as the [`RateSet`] of the provider `provider` with base `base`: what
/// [`load_rates`] gives for `at` and those currencies, without the history no rate at `at` can
/// come from.
///
/// A rate into a currency is a manual rate whose quote it is, or a provider rate from `base` to it
/// or to the currency converted from; so `quotes` holds both the currencies asked for and those
/// converted from, and a rate into any other currency is never read. An effective rate is always
/// the newest rate observed at or before `at` among the rates of one pair, source and pinning,
/// and of two observed at once the one stored last. So of each such group only that rate is read,
/// in one query whose cost grows with the rates of `quotes` stored by `at`, never with their
/// square.
///
/// # Errors
///
/// `Internal` when the database fails or holds a rate that cannot be read.
pub(crate) async fn load_effective_rates(
    provider: &str,
    base: Currency,
    at: Timestamp,
    quotes: &[Currency],
) -> Result<RateSet, Error> {
    let quotes: Vec<&str> = quotes.iter().map(Currency::code).collect();
    // Numbered per group, newest first, in one pass over the rates by then: a correlated lookup
    // of a newer rate would walk a group's history once per rate in it.
    let numbered = db::table("commerce_exchange_rates")
        .select(["*"])
        .add_select([db::raw!(
            "row_number() over (partition by base, quote, source, pinned \
             order by observed_at desc, seq desc)"
        )
        .alias("newest")])
        .filter(col("observed_at").le(at) & col("quote").is_in(quotes));
    let rows: Vec<ExchangeRate> = db::table(db::sub(numbered, "ranked"))
        .use_write_connection()
        .select([
            "id",
            "seq",
            "base",
            "quote",
            "rate",
            "source",
            "pinned",
            "observed_at",
            "created_at",
        ])
        .filter(col("newest").eq(1))
        .order_by(col("seq"))
        .get()
        .await
        .map_err(db_failed)?;
    let rates = rows.iter().map(rate_of).collect::<Result<Vec<_>, _>>()?;
    Ok(RateSet::new(provider, base, rates))
}

/// Every stored exchange rate in insertion order, oldest first.
///
/// # Errors
///
/// `Internal` when the database fails or holds a rate that cannot be read.
pub(crate) async fn stored_rates() -> Result<Vec<Stored>, Error> {
    let rows = ExchangeRate::query()
        .use_write_connection()
        .order_by(ExchangeRate::seq.asc())
        .get()
        .await
        .map_err(db_failed)?;
    rows.iter().map(rate_of).collect()
}

/// The rate a stored row holds.
///
/// # Errors
///
/// `Internal` for a code, rate or source that cannot be read: the table is corrupt.
fn rate_of(row: &ExchangeRate) -> Result<Stored, Error> {
    Ok(Stored {
        base: stored_currency(&row.base)?,
        quote: stored_currency(&row.quote)?,
        rate: row.rate.parse().map_err(errors::internal)?,
        source: row.source.parse().map_err(errors::internal)?,
        pinned: row.pinned,
        observed_at: row.observed_at,
    })
}
