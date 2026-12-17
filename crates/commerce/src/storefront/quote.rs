//! The quote both entry points share: the active variants of some leaves on one site, each with
//! whether it is sellable there and its price of one unit in every currency of the site's market,
//! for a visitor who is not signed in.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::{
    CustomerContext, MarketHandle, PriceError, PriceListSnapshot, PriceQuery, PriceRow, Quantity,
    RateSet, VariantId, needs_rates, resolve_price,
};
use oxleaf_money::Currency;
use serde::Serialize;

use crate::access::ListScope;
use crate::catalog::sellable::Where;
use crate::catalog::{Variants, active_variants_of};
use crate::markets::{CommerceSettings, ConfiguredMarket};
use crate::models::Variant;
use crate::prices::loader::{load_effective_rates, load_price_lists};

/// The price of one unit of a variant in one currency, as a site shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct ShopPrice {
    /// The amount in minor units: 1995 is € 19.95.
    pub amount: i64,
    /// The currency of the amount.
    pub currency: Currency,
    /// Whether the amount includes tax.
    pub prices_include_tax: bool,
}

/// The prices of a variant: one per currency of the market, `None` where it has none.
pub(crate) type Prices = BTreeMap<Currency, Option<ShopPrice>>;

/// The active variants of some leaves on a site of `market`, by position.
pub(crate) struct Quote<'s> {
    pub(crate) market: &'s ConfiguredMarket,
    pub(crate) variants: Vec<QuotedVariant>,
}

/// An active variant with what a visitor of the site may see of it.
pub(crate) struct QuotedVariant {
    pub(crate) variant: Variant,
    pub(crate) sellable: bool,
    pub(crate) prices: Prices,
}

/// The quote of the leaves `leaves` on the site `site` at `now`; `None`, without a query, for a
/// site in no market.
///
/// It runs the same number of queries however many leaves, variants, currencies and stored rates
/// there are: the variants, their sellability, the `default` price lists with the variants'
/// prices, and the rates only when a list in play derives a currency, and then only those that
/// can decide a rate at `now`.
///
/// A price that cannot be calculated from a list's stored data is `None` and is reported, once per
/// list and currency; it never falls back to another list.
///
/// # Errors
///
/// `Internal` when the database fails or holds a row that cannot be read.
pub(crate) async fn quote<'s>(
    settings: &'s CommerceSettings,
    site: &str,
    leaves: &[Uuid],
    now: Timestamp,
) -> Result<Option<Quote<'s>>, Error> {
    let Some(market) = settings.market_of_site(site) else {
        return Ok(None);
    };
    let variants = active_variants_of(leaves).await?;
    if variants.is_empty() {
        return Ok(Some(Quote {
            market,
            variants: Vec::new(),
        }));
    }
    let of_leaves = Variants::ActiveOf(leaves);
    let sellable = Where::Site(site)
        .sellable_among(settings, of_leaves)
        .await?;
    let lists = load_price_lists(of_leaves, CustomerContext::Anonymous, &ListScope::All).await?;
    let provider = settings.provider();
    let derives = needs_rates(
        &lists,
        CustomerContext::Anonymous,
        &MarketHandle::new(market.handle.as_str()),
        &market.currencies,
        now,
    );
    let rates = if derives {
        let in_play: BTreeSet<Currency> = market
            .currencies
            .iter()
            .copied()
            .chain(lists.iter().map(|list| list.base_currency))
            .collect();
        let in_play: Vec<Currency> = in_play.into_iter().collect();
        load_effective_rates(provider.name, provider.base, now, &in_play).await?
    } else {
        RateSet::new(provider.name, provider.base, Vec::new())
    };
    let mut pricing = Pricing {
        market,
        lists: ListsByVariant::new(lists),
        rates: &rates,
        at: now,
        reported: BTreeSet::new(),
    };
    let variants = variants
        .into_iter()
        .map(|variant| {
            let sellable = sellable.contains(&variant.id);
            QuotedVariant {
                prices: pricing.prices(variant.id, sellable),
                sellable,
                variant,
            }
        })
        .collect();
    Ok(Some(Quote { market, variants }))
}

/// The price lists of a quote, split once by variant: resolving a variant then scans only its own
/// rows, so the work grows with the rows of the quote, not with them times its variants.
struct ListsByVariant {
    /// Every list in play, without its rows.
    lists: Vec<PriceListSnapshot>,
    /// Per variant, its rows of each list, in the order of `lists`.
    rows: HashMap<Uuid, Vec<Vec<PriceRow>>>,
}

impl ListsByVariant {
    fn new(mut lists: Vec<PriceListSnapshot>) -> Self {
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
    fn of(&self, id: Uuid) -> Vec<PriceListSnapshot> {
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

/// What prices the variants of one quote, with the calculations it reported so far.
struct Pricing<'q> {
    market: &'q ConfiguredMarket,
    lists: ListsByVariant,
    rates: &'q RateSet,
    at: Timestamp,
    reported: BTreeSet<(String, Currency)>,
}

impl Pricing<'_> {
    /// The price of one unit of the variant `id` in each currency of the market.
    fn prices(&mut self, id: Uuid, sellable: bool) -> Prices {
        let lists = self.lists.of(id);
        self.market
            .currencies
            .iter()
            .map(|&currency| (currency, self.price(&lists, id, currency, sellable)))
            .collect()
    }

    fn price(
        &mut self,
        lists: &[PriceListSnapshot],
        id: Uuid,
        currency: Currency,
        sellable: bool,
    ) -> Option<ShopPrice> {
        let query = PriceQuery {
            variant: VariantId(id),
            quantity: Quantity::ONE,
            currency,
            market: MarketHandle::new(self.market.handle.as_str()),
            customer: CustomerContext::Anonymous,
            at: self.at,
            sellable,
        };
        match resolve_price(&query, lists, self.rates) {
            Ok(resolved) => Some(ShopPrice {
                amount: resolved.unit_price.minor,
                currency: resolved.unit_price.currency,
                prices_include_tax: resolved.prices_include_tax,
            }),
            Err(PriceError::NoPrice(_)) => None,
            Err(failed @ PriceError::CalculationFailed { .. }) => {
                if let PriceError::CalculationFailed { handle, .. } = &failed
                    && self.reported.insert((handle.clone(), currency))
                {
                    laravel::report(failed);
                }
                None
            }
        }
    }
}
