//! Pick up outstanding provider work without holding a transaction across requests.

use laravel::console::{Console, command};

/// Process pending payments and refunds, then expire orders with no active attempt.
#[command("commerce:payments-sync")]
pub async fn sync_payments(console: &mut Console) -> laravel::Result<u8> {
    match crate::payments::sync::run_due(oxleaf::clock::now()).await {
        Ok(count) => {
            console.info(format!("Payment and expiry tasks processed: {count}."));
            Ok(0)
        }
        Err(error) => {
            console.error(error.message);
            Ok(1)
        }
    }
}
