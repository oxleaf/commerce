//! `SyncLeafVariants`: the variants of a leaf follow it into the trash, out
//! of it and through its purge, and where it is live decides where they are sellable.
//!
//! The operation does not trust its input to name every leaf whose state moved: core's events name
//! only the root of what moved, and a trashed subtree's descendants are hidden from core's
//! queries. It reconciles instead. Its candidates are the leaves the change names: the leaf of a
//! publish or unpublish, the leaf of an enable or disable with the descendants it cascaded to,
//! every leaf with variants for a full reconcile, and, when a trash or a restore moved
//! descendants too (`child_count` above 0), the leaves of variants whose stored `leaf_state` it
//! can have made wrong. Each candidate with variants is read once through
//! [`StorageRead::localizations`](oxleaf::storage::StorageRead::localizations), which answers for
//! a trashed leaf too, so a repeated or late event writes what core holds now; and only the
//! variants and the rows of `commerce_leaf_sites` that differ from core are written. A second run
//! changes nothing, so a lifecycle event that reaches commerce twice is harmless.
//!
//! A change of the live state (a publish, unpublish, enable or disable) writes only the rows of
//! `commerce_leaf_sites` for its site, never a variant. Core recomputes whether a leaf is reachable
//! on a restore and on a move to another parent, and an unreachable leaf is not live: a restore
//! writes the rows of every site of its candidates besides their variants, and a move writes the
//! rows of every site of the moved leaf and of every present leaf with variants, since core names
//! only the root of the moved subtree. A full reconcile sets both the trash state of the variants
//! and the rows of every site; for a leaf core no longer has, it touches no variant and sets every
//! stored row to not live.
//!
//! A purge archives only the variants of the leaves its event names. Empty localizations are no
//! proof of a purge on their own: core also answers nothing for a leaf whose site group the
//! configuration no longer declares, and an archive is not undone when the group comes back. The
//! variants of a purged leaf's descendants stay trashed, so unsellable, until core names the purged
//! descendants.
//!
//! Each variant is written guarded on the status and leaf state it was read with, not on its
//! version, so a concurrent edit of anything else does not abort the sync; when its state itself
//! moved meanwhile, the variant is read once more. Serializing the sync with the leaf's other
//! writes waits for core's leaf lock. Until then a publish that commits while `CreateVariant` runs
//! can leave the new variant's row not live: the variant's create read the leaf before the publish,
//! and the publish's sync ran before the variant was committed. `commerce:variants-sync` repairs
//! it.

use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::id::LeafId;
use oxleaf::storage::LeafSummary;
use oxleaf_commerce_pricing::VariantId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::sellable::{SyncedSite, write_sites};
use super::{db_failed, find_variant, leaf_id, leaves_with, variants_of};
use crate::events::LeafVariantsSynced;
use crate::models::{LeafState, Variant, VariantStatus};
use crate::ops::input::{lost_race, stored_version};
use crate::ops::{OpCx, Target, changed};

/// The table of variants.
const VARIANTS: &str = "commerce_variants";

/// The input of `commerce_leaf_variants_sync`: what happened to a leaf, as a core event says it.
/// Only commerce's own principal dispatches it, from its listeners on core's lifecycle events.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SyncLeafVariants {
    pub(crate) change: LeafChange,
}

/// What happened to a leaf, by `kind`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum LeafChange {
    /// `LeafTrashed`: `leaf` went to the trash with `child_count` descendants.
    Trashed { leaf: LeafId, child_count: u32 },
    /// `LeafRestored`: `leaf` came back from the trash with `child_count` descendants.
    Restored { leaf: LeafId, child_count: u32 },
    /// `LeafPurged` or the leaf items of `TrashEmptied`: `leaves` and their descendants are gone.
    /// Only the variants of `leaves` themselves are archived.
    Purged { leaves: Vec<LeafId> },
    /// `LeafPublished`, also by the scheduler: `leaf` has a new live version on `site`.
    Published { leaf: LeafId, site: String },
    /// `LeafUnpublished`, also by the scheduler: `leaf` lost its live version on `site`.
    Unpublished { leaf: LeafId, site: String },
    /// `LeafEnabled`: `leaf` and the descendants in `cascaded` were switched on for `site`.
    Enabled {
        leaf: LeafId,
        site: String,
        cascaded: Vec<LeafId>,
    },
    /// `LeafDisabled`: `leaf` and the descendants in `cascaded` were switched off for `site`.
    Disabled {
        leaf: LeafId,
        site: String,
        cascaded: Vec<LeafId>,
    },
    /// `LeafMoved` to another parent: `leaf` and its subtree may have become reachable or
    /// unreachable on any site of its group.
    Moved { leaf: LeafId },
    /// A full reconcile: every leaf with variants, its trash state and its live state on every
    /// site of its group.
    All,
}

