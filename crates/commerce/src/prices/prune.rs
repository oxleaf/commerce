//! `PruneMarkets` (spec `catalog.md` 7.2 rule 8): cleans up the price lists of markets the site's
//! configuration no longer has. A list whose markets are all gone is deleted with its prices; a
//! list that keeps another market only loses the removed ones.
//!
//! Nothing prunes by itself: a market that is renamed, mistyped or left out for a moment would
//! otherwise lose its prices on the next deploy. A person runs `commerce:markets-prune`, which
//! shows the plan with `--dry-run` ([`prune_plan`]) and otherwise dispatches this action as
//! commerce (decided 2026-12-11).

use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf_commerce_pricing::PriceListId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::lock_list;
use crate::catalog::{db_failed, next_version};
use crate::events::MarketsPruned;
use crate::markets::CommerceSettings;
use crate::models::{PriceList, PriceListMarket};
use crate::ops::{OpCx, Target, changed};

/// The input of `commerce_markets_prune`: it takes no fields.
#[derive(Clone, Debug, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PruneMarkets {}

/// What `PruneMarkets` changes, or would change: the stored market handles the configuration no
/// longer has, the lists deleted because all their markets are gone, and the lists that only lose
/// a removed market, each by handle and sorted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct PrunedMarkets {
    pub(crate) markets: Vec<String>,
    pub(crate) deleted: Vec<String>,
    pub(crate) changed: Vec<String>,
}

/// A list the prune touches.
struct Affected {
    list: PriceList,
    /// Whether all its markets are removed, so the list is deleted.
    delete: bool,
}

/// What a prune would change now: [`PrunedMarkets`] for `--dry-run`. It writes nothing.
///
/// # Errors
///
/// `Internal` when the database fails.
pub(crate) async fn prune_plan(settings: &CommerceSettings) -> Result<PrunedMarkets, Error> {
    let (removed, affected) = affected(settings).await?;
    Ok(summary(removed, &affected))
}

/// The removed market handles and the lists on them, by handle.
async fn affected(settings: &CommerceSettings) -> Result<(BTreeSet<String>, Vec<Affected>), Error> {
    let rows: Vec<PriceListMarket> = db::table("commerce_price_list_markets")
        .use_write_connection()
        .get()
        .await
        .map_err(db_failed)?;
    let mut markets_of: BTreeMap<Uuid, Vec<String>> = BTreeMap::new();
    for row in rows {
        markets_of
            .entry(row.price_list_id)
            .or_default()
            .push(row.market);
    }
    let is_removed = |market: &String| settings.market(market).is_none();
    let removed: BTreeSet<String> = markets_of
        .values()
        .flatten()
        .filter(|m| is_removed(m))
        .cloned()
        .collect();
    let touched: Vec<Uuid> = markets_of
        .iter()
        .filter(|(_, markets)| markets.iter().any(is_removed))
        .map(|(id, _)| *id)
        .collect();
    if touched.is_empty() {
        return Ok((removed, Vec::new()));
    }
    let lists = PriceList::query()
        .use_write_connection()
        .filter(PriceList::id.is_in(&touched))
        .order_by(PriceList::handle.asc())
        .get()
        .await
        .map_err(db_failed)?;
    let affected = lists
        .into_iter()
        .map(|list| {
            let delete = markets_of
                .get(&list.id)
                .is_some_and(|markets| markets.iter().all(is_removed));
            Affected { list, delete }
        })
        .collect();
    Ok((removed, affected))
}

/// The summary of a prune of `affected`.
fn summary(removed: BTreeSet<String>, affected: &[Affected]) -> PrunedMarkets {
    let handles = |delete: bool| {
        affected
            .iter()
            .filter(|touched| touched.delete == delete)
            .map(|touched| touched.list.handle.clone())
            .collect()
    };
    PrunedMarkets {
        markets: removed.into_iter().collect(),
        deleted: handles(true),
        changed: handles(false),
    }
}

impl PruneMarkets {
    /// Checks nothing: the action has no input.
    ///
    /// # Errors
    ///
    /// None.
    #[expect(
        clippy::unused_async,
        clippy::unused_async_trait_impl,
        reason = "every validate is async, as the actions call it"
    )]
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        Ok(())
    }

    /// Deletes the lists whose markets are all removed, with their prices (the foreign keys
    /// cascade), and removes the removed markets from the other lists, raising their version.
    /// Each touched list is locked first (7.2 rule 7). Without a removed market the prune is
    /// unchanged, with no audit entry.
    ///
    /// The audit target is the price lists, with no id and the removed markets as label; its
    /// details are the [`PrunedMarkets`].
    ///
    /// # Errors
    ///
    /// `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<PrunedMarkets>, Error> {
        let (removed, affected) = affected(cx.settings).await?;
        if affected.is_empty() {
            return Ok(Outcome::unchanged(summary(removed, &affected)));
        }
        let removed_markets: Vec<&str> = removed.iter().map(String::as_str).collect();
        for touched in &affected {
            let list = lock_list(touched.list.id).await?;
            if touched.delete {
                db::table("commerce_price_lists")
                    .filter(col("id").eq(list.id))
                    .delete()
                    .await
                    .map_err(db_failed)?;
                continue;
            }
            db::table("commerce_price_list_markets")
                .filter(col("price_list_id").eq(list.id) & col("market").is_in(&removed_markets))
                .delete()
                .await
                .map_err(db_failed)?;
            db::table("commerce_price_lists")
                .filter(col("id").eq(list.id))
                .update(values! {
                    version: next_version(list.version)?,
                    updated_at: cx.now,
                    updated_by_kind: cx.updated_by_kind(),
                    updated_by_id: cx.updated_by_id(),
                })
                .await
                .map_err(db_failed)?;
        }
        let ids = |delete: bool| {
            affected
                .iter()
                .filter(|touched| touched.delete == delete)
                .map(|touched| PriceListId(touched.list.id))
                .collect()
        };
        let event = MarketsPruned {
            meta: cx.event_meta(),
            markets: removed.iter().cloned().collect(),
            deleted: ids(true),
            changed: ids(false),
        };
        let output = summary(removed, &affected);
        let label = output.markets.join(", ");
        let details = json!({
            "markets": output.markets,
            "deleted": output.deleted,
            "changed": output.changed,
        });
        Ok(changed(
            output,
            Target::PriceList,
            None,
            label,
            details,
            event,
        ))
    }
}
