//! The command `commerce:variants-sync`.

use laravel::console::{Console, command};
use oxleaf::action::{Dispatcher, Principal};

use crate::Commerce;
use crate::catalog::lifecycle::{LeafChange, SyncLeafVariants, SyncedVariants};

/// Brings every variant in step with its leaf after a missed sync: gives each variant the trash
/// state of its leaf and writes on which sites each leaf is live. It never archives a variant.
///
/// It runs as commerce itself, so the audit entry's actor is the extension. A run that finds
/// everything in step changes nothing and writes no audit entry. It exits with status 1 when the
/// sync fails.
#[command("commerce:variants-sync")]
pub async fn sync_variants(console: &mut Console) -> laravel::Result<u8> {
    match sync().await {
        Ok(synced) => {
            report(console, &synced);
            Ok(0)
        }
        Err(error) => {
            console.error(error.message);
            Ok(1)
        }
    }
}

/// Dispatches `SyncLeafVariants` with the full reconcile as commerce.
async fn sync() -> Result<SyncedVariants, oxleaf::Error> {
    let dispatcher = laravel::resolve::<Dispatcher>()
        .await
        .map_err(crate::ops::errors::internal)?;
    dispatcher
        .dispatch(
            &Principal::extension::<Commerce>(),
            SyncLeafVariants {
                change: LeafChange::All,
            },
        )
        .await
}

/// Prints how many variants and leaf sites the sync changed, or that everything was in step.
fn report(console: &mut Console, synced: &SyncedVariants) {
    if synced.variants.is_empty() && synced.sites.is_empty() {
        console.success("Every variant is in step with its leaf.");
        return;
    }
    console.success(format!(
        "Synced {} and {}.",
        counted(synced.variants.len(), "variant", "variants"),
        counted(synced.sites.len(), "leaf site", "leaf sites"),
    ));
}

/// `count` followed by `one` or `many`.
fn counted(count: usize, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}
