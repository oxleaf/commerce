//! Where a variant is sellable: the one place that holds the rule.
//!
//! A variant is sellable on a site when its `status` is `active`, its `leaf_state` is `present`,
//! the site is a site of a market, and its leaf is live there. It is sellable in a market when it
//! is sellable on a site of that market, and sellable without a site or market when it is
//! sellable on a site of any configured market. A site that is in no market sells nothing.
//!
//! Whether a leaf is live on a site is read from `commerce_leaf_sites`, which holds it per leaf
//! with variants and per site of the leaf's group, so a read never asks core per row. The rows are
//! written by [`write_sites`] from core's localizations, inside commerce's own actions.

use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, Condition, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::editorial::Status;
use oxleaf::id::LeafId;
use oxleaf::storage::LeafSummary;
use serde::Serialize;

use super::{Variants, db_failed};
use crate::markets::{CommerceSettings, ConfiguredMarket};
use crate::models::{LeafState, Variant, VariantStatus};
use crate::ops::OpCx;

/// The table of whether each leaf with variants is live on each site of its group.
const LEAF_SITES: &str = "commerce_leaf_sites";

/// Whether the localization `summary` is live: enabled on its site with every ancestor, and with
/// a live version. A live leaf with a scheduled publish pending is live; a draft, a scheduled first
/// publish and a disabled localization are not.
pub(crate) fn live(summary: &LeafSummary) -> bool {
    summary.status != Status::Disabled && summary.has_live
}

/// A row of `commerce_leaf_sites` that [`write_sites`] changed, with its new value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct SyncedSite {
    pub(crate) leaf: LeafId,
    pub(crate) site: String,
    pub(crate) live: bool,
}

/// Whether `leaf` has rows in `commerce_leaf_sites`.
///
/// # Errors
///
/// `Internal` when the database fails.
pub(crate) async fn has_sites(leaf: LeafId) -> Result<bool, Error> {
    db::table(LEAF_SITES)
        .use_write_connection()
        .filter(col("leaf_id").eq(leaf.as_uuid()))
        .exists()
        .await
        .map_err(db_failed)
}

/// Writes whether `leaf` is live on each site of `localizations`, core's localizations of the
/// leaf, or only on the site `only` when given, at the operation's now. Without `only`, a stored
/// row of a site that `localizations` does not name is set to not live: the leaf is live nowhere
/// core does not answer for. Only the rows that differ from core are written; they are returned in
/// the order of `localizations`, then the cleared rows by site.
///
/// # Errors
///
/// `Internal` when the database fails.
pub(crate) async fn write_sites(
    cx: &OpCx<'_>,
    leaf: LeafId,
    localizations: &[LeafSummary],
    only: Option<&str>,
) -> Result<Vec<SyncedSite>, Error> {
    let stored: Vec<(String, bool)> = db::table(LEAF_SITES)
        .use_write_connection()
        .select(["site", "live"])
        .filter(col("leaf_id").eq(leaf.as_uuid()))
        .get()
        .await
        .map_err(db_failed)?;
    let stored: BTreeMap<String, bool> = stored.into_iter().collect();
    let mut changed: Vec<SyncedSite> = localizations
        .iter()
        .filter(|summary| only.is_none_or(|site| summary.site == site))
        .map(|summary| SyncedSite {
            leaf,
            site: summary.site.clone(),
            live: live(summary),
        })
        .filter(|site| stored.get(&site.site) != Some(&site.live))
        .collect();
    if only.is_none() {
        changed.extend(
            stored
                .iter()
                .filter(|&(site, &live)| {
                    live && !localizations.iter().any(|summary| &summary.site == site)
                })
                .map(|(site, _)| SyncedSite {
                    leaf,
                    site: site.clone(),
                    live: false,
                }),
        );
    }
    if changed.is_empty() {
        return Ok(changed);
    }
    let rows: Vec<_> = changed
        .iter()
        .map(|site| {
            values! {
                leaf_id: leaf.as_uuid(),
                site: site.site.as_str(),
                live: site.live,
                updated_at: cx.now,
            }
        })
        .collect();
    db::table(LEAF_SITES)
        .upsert(rows, ["leaf_id", "site"], ["live", "updated_at"])
        .await
        .map_err(db_failed)?;
    Ok(changed)
}

/// Where a variant's sellability is asked: on one site, in one market or in any market.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Where<'a> {
    /// On the site with this handle; nowhere when the site is in no market.
    Site(&'a str),
    /// On any site of this market.
    Market(&'a ConfiguredMarket),
    /// On any site of any configured market.
    AnyMarket,
}

impl<'a> Where<'a> {
    /// On `site` when given, else in any market.
    pub(crate) fn of(site: Option<&'a str>) -> Where<'a> {
        site.map_or(Where::AnyMarket, Where::Site)
    }

    /// The sites a variant can be sold on here, under `settings`.
    fn sites(self, settings: &'a CommerceSettings) -> Vec<&'a str> {
        match self {
            Where::Site(site) => settings
                .market_of_site(site)
                .map(|_| vec![site])
                .unwrap_or_default(),
            Where::Market(market) => market.sites.iter().map(String::as_str).collect(),
            Where::AnyMarket => settings
                .markets()
                .iter()
                .flat_map(|market| market.sites.iter().map(String::as_str))
                .collect(),
        }
    }

    /// The condition on `commerce_variants` that holds for the variants sellable here: active,
    /// with their leaf present, and with a live row of their leaf on one of the sites. No variant
    /// matches when there is no such site.
    pub(crate) fn condition(self, settings: &CommerceSettings) -> Condition {
        let live_here = db::table(LEAF_SITES).filter(
            col("commerce_leaf_sites.leaf_id").eq(col("commerce_variants.leaf_id"))
                & col("commerce_leaf_sites.live").eq(true)
                & col("commerce_leaf_sites.site").is_in(self.sites(settings)),
        );
        Variant::status.eq(VariantStatus::Active)
            & Variant::leaf_state.eq(LeafState::Present)
            & db::exists(live_here)
    }

    /// Whether the variant `id` is sellable here.
    ///
    /// # Errors
    ///
    /// `Internal` when the database fails.
    pub(crate) async fn sellable(
        self,
        settings: &CommerceSettings,
        id: Uuid,
    ) -> Result<bool, Error> {
        Ok(self
            .sellable_among(settings, Variants::Ids(&[id]))
            .await?
            .contains(&id))
    }

    /// Which of the variants `variants` are sellable here.
    ///
    /// # Errors
    ///
    /// `Internal` when the database fails.
    pub(crate) async fn sellable_among(
        self,
        settings: &CommerceSettings,
        variants: Variants<'_>,
    ) -> Result<BTreeSet<Uuid>, Error> {
        let sellable: Vec<Uuid> = Variant::query()
            .use_write_connection()
            .filter(variants.condition("commerce_variants.id") & self.condition(settings))
            .pluck(Variant::id)
            .await
            .map_err(db_failed)?;
        Ok(sellable.into_iter().collect())
    }
}
