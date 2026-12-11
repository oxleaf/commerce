//! The command `commerce:markets-prune`.

use laravel::console::{Console, command};
use oxleaf::action::{Dispatcher, Principal};

use crate::Commerce;
use crate::prices::prune::{PruneMarkets, PrunedMarkets, prune_plan};
use crate::reads::settings;

/// Cleans up the price lists of markets the configuration no longer has: deletes the lists whose
/// markets are all removed, with their prices, and removes those markets from the other lists.
/// With `--dry-run` it only shows what it would do.
///
/// It runs as commerce itself, so the audit entry's actor is the extension. It exits with status 1
/// when the cleanup fails.
#[command("commerce:markets-prune")]
pub async fn prune_markets(
    console: &mut Console,
    /// Show what would be cleaned up, and change nothing.
    #[arg(long)]
    dry_run: bool,
) -> laravel::Result<u8> {
    let result = if dry_run {
        match settings().await {
            Ok(settings) => prune_plan(&settings).await,
            Err(error) => Err(error),
        }
    } else {
        prune().await
    };
    match result {
        Ok(pruned) => {
            report(console, &pruned, dry_run);
            Ok(0)
        }
        Err(error) => {
            console.error(error.message);
            Ok(1)
        }
    }
}

/// Dispatches `PruneMarkets` as commerce.
async fn prune() -> Result<PrunedMarkets, oxleaf::Error> {
    let dispatcher = laravel::resolve::<Dispatcher>()
        .await
        .map_err(crate::ops::errors::internal)?;
    dispatcher
        .dispatch(&Principal::extension::<Commerce>(), PruneMarkets {})
        .await
}

/// Prints what the prune did, or would do with `dry_run`.
fn report(console: &mut Console, pruned: &PrunedMarkets, dry_run: bool) {
    if pruned.markets.is_empty() {
        console.success("No price list is on a removed market.");
        return;
    }
    let (delete, change) = if dry_run {
        ("Would delete", "Would remove the markets from")
    } else {
        ("Deleted", "Removed the markets from")
    };
    console.info(format!("Removed markets: {}.", pruned.markets.join(", ")));
    if !pruned.deleted.is_empty() {
        console.info(format!("{delete}: {}.", pruned.deleted.join(", ")));
    }
    if !pruned.changed.is_empty() {
        console.info(format!("{change}: {}.", pruned.changed.join(", ")));
    }
}
