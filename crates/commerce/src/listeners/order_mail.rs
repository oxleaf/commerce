//! These events run after the outer commit. Leave missed hand-offs to the
//! recovery command so a queue outage cannot interrupt other listeners.

use laravel::event::{Event, listener};
use laravel::str::Uuid;

use crate::events::{OrderMailRequested, OrderMailUpdated, OrderPaid, OrderPlaced, PaymentUpdated};
use crate::models::OrderMail;
use crate::order_mail::MailKind;
use crate::order_mail::delivery::{automatic_key, enqueue};

#[listener]
pub(crate) async fn placed(event: Event<OrderPlaced>) -> laravel::Result<()> {
    submit(OrderMail::automatic_key.eq(automatic_key(event.order, MailKind::Placed))).await
}

#[listener]
pub(crate) async fn paid(event: Event<OrderPaid>) -> laravel::Result<()> {
    submit(OrderMail::order_id.eq(event.order) & OrderMail::request_id.is_null()).await
}

#[listener]
pub(crate) async fn payment_updated(event: Event<PaymentUpdated>) -> laravel::Result<()> {
    submit(OrderMail::automatic_key.eq(automatic_key(event.order, MailKind::Placed))).await
}

#[listener]
pub(crate) async fn mail_updated(event: Event<OrderMailUpdated>) -> laravel::Result<()> {
    submit(OrderMail::automatic_key.eq(automatic_key(event.order, MailKind::Paid))).await
}

#[listener]
pub(crate) async fn requested(event: Event<OrderMailRequested>) -> laravel::Result<()> {
    submit(OrderMail::id.eq(event.delivery)).await
}

async fn submit(target: laravel::db::Condition) -> laravel::Result<()> {
    let result = async {
        let delivery: Option<Uuid> = OrderMail::query()
            .use_write_connection()
            .filter(
                target
                    & OrderMail::status.eq("pending")
                    & OrderMail::next_attempt_at.le(oxleaf::clock::now()),
            )
            .value(OrderMail::id)
            .await?;
        if let Some(delivery) = delivery {
            enqueue(delivery).await?;
        }
        Ok::<(), laravel::Error>(())
    }
    .await;
    if result.is_err() {
        laravel::report(laravel::Error::msg(
            "An order email could not be dispatched.",
        ));
    }
    Ok(())
}