/// What `SyncLeafVariants` returns: the variants it changed, by SKU, and the rows of
/// `commerce_leaf_sites` it changed, by leaf and site.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct SyncedVariants {
    pub(crate) variants: Vec<SyncedVariant>,
    pub(crate) sites: Vec<SyncedSite>,
}

/// A variant `SyncLeafVariants` changed, with its new state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct SyncedVariant {
    pub(crate) id: VariantId,
    pub(crate) sku: String,
    pub(crate) status: VariantStatus,
    pub(crate) leaf_state: LeafState,
}

impl SyncLeafVariants {
    /// Checks nothing beyond the input's shape: every change is valid, also one about leaves
    /// commerce does not know.
    ///
    /// # Errors
    ///
    /// None.
    #[expect(
        clippy::unused_self,
        reason = "every operation has the same shape, with a validate method"
    )]
    pub(crate) fn validate(&self, _cx: &OpCx<'_>) -> impl Future<Output = Result<(), Error>> {
        std::future::ready(Ok(()))
    }

    /// Brings every candidate leaf with variants in step with core: a trash, restore, purge or
    /// full reconcile gives its variants the state of their leaf, each changed one at its next
    /// version; a publish, unpublish, enable or disable writes whether the leaf is live in
    /// `commerce_leaf_sites` for the change's site and touches no variant; a restore, move or full
    /// reconcile writes it for every site. Unchanged, with no audit entry and no event, when everything already is in step;
    /// otherwise one audit entry about the changed variants and sites and the event
    /// [`LeafVariantsSynced`].
    ///
    /// # Errors
    ///
    /// `StaleVersion` when a concurrent write moved a variant's state twice while it was synced;
    /// `Internal` when the database or storage fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<SyncedVariants>, Error> {
        let mut synced = Synced::default();
        for leaf in self.candidates().await? {
            let variants = variants_of(leaf).await?;
            if variants.is_empty() {
                continue;
            }
            let id = leaf_id(leaf)?;
            let localizations = cx.storage.localizations(id).await?;
            let condition = condition_of(&localizations);
            // Empty localizations without a purge that names the leaf archive nothing, but the
            // leaf is live nowhere: a full reconcile still clears its rows.
            let unproven = condition == LeafCondition::Gone && !self.change.purges(leaf);
            let sites = match self.change.sites() {
                Sites::None => Vec::new(),
                Sites::One(site) => write_sites(cx, id, &localizations, Some(site)).await?,
                Sites::All => write_sites(cx, id, &localizations, None).await?,
            };
            if !sites.is_empty() {
                synced.leaf_sites(leaf, &variants, sites);
            }
            if unproven || !self.change.syncs_variants() {
                continue;
            }
            for variant in variants {
                if let Some(written) = sync_variant(cx, variant, condition).await? {
                    synced.variant(leaf, written);
                }
            }
        }
        if synced.variants.is_empty() && synced.sites.is_empty() {
            return Ok(Outcome::unchanged(SyncedVariants::default()));
        }
        synced.outcome(cx, &self.change)
    }

    /// The leaves whose variants or rows the change can have put out of step: the leaves it
    /// names, and, when descendants moved with them, the leaves of variants whose stored
    /// `leaf_state` it can have made wrong, since core names only the root of a subtree that
    /// moved. A trash with descendants can have trashed any present leaf, a restore with
    /// descendants brought back any trashed one. A purge takes only the leaves it names; a
    /// publish or unpublish its leaf; an enable or disable its leaf and the descendants it
    /// cascaded to; a move its leaf and every present leaf with variants; a full reconcile every
    /// leaf with variants.
    async fn candidates(&self) -> Result<BTreeSet<Uuid>, Error> {
        let (named, stored): (Vec<LeafId>, &[LeafState]) = match &self.change {
            LeafChange::Trashed { leaf, child_count } => (
                vec![*leaf],
                if *child_count > 0 {
                    &[LeafState::Present]
                } else {
                    &[]
                },
            ),
            LeafChange::Restored { leaf, child_count } => (
                vec![*leaf],
                if *child_count > 0 {
                    &[LeafState::Trashed]
                } else {
                    &[]
                },
            ),
            LeafChange::Purged { leaves } => (leaves.clone(), &[]),
            LeafChange::Published { leaf, .. } | LeafChange::Unpublished { leaf, .. } => {
                (vec![*leaf], &[])
            }
            LeafChange::Enabled { leaf, cascaded, .. }
            | LeafChange::Disabled { leaf, cascaded, .. } => (
                std::iter::once(*leaf)
                    .chain(cascaded.iter().copied())
                    .collect(),
                &[],
            ),
            LeafChange::Moved { leaf } => (vec![*leaf], &[LeafState::Present]),
            LeafChange::All => (Vec::new(), &[LeafState::Present, LeafState::Trashed]),
        };
        let mut candidates: BTreeSet<Uuid> = named.iter().map(LeafId::as_uuid).collect();
        for state in stored {
            candidates.extend(leaves_with(*state).await?);
        }
        Ok(candidates)
    }
}

