//! `SyncLeafVariants` (spec `catalog.md` 13): the variants of a leaf follow it into the trash, out
//! of it and through its purge.
//!
//! The operation does not trust its input to name every leaf whose state moved: core's events name
//! only the root of what moved, a trashed subtree's descendants are hidden from core's queries,
//! and a purge removes the rows of a whole lineage. It reconciles instead. Its candidates are the
//! leaves the change names and the leaves of variants whose stored `leaf_state` the change can
//! have made wrong; each candidate with variants is read once through
//! [`StorageRead::localizations`](oxleaf::storage::StorageRead::localizations), which answers for
//! a trashed leaf too and for a purged one with nothing; and only the variants whose state differs
//! from the leaf's are written. A second run changes nothing, so a lifecycle event that reaches
//! commerce twice is harmless.

use std::collections::BTreeSet;

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::id::LeafId;
use oxleaf_commerce_pricing::VariantId;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{db_failed, leaf_id, leaves_with, next_version, variants_of};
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
    /// `LeafRestored`: `leaf` came back from the trash with its descendants.
    Restored { leaf: LeafId },
    /// `LeafPurged` or the leaf items of `TrashEmptied`: `leaves` and their descendants are gone.
    Purged { leaves: Vec<LeafId> },
}

/// What `SyncLeafVariants` returns: the variants it changed, by SKU.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct SyncedVariants {
    pub(crate) variants: Vec<SyncedVariant>,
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
        reason = "every operation has the shape of spec 2.1, a validate method"
    )]
    pub(crate) fn validate(&self, _cx: &OpCx<'_>) -> impl Future<Output = Result<(), Error>> {
        std::future::ready(Ok(()))
    }

    /// Gives every variant of a candidate leaf the state of its leaf, each changed one at its
    /// next version. Unchanged, with no audit entry and no event, when every variant already has
    /// it; otherwise one audit entry about the changed variants and the event
    /// [`LeafVariantsSynced`].
    ///
    /// # Errors
    ///
    /// `StaleVersion` or `NotFound` when a concurrent write changed a variant meanwhile;
    /// `Internal` when the database or storage fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<SyncedVariants>, Error> {
        let mut synced: Vec<(Uuid, SyncedVariant)> = Vec::new();
        for leaf in self.candidates().await? {
            let variants = variants_of(leaf).await?;
            if variants.is_empty() {
                continue;
            }
            let condition = condition_of(cx, leaf_id(leaf)?).await?;
            for variant in variants {
                if let Some(wanted) = target((variant.status, variant.leaf_state), condition) {
                    synced.push((leaf, write(cx, variant, wanted).await?));
                }
            }
        }
        if synced.is_empty() {
            return Ok(Outcome::unchanged(SyncedVariants::default()));
        }

        synced.sort_by(|(_, a), (_, b)| a.sku.cmp(&b.sku));
        let leaves: BTreeSet<Uuid> = synced.iter().map(|(leaf, _)| *leaf).collect();
        let leaves = leaves
            .into_iter()
            .map(leaf_id)
            .collect::<Result<Vec<_>, _>>()?;
        let variants: Vec<SyncedVariant> = synced.into_iter().map(|(_, variant)| variant).collect();
        let id = match variants.as_slice() {
            [only] => Some(only.id.0),
            _ => None,
        };
        let label = variants
            .iter()
            .map(|variant| variant.sku.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let details = json!({
            "change": self.change.name(),
            "leaves": leaves,
            "variants": variants,
        });
        let event = LeafVariantsSynced {
            meta: cx.event_meta(),
            leaves,
            variants: variants.iter().map(|variant| variant.id).collect(),
        };
        Ok(changed(
            SyncedVariants { variants },
            Target::Variant,
            id,
            label,
            details,
            event,
        ))
    }

    /// The leaves whose variants the change can have put out of step: the leaves it names, and
    /// the leaves of variants whose stored `leaf_state` it can have made wrong, since core names
    /// only the root of a subtree that moved. A trash with descendants can have trashed any
    /// present leaf; a restore can have brought back, and a purge removed, any trashed one.
    async fn candidates(&self) -> Result<BTreeSet<Uuid>, Error> {
        let (named, stored) = match &self.change {
            LeafChange::Trashed { leaf, child_count } => (
                vec![*leaf],
                (*child_count > 0).then_some(LeafState::Present),
            ),
            LeafChange::Restored { leaf } => (vec![*leaf], Some(LeafState::Trashed)),
            LeafChange::Purged { leaves } => (leaves.clone(), Some(LeafState::Trashed)),
        };
        let mut candidates: BTreeSet<Uuid> = named.iter().map(LeafId::as_uuid).collect();
        if let Some(state) = stored {
            candidates.extend(leaves_with(state).await?);
        }
        Ok(candidates)
    }
}

impl LeafChange {
    /// The change's `kind`, which the audit details name.
    const fn name(&self) -> &'static str {
        match self {
            LeafChange::Trashed { .. } => "trashed",
            LeafChange::Restored { .. } => "restored",
            LeafChange::Purged { .. } => "purged",
        }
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

/// Where `leaf` is: [`LeafCondition::Trashed`] when any of its sites has it in a trash item, so
/// that a descendant trashed on its own before its ancestor stays trashed when the ancestor
/// comes back.
async fn condition_of(cx: &OpCx<'_>, leaf: LeafId) -> Result<LeafCondition, Error> {
    let localizations = cx.storage.localizations(leaf).await?;
    Ok(if localizations.is_empty() {
        LeafCondition::Gone
    } else if localizations
        .iter()
        .any(|localization| localization.trashed_in.is_some())
    {
        LeafCondition::Trashed
    } else {
        LeafCondition::Present
    })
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

/// Gives `variant` the status and leaf state `wanted` at its next version, as the operation's
/// actor at its now; its prices stay.
///
/// # Errors
///
/// `StaleVersion` or `NotFound` when a concurrent write moved or deleted it since it was read;
/// `Internal` when the database fails.
async fn write(
    cx: &OpCx<'_>,
    variant: Variant,
    (status, leaf_state): (VariantStatus, LeafState),
) -> Result<SyncedVariant, Error> {
    let written = db::table(VARIANTS)
        .filter(col("id").eq(variant.id) & col("version").eq(variant.version))
        .update(values! {
            status: status,
            leaf_state: leaf_state,
            version: next_version(variant.version)?,
            updated_at: cx.now,
            updated_by_kind: cx.updated_by_kind(),
            updated_by_id: cx.updated_by_id(),
        })
        .await
        .map_err(db_failed)?;
    if written == 0 {
        let read = stored_version(variant.version)?;
        return Err(lost_race(VARIANTS, "variant", variant.id, read).await);
    }
    Ok(SyncedVariant {
        id: VariantId(variant.id),
        sku: variant.sku,
        status,
        leaf_state,
    })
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
}
