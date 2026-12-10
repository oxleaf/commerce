//! The loaders that feed [`oxleaf_commerce_pricing::resolve_price`]: [`load_price_lists`] reads
//! the price lists as snapshots with one variant's prices, and [`load_rates`] reads the stored
//! exchange rates into a [`RateSet`]. They only read and convert; the price arithmetic stays in the
//! pricing crate (spec `catalog.md` 2, rule 2).

use std::collections::{BTreeMap, HashMap};

use laravel::db::{self, col};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf_commerce_pricing::{
    CompanyId, CurrencyMode as PricingMode, CurrencyOffer, CustomerGroupId, ExchangeRate as Stored,
    MarketHandle, PriceListAudience, PriceListId, PriceListSnapshot, PriceListStatus as Status,
    PriceRow, Quantity, RateSet, VariantId,
};
use oxleaf_money::{Currency, Money};

use super::{offered_currency, stored_currency};
use crate::catalog::db_failed;
use crate::models::{
    CurrencyMode, ExchangeRate, Price, PriceList, PriceListCurrency, PriceListKind,
    PriceListMarket, PriceListStatus,
};
use crate::ops::errors;

/// Every price list as a snapshot with only the prices of `variant`, by handle. The lists are not
/// filtered: `resolve_price` decides which are candidates, and names every other one in its
/// explanation.
///
/// Because every list is read, their markets and currencies are read whole, and the prices of
/// `variant` across all lists at once: four queries, however many lists there are.
///
/// # Errors
///
/// `Internal` when the database fails or holds a list that breaks spec 7.1: an audience id that
/// does not match its kind, a `derived_margin` currency without a margin, a code or a quantity no
/// snapshot can hold.
pub(crate) async fn load_price_lists(variant: Uuid) -> Result<Vec<PriceListSnapshot>, Error> {
    let lists = PriceList::query()
        .use_write_connection()
        .order_by(PriceList::handle.asc())
        .get()
        .await
        .map_err(db_failed)?;
    let mut children = Children::load(variant).await?;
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

/// The markets, offered currencies and prices of one variant of every price list, by list id.
struct Children {
    markets: HashMap<Uuid, Vec<String>>,
    currencies: HashMap<Uuid, Vec<PriceListCurrency>>,
    prices: HashMap<Uuid, Vec<Price>>,
}

impl Children {
    /// Every list's markets in market order and offered currencies, and every list's prices of
    /// `variant` by currency and quantity.
    async fn load(variant: Uuid) -> Result<Children, Error> {
        let markets: Vec<PriceListMarket> = db::table("commerce_price_list_markets")
            .use_write_connection()
            .order_by(col("market"))
            .get()
            .await
            .map_err(db_failed)?;
        let currencies: Vec<PriceListCurrency> = db::table("commerce_price_list_currencies")
            .use_write_connection()
            .get()
            .await
            .map_err(db_failed)?;
        let prices: Vec<Price> = db::table("commerce_prices")
            .use_write_connection()
            .filter(col("variant_id").eq(variant))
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

/// Every stored exchange rate in insertion order, oldest first, as the [`RateSet`] of the
/// provider `provider` with base `base` (spec 8.1, rule 4): of two rates observed at once, the
/// one stored last wins.
///
/// # Errors
///
/// `Internal` when the database fails or holds a rate that cannot be read.
pub(crate) async fn load_rates(provider: &str, base: Currency) -> Result<RateSet, Error> {
    Ok(RateSet::new(provider, base, stored_rates().await?))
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
    rows.into_iter()
        .map(|row| {
            Ok(Stored {
                base: stored_currency(&row.base)?,
                quote: stored_currency(&row.quote)?,
                rate: row.rate.parse().map_err(errors::internal)?,
                source: row.source.parse().map_err(errors::internal)?,
                pinned: row.pinned,
                observed_at: row.observed_at,
            })
        })
        .collect()
}
