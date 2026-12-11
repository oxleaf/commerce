//! [`run_in_transaction`], which runs an operation in one framework transaction, as the dispatcher
//! of C-05 will.

use laravel::db;
use oxleaf::Error;
use oxleaf::action::{Actor, Source};
use oxleaf::storage::StorageRead;

use super::{OpCx, errors};
use crate::markets::CommerceSettings;

/// Runs `op` in one framework transaction on the default connection, with an [`OpCx`] of `actor`
/// through `source` for the action named `action`, at [`oxleaf::clock::now`]: the transaction
/// commits when `op` succeeds and rolls back when it fails. It runs inside the application's
/// scope, as a test's `app.scope` does: the tests run an operation as C-05's dispatcher will. `op`
/// is usually an operation's `validate` followed by its `execute`.
///
/// # Errors
///
/// The error of `op`, after the rollback; `Internal` with the cause when the transaction itself
/// fails, such as when it cannot begin or commit.
pub(crate) async fn run_in_transaction<T>(
    storage: &dyn StorageRead,
    settings: &CommerceSettings,
    actor: Actor,
    source: Source,
    action: &'static str,
    op: impl AsyncFnOnce(OpCx<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let cx = OpCx {
        now: oxleaf::clock::now(),
        actor,
        source,
        action,
        storage,
        settings,
    };
    let mut failure = None;
    let committed = db::transaction(async |_tx| match op(cx).await {
        Ok(value) => Ok(value),
        Err(error) => {
            failure = Some(error);
            Err(laravel::Error::msg("the operation failed"))
        }
    })
    .await;
    match (committed, failure) {
        (_, Some(error)) => Err(error),
        (Ok(value), None) => Ok(value),
        (Err(error), None) => Err(errors::internal(error)),
    }
}
