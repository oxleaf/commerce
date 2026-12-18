//! The scheduled command that dispatches the cleanup as commerce.

use laravel::console::{Console, command};
use laravel::container::Inject;
use oxleaf::action::{Dispatcher, Principal};

use crate::Commerce;
use crate::cart::actions::PruneCarts;

/// Delete carts that have not changed in 30 days, together with their lines.
#[command("commerce:carts-prune")]
pub async fn prune_carts(
    console: &mut Console,
    dispatcher: Inject<Dispatcher>,
) -> laravel::Result<u8> {
    match dispatcher
        .dispatch(&Principal::extension::<Commerce>(), PruneCarts {})
        .await
    {
        Ok(count) => {
            console.info(format!("Expired carts removed: {count}."));
            Ok(0)
        }
        Err(error) => {
            console.error(error.message);
            Ok(1)
        }
    }
}