/// Which rows of `commerce_leaf_sites` a change writes for each candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sites<'a> {
    /// None.
    None,
    /// The row of this site.
    One(&'a str),
    /// The row of every site of the leaf's group.
    All,
}

impl LeafChange {
    /// Whether the change is a purge that names `leaf`, the only proof that `leaf` is gone.
    fn purges(&self, leaf: Uuid) -> bool {
        matches!(self, LeafChange::Purged { leaves } if leaves.iter().any(|named| named.as_uuid() == leaf))
    }

    /// Whether the change can move the state of variants: a trash, restore, purge or full
    /// reconcile. A change of the live state or a move touches only `commerce_leaf_sites`.
    const fn syncs_variants(&self) -> bool {
        matches!(
            self,
            LeafChange::Trashed { .. }
                | LeafChange::Restored { .. }
                | LeafChange::Purged { .. }
                | LeafChange::All
        )
    }

    /// The rows of `commerce_leaf_sites` the change writes for each candidate.
    fn sites(&self) -> Sites<'_> {
        match self {
            LeafChange::Trashed { .. } | LeafChange::Purged { .. } => Sites::None,
            LeafChange::Published { site, .. }
            | LeafChange::Unpublished { site, .. }
            | LeafChange::Enabled { site, .. }
            | LeafChange::Disabled { site, .. } => Sites::One(site),
            LeafChange::Restored { .. } | LeafChange::Moved { .. } | LeafChange::All => Sites::All,
        }
    }

    /// The change's `kind`, which the audit details name.
    const fn name(&self) -> &'static str {
        match self {
            LeafChange::Trashed { .. } => "trashed",
            LeafChange::Restored { .. } => "restored",
            LeafChange::Purged { .. } => "purged",
            LeafChange::Published { .. } => "published",
            LeafChange::Unpublished { .. } => "unpublished",
            LeafChange::Enabled { .. } => "enabled",
            LeafChange::Disabled { .. } => "disabled",
            LeafChange::Moved { .. } => "moved",
            LeafChange::All => "all",
        }
    }
}

/// What a sync changed so far: the variants, the rows of `commerce_leaf_sites`,
/// and the variants of each leaf whose rows changed, which the audit label names.
#[derive(Default)]
struct Synced {
    variants: Vec<SyncedVariant>,
    sites: Vec<SyncedSite>,
    labelled: BTreeMap<String, Uuid>,
    leaves: BTreeSet<Uuid>,
}

impl Synced {
    /// `variant` of `leaf` changed.
    fn variant(&mut self, leaf: Uuid, variant: SyncedVariant) {
        self.leaves.insert(leaf);
        self.labelled.insert(variant.sku.clone(), variant.id.0);
        self.variants.push(variant);
    }

    /// The rows `sites` of `leaf`, whose variants are `variants`, changed.
    fn leaf_sites(&mut self, leaf: Uuid, variants: &[Variant], sites: Vec<SyncedSite>) {
        self.leaves.insert(leaf);
        self.labelled.extend(
            variants
                .iter()
                .map(|variant| (variant.sku.clone(), variant.id)),
        );
        self.sites.extend(sites);
    }

