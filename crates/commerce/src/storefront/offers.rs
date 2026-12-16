//! [`offers`]: what an overview shows of each of some leaves.

use std::collections::BTreeMap;

use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::id::LeafId;
use oxleaf::site::Site;
use oxleaf_money::Currency;
use serde::Serialize;

use super::ShopPrice;
use super::quote::{QuotedVariant, quote};

/// What an overview shows of one leaf on a site.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct Offer {
    /// The leaf.
    pub leaf: LeafId,
    /// Whether at least one of its variants is sellable on the site.
    pub sellable: bool,
    /// Per currency of the site's market the lowest price among its sellable variants.
    pub from: BTreeMap<Currency, Option<ShopPrice>>,
    /// Per currency of the site's market whether those variants have different prices there.
    pub varies: BTreeMap<Currency, bool>,
}

/// One offer per leaf of `leaves` on `site`, in the order given, for a site's own props
/// extension on an overview page.
///
/// `from` takes, per currency, the lowest amount among the leaf's sellable variants with a price
/// there, as stored: also when one list includes tax and another does not. Of equal amounts the
/// first variant by position gives the price. A leaf that is unknown, has no active variant or is
/// on a site in no market gives an offer that is not sellable and has no prices. The number of
/// queries does not depend on the number of leaves, and an empty `leaves` runs none. The queries
/// bind one parameter per leaf, never one per variant: pass a long overview in pages of a few
/// thousand leaves at most.
///
/// # Errors
///
/// `Internal` when the database fails.
///
/// # Panics
///
/// Outside an application: call it in a request, a command, a job or `Application::scope`, as a
/// props extension is.
pub async fn offers(site: &Site, leaves: &[LeafId]) -> Result<Vec<Offer>, Error> {
    if leaves.is_empty() {
        return Ok(Vec::new());
    }
    let settings = crate::reads::settings().await?;
    let ids: Vec<Uuid> = leaves.iter().map(LeafId::as_uuid).collect();
    let Some(quote) = quote(&settings, site.handle(), &ids, oxleaf::clock::now()).await? else {
        return Ok(leaves.iter().map(|&leaf| offer(leaf, &[], &[])).collect());
    };
    let mut by_leaf: BTreeMap<Uuid, Vec<&QuotedVariant>> = BTreeMap::new();
    for quoted in &quote.variants {
        by_leaf
            .entry(quoted.variant.leaf_id)
            .or_default()
            .push(quoted);
    }
    Ok(leaves
        .iter()
        .map(|&leaf| {
            let variants = by_leaf.get(&leaf.as_uuid()).map_or(&[][..], Vec::as_slice);
            offer(leaf, &quote.market.currencies, variants)
        })
        .collect())
}

/// The offer of `leaf` in `currencies` from its active `variants`, by position.
fn offer(leaf: LeafId, currencies: &[Currency], variants: &[&QuotedVariant]) -> Offer {
    let sellable: Vec<&QuotedVariant> = variants
        .iter()
        .copied()
        .filter(|quoted| quoted.sellable)
        .collect();
    let mut from = BTreeMap::new();
    let mut varies = BTreeMap::new();
    for &currency in currencies {
        let prices: Vec<ShopPrice> = sellable
            .iter()
            .filter_map(|quoted| quoted.prices.get(&currency).copied().flatten())
            .collect();
        let lowest = prices.iter().copied().reduce(|lowest, price| {
            if price.amount < lowest.amount {
                price
            } else {
                lowest
            }
        });
        from.insert(currency, lowest);
        varies.insert(
            currency,
            prices
                .iter()
                .any(|price| Some(price.amount) != lowest.map(|lowest| lowest.amount)),
        );
    }
    Offer {
        leaf,
        sellable: !sellable.is_empty(),
        from,
        varies,
    }
}
