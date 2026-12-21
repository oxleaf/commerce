//! An order transition records the request. Each hand-off then has its own short
//! claim and completion transactions, with no transport calls under either lock.

mod worker;

use std::future::{Ready, ready};
use std::time::Duration;

use laravel::config::mail::{Mail, MailerConfig};
use laravel::db;
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use serde::Deserialize;

use super::{MailKind, management, updated};
use crate::catalog::db_failed;
use crate::markets::CommerceSettings;
use crate::models::{Order, OrderMail, OrderStatus, PaymentAttempt};
use crate::ops::{OpCx, errors};
use crate::payments;

#[cfg(test)]
pub(crate) use worker::SendOrderMail;
pub(crate) use worker::{enqueue, run_due};

const MAX_ATTEMPTS: i64 = 3;
const RETRY_DELAY: Duration = Duration::from_mins(1);
// Longer than the queue job timeout, including rendering and finishing the hand-off.
const LEASE: Duration = Duration::from_secs(90);

pub(crate) fn automatic_key(order: Uuid, kind: MailKind) -> String {
    format!("{order}:{}", kind.key())
}

pub(crate) async fn prepare(
    cx: &OpCx<'_>,
    order: &Order,
    kind: MailKind,
    request_id: Option<Uuid>,
) -> Result<OrderMail, Error> {
    let reason = skip_reason(order, kind, request_id.is_none(), cx.settings);
    // A pending row without a due time waits for a decision, even on a synchronous queue.
    let waiting = match (request_id, kind) {
        (None, MailKind::Placed) if order.gross > 0 => Some("awaiting_payment"),
        (None, MailKind::Paid) if release_overview(cx, order).await? => Some("awaiting_overview"),
        _ => None,
    };
    laravel::model::create!(OrderMail {
        order_id: order.id,
        kind: kind.key(),
        automatic_key: request_id.is_none().then(|| automatic_key(order.id, kind)),
        request_id,
        status: if reason.is_some() {
            "skipped"
        } else {
            "pending"
        },
        reason: reason.or(waiting).map(str::to_owned),
        attempts: 0,
        next_attempt_at: (reason.is_none() && waiting.is_none()).then_some(cx.now),
        completed_at: reason.is_some().then_some(cx.now),
        created_by_kind: cx.updated_by_kind(),
        created_by_id: cx.updated_by_id(),
        created_at: cx.now,
        updated_at: cx.now,
    })
    .await
    .map_err(|error| {
        if request_id.is_some() && db::is_unique_violation(&error) {
            management::reused_request()
        } else {
            db_failed(error)
        }
    })
}

async fn automatic(order: &Order, kind: MailKind) -> Result<Option<OrderMail>, Error> {
    OrderMail::query()
        .lock_for_update()
        .filter(OrderMail::automatic_key.eq(automatic_key(order.id, kind)))
        .first()
        .await
        .map_err(db_failed)
}

async fn release(cx: &OpCx<'_>, mail: &mut OrderMail) -> Result<(), Error> {
    mail.update()
        .reason(None::<String>)
        .next_attempt_at(cx.now)
        .updated_at(cx.now)
        .await
        .map_err(db_failed)
}

/// All transitions take the order lock first. A receipt waits for an outstanding
/// overview so a slow hand-off can tell us which status the buyer actually saw.
async fn release_overview(cx: &OpCx<'_>, order: &Order) -> Result<bool, Error> {
    let Some(mut mail) = automatic(order, MailKind::Placed).await? else {
        return Ok(false);
    };
    if mail.status == "pending" && mail.next_attempt_at.is_none() {
        release(cx, &mut mail).await?;
    }
    Ok(matches!(mail.status.as_str(), "pending" | "sending"))
}

pub(crate) async fn attempt_ended(
    cx: &OpCx<'_>,
    order: &Order,
    attempt: &PaymentAttempt,
) -> Result<(), Error> {
    if payments::ended(&attempt.status)
        && !attempt.cancel_requested
        && payments::start::payable(order, cx.now)
    {
        release_overview(cx, order).await?;
    }
    Ok(())
}

pub(crate) async fn close(cx: &OpCx<'_>, order: &Order) -> Result<(), Error> {
    if let Some(mut mail) = automatic(order, MailKind::Placed).await?
        && mail.status == "pending"
    {
        finish(cx, order, &mut mail, HandOff::Skipped("outdated")).await?;
    }
    Ok(())
}

