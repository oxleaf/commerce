//! The leaf a variant or an option belongs to.

use oxleaf::Error;
use oxleaf::id::LeafId;
use oxleaf::schema::Problem;
use oxleaf::storage::LeafSummary;

use super::OpCx;
use super::errors::{self, problem};
use crate::messages;

/// What [`purchasable_leaf`] found: why the leaf cannot have variants, and the leaf's
/// localizations it read.
#[derive(Clone, Debug)]
pub(crate) struct LeafCheck {
    /// `None` when the leaf can have variants, else the problem at the input key `leaf`.
    pub(crate) problem: Option<Problem>,
    /// Core's localizations of the leaf, one per site of its group.
    pub(crate) localizations: Vec<LeafSummary>,
}

/// Whether `leaf` can have variants: it exists, is not in the trash, and its content type is
/// purchasable. The check's `problem` is `None` when it can, and the problem at the input key
/// `leaf` when it cannot.
///
/// It reads the leaf through core's storage, which sees the framework transaction the caller runs
/// in. Core's query API needs a site and hides trashed leaves, so it could not tell a trashed leaf
/// from a missing one; [`StorageRead::localizations`](oxleaf::storage::StorageRead::localizations)
/// answers for every site of the leaf's group, trashed or not.
///
/// # Errors
///
/// `NotFound` for a leaf no site has; `Internal` when storage fails.
pub(crate) async fn purchasable_leaf(cx: &OpCx<'_>, leaf: LeafId) -> Result<LeafCheck, Error> {
    let localizations = cx.storage.localizations(leaf).await?;
    let Some(first) = localizations.first() else {
        return Err(errors::not_found("leaf", leaf));
    };

    let problem = if localizations
        .iter()
        .any(|localization| localization.trashed_in.is_some())
    {
        Some(problem("leaf", messages::LEAF_TRASHED))
    } else if !cx.settings.is_purchasable(&first.content_type) {
        Some(problem("leaf", messages::LEAF_NOT_PURCHASABLE))
    } else {
        None
    };
    Ok(LeafCheck {
        problem,
        localizations,
    })
}
