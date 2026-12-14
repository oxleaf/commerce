//! The variants follow their leaf (spec `catalog.md` 13): each of core's lifecycle events becomes
//! one dispatch of [`SyncLeafVariants`] as commerce's own principal (core `actions.md` 3.5 rule
//! 5), which writes commerce's tables.
//!
//! The listeners run inline after core's commit, so the variants are in step when core's dispatch
//! returns. A failed sync is reported through the framework's error reporting and not returned to
//! the bus, which would skip every later listener of the event, the site's and other extensions'
//! included. Core's dispatch stays as it was, and the variants stay out of step until the next
//! lifecycle event of their leaf.

use laravel::event::{Event, listener};
use oxleaf::action::events::{LeafPurged, LeafRestored, LeafTrashed, TrashEmptied};
use oxleaf::action::{Dispatcher, Principal};
use oxleaf::editorial::TrashKind;
use oxleaf::id::LeafId;

use crate::Commerce;
use crate::catalog::lifecycle::{LeafChange, SyncLeafVariants};

/// `LeafTrashed`: the variants of the leaf and of the descendants that went with it are trashed.
#[listener]
pub(crate) async fn sync_trashed(event: Event<LeafTrashed>) -> laravel::Result<()> {
    sync(LeafChange::Trashed {
        leaf: event.leaf,
        child_count: event.child_count,
    })
    .await
}

/// `LeafRestored`: the variants of the leaf and of the descendants that came back with it are
/// present again.
#[listener]
pub(crate) async fn sync_restored(event: Event<LeafRestored>) -> laravel::Result<()> {
    sync(LeafChange::Restored {
        leaf: event.leaf,
        child_count: event.child_count,
    })
    .await
}

/// `LeafPurged`: the variants of the leaf are archived; those of its descendants stay trashed
/// until core names them (N-21).
#[listener]
pub(crate) async fn sync_purged(event: Event<LeafPurged>) -> laravel::Result<()> {
    sync(LeafChange::Purged {
        leaves: vec![event.leaf],
    })
    .await
}

/// `TrashEmptied`: the variants of each purged leaf item are archived, in one sync. A trash without leaf items, only assets, dispatches nothing; a nil leaf id is
/// reported and dispatches nothing.
#[listener]
pub(crate) async fn sync_emptied(event: Event<TrashEmptied>) -> laravel::Result<()> {
    let leaves = match event
        .items
        .iter()
        .filter(|item| item.kind == TrashKind::Leaf)
        .map(|item| LeafId::from_uuid(item.id))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(leaves) => leaves,
        Err(error) => {
            laravel::report(error);
            return Ok(());
        }
    };
    if leaves.is_empty() {
        return Ok(());
    }
    sync(LeafChange::Purged { leaves }).await
}

/// Dispatches `SyncLeafVariants` with `change` as commerce's own principal. The error of the
/// dispatcher's resolution or of the sync is reported, never returned, so the bus still runs the
/// event's later listeners.
async fn sync(change: LeafChange) -> laravel::Result<()> {
    let synced = async {
        let dispatcher = laravel::resolve::<Dispatcher>().await?;
        dispatcher
            .dispatch(
                &Principal::extension::<Commerce>(),
                SyncLeafVariants { change },
            )
            .await?;
        Ok::<(), laravel::Error>(())
    };
    if let Err(error) = synced.await {
        laravel::report(error);
    }
    Ok(())
}