    /// The changed outcome of `change`: the audit entry names the changed leaves, variants and
    /// sites, its target the one variant it is about or none, its label the SKUs; the event names
    /// the leaves and the changed variants.
    fn outcome(
        mut self,
        cx: &OpCx<'_>,
        change: &LeafChange,
    ) -> Result<Outcome<SyncedVariants>, Error> {
        self.variants.sort_by(|a, b| a.sku.cmp(&b.sku));
        let leaves = self
            .leaves
            .into_iter()
            .map(leaf_id)
            .collect::<Result<Vec<_>, _>>()?;
        let variants = self.variants;
        let id = match self.labelled.values().collect::<Vec<_>>().as_slice() {
            [only] => Some(**only),
            _ => None,
        };
        let label = self
            .labelled
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        let details = json!({
            "change": change.name(),
            "leaves": leaves,
            "variants": variants,
            "sites": self.sites,
        });
        let event = LeafVariantsSynced {
            meta: cx.event_meta(),
            leaves,
            variants: variants.iter().map(|variant| variant.id).collect(),
        };
        Ok(changed(
            SyncedVariants {
                variants,
                sites: self.sites,
            },
            Target::Variant,
            id,
            label,
            details,
            event,
        ))
    }
}

/// Where a leaf is, as core's storage tells.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeafCondition {
    /// In the tree on every site of its group.
    Present,
    /// In a trash item, its own or an ancestor's.
    Trashed,
    /// Purged: no site has it anymore.
    Gone,
}

/// Where a leaf with core's `localizations` is: [`LeafCondition::Trashed`] when any of its sites
/// has it in a trash item, so that a descendant trashed on its own before its ancestor stays
/// trashed when the ancestor comes back.
fn condition_of(localizations: &[LeafSummary]) -> LeafCondition {
    if localizations.is_empty() {
        LeafCondition::Gone
    } else if localizations
        .iter()
        .any(|localization| localization.trashed_in.is_some())
    {
        LeafCondition::Trashed
    } else {
        LeafCondition::Present
    }
}

/// The status and leaf state a variant now at `current` must get when its leaf is `condition`,
/// or `None` when it has them. Only a purge touches the status.
fn target(
    current: (VariantStatus, LeafState),
    condition: LeafCondition,
) -> Option<(VariantStatus, LeafState)> {
    let (status, _) = current;
    let wanted = match condition {
        LeafCondition::Present => (status, LeafState::Present),
        LeafCondition::Trashed => (status, LeafState::Trashed),
        LeafCondition::Gone => (VariantStatus::Archived, LeafState::Trashed),
    };
    (wanted != current).then_some(wanted)
}

/// Gives `variant` the state its leaf's `condition` asks for, or `None` when it has it. When a
/// concurrent write moved the variant's status or leaf state since it was read, it is read once
/// more and synced from there.
///
/// # Errors
///
/// `StaleVersion` when its state moved again; `NotFound` when it is gone; `Internal` when the
/// database fails.
async fn sync_variant(
    cx: &OpCx<'_>,
    variant: Variant,
    condition: LeafCondition,
) -> Result<Option<SyncedVariant>, Error> {
    let Some(wanted) = target((variant.status, variant.leaf_state), condition) else {
        return Ok(None);
    };
    if write(cx, &variant, wanted).await? {
        return Ok(Some(synced(variant, wanted)));
    }
    let reread = find_variant(variant.id).await?;
    let Some(wanted) = target((reread.status, reread.leaf_state), condition) else {
        return Ok(None);
    };
    if write(cx, &reread, wanted).await? {
        return Ok(Some(synced(reread, wanted)));
    }
    let read = stored_version(reread.version)?;
    Err(lost_race(VARIANTS, "variant", reread.id, read).await)
}

/// Gives `variant` the status and leaf state `wanted` and its next version, as the operation's
/// actor at its now, when it still has the status and leaf state it was read with; its prices
/// stay. Whether it was written.
///
/// # Errors
///
/// `Internal` when the database fails.
async fn write(
    cx: &OpCx<'_>,
    variant: &Variant,
    (status, leaf_state): (VariantStatus, LeafState),
) -> Result<bool, Error> {
    let written = db::table(VARIANTS)
        .filter(
            col("id").eq(variant.id)
                & col("status").eq(variant.status)
                & col("leaf_state").eq(variant.leaf_state),
        )
        .update(values! {
            status: status,
            leaf_state: leaf_state,
            version: db::raw!("version + 1"),
            updated_at: cx.now,
            updated_by_kind: cx.updated_by_kind(),
            updated_by_id: cx.updated_by_id(),
        })
        .await
        .map_err(db_failed)?;
    Ok(written > 0)
}

