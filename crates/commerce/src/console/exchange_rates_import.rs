//! The command `commerce:exchange-rates-import`, which the daily task runs too.

use laravel::console::{Console, command};

use crate::rates::import::import_now;

/// Imports the latest exchange rates of the site's rate provider now, as commerce.
///
/// It exits with status 1 when the fetch or the import fails. The provider's error is already
/// reported once by the fetch, so the command only prints the failure.
#[command("commerce:exchange-rates-import")]
pub async fn import_exchange_rates(console: &mut Console) -> laravel::Result<u8> {
    match import_now().await {
        Ok(imported) => {
            console.success(format!(
                "Imported {} rates from {}.",
                imported.count, imported.provider
            ));
            Ok(0)
        }
        Err(error) => {
            console.error(error.message);
            Ok(1)
        }
    }
}
