use laravel::console::{Console, command};

/// Dispatch pending order emails, including interrupted deliveries due for another attempt.
#[command("commerce:order-mails-send")]
pub async fn send_order_mails(console: &mut Console) -> laravel::Result<u8> {
    if let Ok(count) = crate::order_mail::delivery::run_due(oxleaf::clock::now()).await {
        console.info(format!("Order email jobs submitted: {count}."));
        Ok(0)
    } else {
        console.error("Some order emails could not be dispatched.");
        Ok(1)
    }
}
