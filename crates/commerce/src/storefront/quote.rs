//! The quote both entry points share: the active variants of some leaves on one site, each with
//! whether it is sellable there and its price of one unit in every currency of the site's market,
//! for a visitor who is not signed in.

use std::collections::{BTreeMap, BTreeSet};

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::{
    CustomerContext, MarketHandle, PriceError, PriceListSnapshot, PriceQuery, Quantity, RateSet,
    VariantId, needs_rates, resolve_price,
};
use oxleaf_money::Currency;
use serde::Serialize;

use crate::access::ListScope;
use crate::catalog::active_variants_of;
use crate::catalog::sellable::Where;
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
    let ids: Vec<Uuid> = variants.iter().map(|variant| variant.id).collect();
    let sellable = Where::Site(site).sellable_among(settings, &ids).await?;
    let lists = load_price_lists(&ids, CustomerContext::Anonymous, &ListScope::All).await?;
    let provider = settings.provider();
    let derives = needs_rates(
        &lists,
        CustomerContext::Anonymous,
        &MarketHandle::new(market.handle.as_str()),
        &market.currencies,
        now,
    );
    let rates = if derives {
        load_effective_rates(provider.name, provider.base, now).await?
    } else {
        RateSet::new(provider.name, provider.base, Vec::new())
    };
    let mut pricing = Pricing {
        market,
        lists: &lists,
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

/// What prices the variants of one quote, with the calculations it reported so far.
struct Pricing<'q> {
    market: &'q ConfiguredMarket,
    lists: &'q [PriceListSnapshot],
    rates: &'q RateSet,
    at: Timestamp,
    reported: BTreeSet<(String, Currency)>,
}

impl Pricing<'_> {
    /// The price of one unit of the variant `id` in each currency of the market.
    fn prices(&mut self, id: Uuid, sellable: bool) -> Prices {
        self.market
            .currencies
            .iter()
            .map(|&currency| (currency, self.price(id, currency, sellable)))
            .collect()
    }

    fn price(&mut self, id: Uuid, currency: Currency, sellable: bool) -> Option<ShopPrice> {
        let query = PriceQuery {
            variant: VariantId(id),
            quantity: Quantity::ONE,
            currency,
            market: MarketHandle::new(self.market.handle.as_str()),
            customer: CustomerContext::Anonymous,
            at: self.at,
            sellable,
        };
        match resolve_price(&query, self.lists, self.rates) {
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
