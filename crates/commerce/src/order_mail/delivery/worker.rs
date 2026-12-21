//! The only queued value is the delivery ID. Resolve the buyer and build the
//! private message in the worker, after committing the claim.

use std::time::Duration;

use laravel::mail::{self, Message};
use laravel::queue::{Queueable, job};
use laravel::str::Uuid;
use laravel::stream::TryStreamExt;
use laravel::time::Timestamp;
use oxleaf::Error;
use tracing::instrument::WithSubscriber;

use super::{ClaimOrderMail, FinishOrderMail, HandOff, kind, skip_reason};
use crate::catalog::db_failed;
use crate::models::OrderMail;
use crate::ops::errors;
use crate::order_mail::{content, dispatch};
use crate::orders::{self, input::CheckoutInput};

#[derive(Queueable)]
pub(crate) struct SendOrderMail {
    pub(crate) delivery: Uuid,
}

#[job(
    name = "commerce.order-mails.send",
    tries = 3,
    backoff = 1.minutes(),
    timeout = 45.seconds(),
    unique_for = 5.minutes(),
)]
impl SendOrderMail {
    fn unique_id(&self) -> Uuid {
        self.delivery
    }

    async fn handle(self) -> laravel::Result<()> {
        let delivery = self.delivery;
        let Some(attempt) = dispatch(ClaimOrderMail { delivery })
            .await
            .map_err(|_| failed())?
        else {
            return Ok(());
        };

        // A timeout must leave time for the worker to save the outcome before Laravel
        // cancels the whole job. Only this fixed error ever reaches the queue.
        let result =
            match laravel::task::timeout(Duration::from_secs(30), send(delivery, attempt)).await {
                Ok(Ok(result)) => result,
                _ => HandOff::Failed,
            };
        dispatch(FinishOrderMail {
            delivery,
            attempt,
            result: Some(result),
        })
        .await
        .map_err(|_| failed())?;
        if matches!(result, HandOff::Failed) {
            return Err(failed());
        }
        Ok(())
    }
}

fn failed() -> laravel::Error {
    laravel::Error::msg("Order email delivery failed.")
}

async fn send(delivery: Uuid, attempt: i64) -> Result<HandOff, Error> {
    let mail = OrderMail::query()
        .use_write_connection()
        .filter(OrderMail::id.eq(delivery))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("order_mail", delivery))?;
    if mail.status != "sending" || mail.attempts != attempt {
        return Ok(HandOff::Skipped("outdated"));
    }
    let kind = kind(&mail)?;
    let settings = crate::reads::settings().await?;
    let order = orders::find(mail.order_id).await?;
    if let Some(reason) = skip_reason(&order, kind, mail.request_id.is_none(), &settings) {
        return Ok(HandOff::Skipped(reason));
    }
    let body = content(&order, kind, &settings).await?;
    let recipient = laravel::crypt::decrypt::<CheckoutInput>(&order.customer)
        .map_err(|_| errors::unavailable("The order recipient is unavailable."))?
        .email;
    let message = Message::new()
        .subject(body.subject)
        .html(body.html)
        .text(body.text);
    if mail
        .next_attempt_at
        .is_none_or(|lease| lease <= oxleaf::clock::now())
    {
        return Ok(HandOff::Failed);
    }

    // Laravel's failover may log a transport's raw error. Keep this suppression
    // local to the send future so rendering, job execution and audits stay visible.
    let sent = mail::to(recipient)
        .send(message)
        .into_future()
        .with_subscriber(tracing::Dispatch::none())
        .await;
    Ok(if sent.is_ok() {
        HandOff::Sent
    } else {
        HandOff::Failed
    })
}

pub(crate) async fn enqueue(delivery: Uuid) -> laravel::Result<()> {
    let config = laravel::config();
    let mut job = SendOrderMail { delivery }.dispatch();
    if let Some(connection) = &config.mail.queue_connection {
        job = job.on_connection(connection);
    }
    if let Some(queue) = &config.mail.queue {
        job = job.on_queue(queue);
    }
    job.await.map(drop).map_err(|_| failed())
}

pub(crate) async fn run_due(now: Timestamp) -> Result<u64, Error> {
    let mut pages = OrderMail::query()
        .use_write_connection()
        .filter(OrderMail::next_attempt_at.le(now))
        .chunk_by_id(50);
    let mut count = 0;
    let mut failed = false;
    while let Some(batch) = pages.try_next().await.map_err(db_failed)? {
        for mail in batch {
            if enqueue(mail.id).await.is_ok() {
                count += 1;
            } else {
                failed = true;
            }
        }
    }
    if failed {
        return Err(errors::unavailable(
            "Some order emails could not be dispatched.",
        ));
    }
    Ok(count)
}
