//! The leaf a variant or an option belongs to (spec `catalog.md` 5.2, rule 1).

use oxleaf::Error;
use oxleaf::id::LeafId;
use oxleaf::schema::Problem;

use super::OpCx;
use super::errors::{self, problem};
use crate::messages;

/// Whether `leaf` can have variants: it exists, is not in the trash, and its content type is
/// purchasable. `Ok(None)` when it can, `Ok(Some(problem))` at the input key `leaf` when it
/// cannot.
///
/// It reads the leaf through core's storage, which sees the framework transaction the caller runs
/// in. Core's query API needs a site and hides trashed leaves, so it could not tell a trashed leaf
/// from a missing one; [`StorageRead::localizations`](oxleaf::storage::StorageRead::localizations)
/// answers for every site of the leaf's group, trashed or not.
///
/// # Errors
///
/// `NotFound` for a leaf no site has; `Internal` when storage fails.
pub(crate) async fn purchasable_leaf(
    cx: &OpCx<'_>,
    leaf: LeafId,
) -> Result<Option<Problem>, Error> {
    let localizations = cx.storage.localizations(leaf).await?;
    let Some(first) = localizations.first() else {
        return Err(errors::not_found("leaf", leaf));
    };

    if localizations
        .iter()
        .any(|localization| localization.trashed_in.is_some())
    {
        return Ok(Some(problem("leaf", messages::LEAF_TRASHED)));
    }
    if !cx.settings.is_purchasable(&first.content_type) {
        return Ok(Some(problem("leaf", messages::LEAF_NOT_PURCHASABLE)));
    }
    Ok(None)
}