fn kind(mail: &OrderMail) -> Result<MailKind, Error> {
    match mail.kind.as_str() {
        "placed" => Ok(MailKind::Placed),
        "paid" => Ok(MailKind::Paid),
        _ => Err(errors::internal("Unknown order mail kind.")),
    }
}

fn skip_reason(
    order: &Order,
    kind: MailKind,
    automatic: bool,
    settings: &CommerceSettings,
) -> Option<&'static str> {
    if !settings.mail_enabled(&order.site, kind) {
        return Some("disabled");
    }
    let config = laravel::config();
    if logs_mail(&config.mail, &config.mail.default) {
        return Some("log_mailer");
    }
    match kind {
        MailKind::Placed
            if automatic
                && matches!(order.status, OrderStatus::Cancelled | OrderStatus::Expired) =>
        {
            Some("outdated")
        }
        MailKind::Paid if !management::settled(order) => Some("outdated"),
        _ => None,
    }
}

/// Laravel validates the failover graph at boot, including nested chains and cycles.
fn logs_mail(config: &Mail, name: &str) -> bool {
    match config.mailers.get(name) {
        Some(MailerConfig::Failover(chain)) => {
            chain.mailers.iter().any(|member| logs_mail(config, member))
        }
        Some(mailer) => mailer.driver().eq_ignore_ascii_case("log"),
        None => true,
    }
}