/// What the sync reports about `variant`, written with `status` and `leaf_state`.
fn synced(variant: Variant, (status, leaf_state): (VariantStatus, LeafState)) -> SyncedVariant {
    SyncedVariant {
        id: VariantId(variant.id),
        sku: variant.sku,
        status,
        leaf_state,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATUSES: [VariantStatus; 3] = [
        VariantStatus::Active,
        VariantStatus::Inactive,
        VariantStatus::Archived,
    ];

    #[test]
    fn a_present_leaf_makes_its_variants_present_and_keeps_their_status() {
        for status in STATUSES {
            assert_eq!(
                target((status, LeafState::Trashed), LeafCondition::Present),
                Some((status, LeafState::Present)),
                "{status:?}"
            );
            assert_eq!(
                target((status, LeafState::Present), LeafCondition::Present),
                None,
                "{status:?}"
            );
        }
    }

    #[test]
    fn a_trashed_leaf_makes_its_variants_trashed_and_keeps_their_status() {
        for status in STATUSES {
            assert_eq!(
                target((status, LeafState::Present), LeafCondition::Trashed),
                Some((status, LeafState::Trashed)),
                "{status:?}"
            );
            assert_eq!(
                target((status, LeafState::Trashed), LeafCondition::Trashed),
                None,
                "{status:?}"
            );
        }
    }

    #[test]
    fn a_purged_leaf_archives_its_variants_and_leaves_them_trashed() {
        for status in [VariantStatus::Active, VariantStatus::Inactive] {
            for leaf_state in [LeafState::Present, LeafState::Trashed] {
                assert_eq!(
                    target((status, leaf_state), LeafCondition::Gone),
                    Some((VariantStatus::Archived, LeafState::Trashed)),
                    "{status:?} {leaf_state:?}"
                );
            }
        }
        assert_eq!(
            target(
                (VariantStatus::Archived, LeafState::Present),
                LeafCondition::Gone
            ),
            Some((VariantStatus::Archived, LeafState::Trashed))
        );
        assert_eq!(
            target(
                (VariantStatus::Archived, LeafState::Trashed),
                LeafCondition::Gone
            ),
            None
        );
    }

    fn every_change() -> Vec<LeafChange> {
        let leaf = LeafId::from_uuid(Uuid::from_u128(1)).expect("a leaf id");
        let site = "demo-en".to_owned();
        vec![
            LeafChange::Trashed {
                leaf,
                child_count: 0,
            },
            LeafChange::Restored {
                leaf,
                child_count: 0,
            },
            LeafChange::Purged { leaves: vec![leaf] },
            LeafChange::Published {
                leaf,
                site: site.clone(),
            },
            LeafChange::Unpublished {
                leaf,
                site: site.clone(),
            },
            LeafChange::Enabled {
                leaf,
                site: site.clone(),
                cascaded: vec![],
            },
            LeafChange::Disabled {
                leaf,
                site,
                cascaded: vec![],
            },
            LeafChange::Moved { leaf },
            LeafChange::All,
        ]
    }

    #[test]
    fn each_change_names_its_kind() {
        let names: Vec<&str> = every_change().iter().map(LeafChange::name).collect();

        assert_eq!(
            names,
            [
                "trashed",
                "restored",
                "purged",
                "published",
                "unpublished",
                "enabled",
                "disabled",
                "moved",
                "all"
            ]
        );
    }

    #[test]
    fn each_change_writes_its_sites_and_only_a_trash_state_change_its_variants() {
        let changes = every_change();
        let scopes: Vec<(bool, Sites<'_>)> = changes
            .iter()
            .map(|change| (change.syncs_variants(), change.sites()))
            .collect();

        assert_eq!(
            scopes,
            [
                (true, Sites::None),
                (true, Sites::All),
                (true, Sites::None),
                (false, Sites::One("demo-en")),
                (false, Sites::One("demo-en")),
                (false, Sites::One("demo-en")),
                (false, Sites::One("demo-en")),
                (false, Sites::All),
                (true, Sites::All),
            ]
        );
    }
}
