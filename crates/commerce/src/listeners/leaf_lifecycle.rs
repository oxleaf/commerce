//! The variants follow their leaf: each of core's lifecycle events, a publish or unpublish by the
//! scheduler included, becomes one dispatch of
//! [`SyncLeafVariants`] as commerce's own principal, which writes commerce's tables.
//!
//! The listeners run inline after core's commit, so the variants are in step when core's dispatch
//! returns. A failed sync is reported through the framework's error reporting and not returned to
//! the bus, which would skip every later listener of the event, the site's and other extensions'
//! included. Core's dispatch stays as it was, and the variants stay out of step until the next
//! lifecycle event of their leaf.

use laravel::event::{Event, listener};
use oxleaf::action::events::{
    LeafDisabled, LeafEnabled, LeafMoved, LeafPublished, LeafPurged, LeafRestored, LeafTrashed,
    LeafUnpublished, TrashEmptied,
};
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
/// present again, and sellable where core finds the leaf reachable and live.
#[listener]
pub(crate) async fn sync_restored(event: Event<LeafRestored>) -> laravel::Result<()> {
    sync(LeafChange::Restored {
        leaf: event.leaf,
        child_count: event.child_count,
    })
    .await
}

/// `LeafPurged`: the variants of the leaf are archived; those of its descendants stay trashed
/// until core names them.
#[listener]
pub(crate) async fn sync_purged(event: Event<LeafPurged>) -> laravel::Result<()> {
    sync(LeafChange::Purged {
        leaves: vec![event.leaf],
    })
    .await
}

/// `TrashEmptied`: the variants of each purged leaf item are archived, in one sync. A trash
/// without leaf items, only assets, dispatches nothing; a nil leaf id is reported and dispatches
/// nothing.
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

/// `LeafPublished`: the leaf is live on the event's site, so its variants are sellable there.
#[listener]
pub(crate) async fn sync_published(event: Event<LeafPublished>) -> laravel::Result<()> {
    sync(LeafChange::Published {
        leaf: event.leaf,
        site: event.site.clone(),
    })
    .await
}

/// `LeafUnpublished`: the leaf is no longer live on the event's site.
#[listener]
pub(crate) async fn sync_unpublished(event: Event<LeafUnpublished>) -> laravel::Result<()> {
    sync(LeafChange::Unpublished {
        leaf: event.leaf,
        site: event.site.clone(),
    })
    .await
}

/// `LeafEnabled`: the leaf and the descendants switched on with it can be live on the event's
/// site again.
#[listener]
pub(crate) async fn sync_enabled(event: Event<LeafEnabled>) -> laravel::Result<()> {
    sync(LeafChange::Enabled {
        leaf: event.leaf,
        site: event.site.clone(),
        cascaded: event.cascaded.clone(),
    })
    .await
}

/// `LeafDisabled`: the leaf and the descendants switched off with it are not live on the event's
/// site.
#[listener]
pub(crate) async fn sync_disabled(event: Event<LeafDisabled>) -> laravel::Result<()> {
    sync(LeafChange::Disabled {
        leaf: event.leaf,
        site: event.site.clone(),
        cascaded: event.cascaded.clone(),
    })
    .await
}

/// `LeafMoved` to another parent: core recomputed where the leaf and its subtree are reachable,
/// so where their variants are sellable. A move within its parent dispatches nothing.
#[listener]
pub(crate) async fn sync_moved(event: Event<LeafMoved>) -> laravel::Result<()> {
    if event.from_parent == event.to_parent {
        return Ok(());
    }
    sync(LeafChange::Moved { leaf: event.leaf }).await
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