async fn locked(id: Uuid) -> Result<(Order, OrderMail), Error> {
    let missing = || errors::not_found("order_mail", id);
    let order_id = OrderMail::query()
        .use_write_connection()
        .filter(OrderMail::id.eq(id))
        .value(OrderMail::order_id)
        .await
        .map_err(db_failed)?
        .ok_or_else(missing)?;
    let order = payments::locked_order(order_id).await?;
    let mail = OrderMail::query()
        .lock_for_update()
        .filter(OrderMail::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(missing)?;
    Ok((order, mail))
}

fn automatic_overview(mail: &OrderMail) -> bool {
    mail.request_id.is_none() && mail.kind == MailKind::Placed.key()
}

/// A retry can already be in progress when the job from an earlier failure runs.
async fn waiting_for_payment(order: &Order, mail: &OrderMail) -> Result<bool, Error> {
    Ok(automatic_overview(mail)
        && order.status == OrderStatus::AwaitingPayment
        && (payments::active(order.id).await?.is_some()
            || !payments::start::has_ended_attempt(order.id).await?))
}

async fn hold(cx: &OpCx<'_>, mail: &mut OrderMail, reason: &str) -> Result<(), Error> {
    mail.update()
        .status("pending")
        .reason(reason)
        .next_attempt_at(None::<laravel::time::Timestamp>)
        .updated_at(cx.now)
        .await
        .map_err(db_failed)
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClaimOrderMail {
    delivery: Uuid,
}

impl ClaimOrderMail {
    pub(crate) fn validate(&self, _: &OpCx<'_>) -> Ready<Result<(), Error>> {
        ready(if self.delivery.is_nil() {
            Err(errors::not_found("order_mail", self.delivery))
        } else {
            Ok(())
        })
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<Option<i64>>, Error> {
        let (order, mut mail) = locked(self.delivery).await?;
        if !matches!(mail.status.as_str(), "pending" | "sending")
            || mail.next_attempt_at.is_none_or(|next| next > cx.now)
        {
            return Ok(Outcome::unchanged(None));
        }
        // Never start both automatic hand-offs at once. A live claim can still
        // fail or expire, so only a recorded success supersedes the overview.
        if automatic_overview(&mail)
            && management::settled(&order)
            && let Some(receipt) = automatic(&order, MailKind::Paid).await?
        {
            match receipt.status.as_str() {
                "sending" => return Ok(Outcome::unchanged(None)),
                "sent" => {
                    finish(cx, &order, &mut mail, HandOff::Skipped("outdated")).await?;
                    return Ok(updated(cx, None, &order, &mail));
                }
                _ => {}
            }
        }
        if mail.attempts >= MAX_ATTEMPTS {
            finish(cx, &order, &mut mail, HandOff::Failed).await?;
        } else if mail.request_id.is_none()
            && mail.kind == MailKind::Paid.key()
            && release_overview(cx, &order).await?
        {
            hold(cx, &mut mail, "awaiting_overview").await?;
        } else if waiting_for_payment(&order, &mail).await? {
            hold(cx, &mut mail, "awaiting_payment").await?;
        } else if automatic_overview(&mail)
            && order.status == OrderStatus::AwaitingPayment
            && !payments::start::payable(&order, cx.now)
        {
            finish(cx, &order, &mut mail, HandOff::Skipped("outdated")).await?;
        } else if let Some(reason) =
            skip_reason(&order, kind(&mail)?, mail.request_id.is_none(), cx.settings)
        {
            finish(cx, &order, &mut mail, HandOff::Skipped(reason)).await?;
        } else {
            let attempts = mail.attempts + 1;
            let lease = cx.now.checked_add(LEASE).map_err(errors::internal)?;
            mail.update()
                .status("sending")
                .reason(None::<String>)
                .attempts(attempts)
                .next_attempt_at(lease)
                .updated_at(cx.now)
                .await
                .map_err(db_failed)?;
            return Ok(updated(cx, Some(attempts), &order, &mail));
        }
        Ok(updated(cx, None, &order, &mail))
    }
}

#[derive(Clone, Copy)]
enum HandOff {
    Sent,
    PaidOverview,
    Recheck,
    Skipped(&'static str),
    Failed,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct FinishOrderMail {
    delivery: Uuid,
    attempt: i64,
    #[serde(skip)]
    result: Option<HandOff>,
}

impl FinishOrderMail {
    pub(crate) fn validate(&self, _: &OpCx<'_>) -> Ready<Result<(), Error>> {
        ready(self.result.map(drop).ok_or_else(missing_result))
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<()>, Error> {
        let (order, mut mail) = locked(self.delivery).await?;
        // Never let a delayed worker overwrite a newer claim or a recorded success.
        if mail.attempts != self.attempt || mail.status != "sending" {
            return Ok(Outcome::unchanged(()));
        }
        finish(
            cx,
            &order,
            &mut mail,
            self.result.ok_or_else(missing_result)?,
        )
        .await?;
        Ok(updated(cx, (), &order, &mail))
    }
}

fn missing_result() -> Error {
    errors::invalid_input("/result", "missing", "A mail delivery result is required.")
}

async fn finish(
    cx: &OpCx<'_>,
    order: &Order,
    mail: &mut OrderMail,
    result: HandOff,
) -> Result<(), Error> {
    let (status, reason, next) = match result {
        HandOff::Recheck => {
            // No transport call was made. Make the job recoverable if this worker stops
            // before it reclaims the current decision.
            let attempts = mail.attempts - 1;
            return mail
                .update()
                .status("pending")
                .attempts(attempts)
                .next_attempt_at(cx.now)
                .updated_at(cx.now)
                .await
                .map_err(db_failed);
        }
        HandOff::Sent | HandOff::PaidOverview => ("sent", None, None),
        HandOff::Skipped(reason) => ("skipped", Some(reason), None),
        HandOff::Failed if mail.attempts < MAX_ATTEMPTS => (
            "pending",
            Some("delivery_failed"),
            Some(cx.now.checked_add(RETRY_DELAY).map_err(errors::internal)?),
        ),
        HandOff::Failed => ("failed", Some("delivery_failed"), None),
    };
    mail.update()
        .status(status)
        .reason(reason.map(str::to_owned))
        .next_attempt_at(next)
        .completed_at(next.is_none().then_some(cx.now))
        .updated_at(cx.now)
        .await
        .map_err(db_failed)?;
    if next.is_none()
        && automatic_overview(mail)
        && management::settled(order)
        && let Some(mut receipt) = automatic(order, MailKind::Paid).await?
        && receipt.status == "pending"
    {
        if matches!(result, HandOff::PaidOverview) {
            receipt
                .update()
                .status("skipped")
                .reason("combined")
                .next_attempt_at(None::<laravel::time::Timestamp>)
                .completed_at(cx.now)
                .updated_at(cx.now)
                .await
                .map_err(db_failed)?;
        } else if receipt.next_attempt_at.is_none() {
            release(cx, &mut receipt).await?;
        }
    }
    Ok(())
}
