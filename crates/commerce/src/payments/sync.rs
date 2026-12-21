//! A webhook is a prompt to fetch the current payment. Save the verified receipt
//! before attempting stock changes so a failed deduction can be retried on its own.

use std::time::Duration;

use laravel::str::Uuid;
use laravel::stream::TryStreamExt;
use laravel::time::Timestamp;
use oxleaf::action::Outcome;
use oxleaf::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::json;

use super::{
    Payment, PaymentStatus, changed, dispatch, ended, find, locked_payment, matches_payment,
    provider, refunds,
};
use crate::catalog::{db_failed, next_version};
use crate::models::{Order, OrderStatus, PaymentAttempt};
use crate::ops::{OpCx, errors};
use crate::orders::lifecycle::{CompleteOrderCancellation, ConfirmOrderPayment, ExpireOrder};

const RETRY_DELAY: Duration = Duration::from_mins(1);
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(12);

/// Unknown notifications reveal nothing. A known one is acknowledged after processing,
/// or after committing enough information to recover independently of the caller.
pub(crate) async fn notify(gateway: &str, attempt: Uuid, id: &str) -> Result<(), Error> {
    let payment = match find(attempt).await {
        Err(error) if error.kind == ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    if payment.gateway != gateway
        || payment.submitted_at.is_none()
        || payment
            .provider_id
            .as_deref()
            .is_some_and(|known| known != id)
        || id.is_empty()
        || id.len() > 255
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    {
        return Ok(());
    }
    let observed = lookup(&payment, id).await?;
    record(&payment, observed, true).await?;
    finish(attempt).await
}

async fn lookup(payment: &PaymentAttempt, id: &str) -> Result<Payment, Error> {
    let settings = crate::reads::settings().await?;
    let gateway = provider(&settings, payment)?;
    laravel::task::timeout(LOOKUP_TIMEOUT, gateway.get(id))
        .await
        .ok()
        .and_then(Result::ok)
        .filter(|value| value.id == id && matches_payment(payment, value))
        .ok_or_else(lookup_failure)
}

fn lookup_failure() -> Error {
    errors::unavailable("The payment could not be verified.")
}

/// Only typed internal calls can supply observations. No JSON transport may manufacture
/// a provider result or ask a failed stock booking to be marked complete.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordPayment {
    payment: Uuid,
    #[serde(skip)]
    observation: Option<Observation>,
}

enum Observation {
    Remote {
        version: i64,
        payment: Payment,
        webhook: bool,
    },
    StockBlocked,
    ClaimCancellation,
}

/// Another request can change refund or chargeback amounts while a GET is in flight.
/// Compare against the version read *before* the call, and only use a fresh observation
/// after a competing write. A busy payment stays retryable after the bounded retries.
pub(crate) async fn record(
    attempt: &PaymentAttempt,
    mut observed: Payment,
    webhook: bool,
) -> Result<Payment, Error> {
    let mut version = attempt.version;
    for retry in 0..3 {
        if retry > 0 {
            let latest = find(attempt.id).await?;
            version = latest.version;
            observed = lookup(&latest, &observed.id).await?;
        }
        let current = dispatch(RecordPayment {
            payment: attempt.id,
            observation: Some(Observation::Remote {
                version,
                payment: observed.clone(),
                webhook,
            }),
        })
        .await?;
        if current {
            return Ok(observed);
        }
    }
    Err(lookup_failure())
}

impl RecordPayment {
    pub(crate) fn validate(&self, _: &OpCx<'_>) -> std::future::Ready<Result<(), Error>> {
        std::future::ready(
            self.observation
                .as_ref()
                .map(drop)
                .ok_or_else(lookup_failure),
        )
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<bool>, Error> {
        let (order, mut attempt) = locked_payment(self.payment).await?;
        match self.observation.ok_or_else(lookup_failure)? {
            Observation::Remote {
                version,
                payment,
                webhook,
            } => {
                if attempt.version != version {
                    return Ok(Outcome::unchanged(false));
                }
                if attempt.submitted_at.is_none() || !matches_payment(&attempt, &payment) {
                    return Err(lookup_failure());
                }
                if !apply(cx, &order, &mut attempt, &payment, webhook).await? {
                    return Ok(Outcome::unchanged(true));
                }
            }
            Observation::StockBlocked => {
                if order.status != OrderStatus::AwaitingPayment || !attempt.settles_order {
                    return Ok(Outcome::unchanged(false));
                }
                if attempt.attention.as_deref() == Some("stock_out_of_range") {
                    return Ok(Outcome::unchanged(false));
                }
                defer(cx, &mut attempt, true).await?;
            }
            Observation::ClaimCancellation => {
                if !attempt.cancel_requested
                    || attempt.confirmed_at.is_some()
                    || order.status != OrderStatus::AwaitingPayment
                    || ended(&attempt.status)
                    || attempt.next_check_at.is_none_or(|at| at > cx.now)
                {
                    return Ok(Outcome::unchanged(false));
                }
                defer(cx, &mut attempt, false).await?;
            }
        }
        Ok(changed(
            cx,
            true,
            &order,
            attempt.id,
            json!({"status":attempt.status,"attention":attempt.attention}),
        ))
    }
}

async fn defer(
    cx: &OpCx<'_>,
    payment: &mut PaymentAttempt,
    stock_blocked: bool,
) -> Result<(), Error> {
    let next = cx.now.checked_add(RETRY_DELAY).map_err(errors::internal)?;
    let version = next_version(payment.version)?;
    let mut update = payment
        .update()
        .next_check_at(next)
        .version(version)
        .updated_at(cx.now)
        .updated_by_kind(cx.updated_by_kind())
        .updated_by_id(cx.updated_by_id());
    if stock_blocked {
        update = update.attention("stock_out_of_range");
    }
    update.await.map_err(db_failed)
}

/// A later positive receipt is a financial fact even if an earlier notification was
/// negative. A late negative or intermediate reply can never reopen a closed attempt.
fn stale(current: &str, status: PaymentStatus) -> bool {
    if status == PaymentStatus::Paid {
        return false;
    }
    current == "paid"
        || ended(current)
        || (matches!(current, "pending" | "authorized") && status == PaymentStatus::Open)
        || (current == "authorized" && status == PaymentStatus::Pending)
}

/// The first verified receipt owns settlement, including while its stock write is blocked.
/// A separate receipt on a closed order stays available for an explicit refund.
async fn select_receipt(order: &Order) -> Result<(bool, Option<String>), Error> {
    if matches!(order.status, OrderStatus::Cancelled | OrderStatus::Expired) {
        return Ok((false, Some("late_payment".to_owned())));
    }
    let other = PaymentAttempt::query()
        .use_write_connection()
        .filter(PaymentAttempt::order_id.eq(order.id) & PaymentAttempt::settles_order.eq(true))
        .exists()
        .await
        .map_err(db_failed)?;
    if other || order.status != OrderStatus::AwaitingPayment {
        Ok((false, Some("duplicate_payment".to_owned())))
    } else {
        Ok((true, None))
    }
}

async fn apply(
    cx: &OpCx<'_>,
    order: &Order,
    attempt: &mut PaymentAttempt,
    value: &Payment,
    webhook: bool,
) -> Result<bool, Error> {
    if stale(&attempt.status, value.status) {
        return Ok(false);
    }
    let mut status = value.status.key();
    let mut confirmed = attempt.confirmed_at;
    let mut settles = attempt.settles_order;
    let mut attention = attempt
        .attention
        .clone()
        .filter(|reason| reason != "uncertain" && !(reason == "awaiting_webhook" && ended(status)));
    let mut cancel = attempt.cancel_requested;
    let mut next = None;
    if value.status == PaymentStatus::Paid {
        cancel = false;
        if confirmed.is_none() && webhook {
            confirmed = Some(cx.now);
            (settles, attention) = select_receipt(order).await?;
        }
        if confirmed.is_none() {
            // A cancellation or a scheduled lookup cannot replace the payment notification.
            status = "pending";
            attention = Some("awaiting_webhook".to_owned());
        } else if settles && order.status == OrderStatus::AwaitingPayment {
            next = attempt.next_check_at.or(Some(cx.now));
        }
    } else if cancel {
        next = if ended(status) {
            Some(cx.now)
        } else {
            attempt.next_check_at
        };
    }
    let first_id = attempt.provider_id.is_none();
    let refunds_changed = refunds::reconcile(cx, attempt, value).await?;
    let chargeback_opened_at = if value.charged_back == attempt.charged_back {
        attempt.chargeback_opened_at
    } else {
        Some(cx.now)
    };
    if refunds_changed {
        let history = refunds::history(attempt.id).await?;
        attention = refunds::attention(attempt, &history, attention);
    }
    let checkout = if status == "open" {
        value.checkout_url.as_deref()
    } else {
        None
    };
    let previous = attempt
        .checkout_url
        .as_deref()
        .map(laravel::crypt::decrypt::<String>)
        .transpose()
        .map_err(errors::internal)?;
    if !first_id
        && !refunds_changed
        && attempt.status == status
        && attempt.cancelable == value.cancelable
        && attempt.refundable == value.refundable
        && attempt.charged_back == value.charged_back
        && attempt.confirmed_at == confirmed
        && attempt.attention == attention
        && previous.as_deref() == checkout
        && attempt.cancel_requested == cancel
        && attempt.next_check_at == next
    {
        return Ok(false);
    }
    let version = next_version(attempt.version)?;
    let sealed = checkout
        .map(laravel::crypt::encrypt)
        .transpose()
        .map_err(errors::internal)?;
    attempt
        .update()
        .status(status)
        .provider_id(&value.id)
        .checkout_url(sealed)
        .cancelable(value.cancelable)
        .cancel_requested(cancel)
        .refundable(value.refundable)
        .charged_back(value.charged_back)
        .chargeback_opened_at(chargeback_opened_at)
        .confirmed_at(confirmed)
        .settles_order(settles)
        .attention(attention)
        .next_check_at(next)
        .updated_by_kind(cx.updated_by_kind())
        .updated_by_id(cx.updated_by_id())
        .updated_at(cx.now)
        .version(version)
        .await
        .map_err(db_failed)?;
    crate::order_mail::delivery::attempt_ended(cx, order, attempt).await?;
    Ok(true)
}

/// Recovery never needs to take another payment. It resumes the recorded receipt.
async fn finish(id: Uuid) -> Result<(), Error> {
    let attempt = find(id).await?;
    let order = attempt.order_id;
    if attempt.settles_order && attempt.confirmed_at.is_some() {
        if let Err(failure) = dispatch(ConfirmOrderPayment { order }).await {
            if failure.to_json()["error"]["reason"] != "stock_out_of_range" {
                return Err(failure);
            }
            dispatch(RecordPayment {
                payment: id,
                observation: Some(Observation::StockBlocked),
            })
            .await?;
        }
    } else if attempt.cancel_requested && ended(&attempt.status) {
        dispatch(CompleteOrderCancellation { order }).await?;
    }
    Ok(())
}

async fn process(attempt: PaymentAttempt) -> Result<(), Error> {
    if attempt.settles_order || (attempt.cancel_requested && ended(&attempt.status)) {
        return finish(attempt.id).await;
    }
    if !attempt.cancel_requested {
        return super::start::process(attempt.id).await;
    }
    let Some(id) = &attempt.provider_id else {
        return Ok(());
    };
    let claim = RecordPayment {
        payment: attempt.id,
        observation: Some(Observation::ClaimCancellation),
    };
    if !dispatch(claim).await? {
        return Ok(());
    }
    let leased = find(attempt.id).await?;
    if !leased.cancel_requested || leased.confirmed_at.is_some() {
        return Ok(());
    }
    let settings = crate::reads::settings().await?;
    let Ok(gateway) = provider(&settings, &leased) else {
        return Ok(());
    };
    // Reconcile first. The previous request may have succeeded despite a timeout.
    let Ok(Ok(mut observed)) = laravel::task::timeout(LOOKUP_TIMEOUT, gateway.get(id)).await else {
        return Ok(());
    };
    if !matches_payment(&leased, &observed) {
        return Ok(());
    }
    if observed.cancelable
        && !ended(observed.status.key())
        && observed.status != PaymentStatus::Paid
    {
        let Ok(Ok(result)) = laravel::task::timeout(LOOKUP_TIMEOUT, gateway.cancel(id)).await
        else {
            return Ok(());
        };
        observed = result;
    }
    record(&leased, observed, false).await?;
    finish(attempt.id).await
}

/// Recovery processes only committed work, with a small bound on simultaneous calls.
/// A pending receipt never crowds an idle order out of the expiry batch.
pub(crate) async fn run_due(now: Timestamp) -> Result<u64, Error> {
    let mut pages = PaymentAttempt::query()
        .use_write_connection()
        .filter(PaymentAttempt::next_check_at.le(now))
        .chunk_by_id(super::BATCH);
    let mut count = 0;
    let mut failure = None;
    while let Some(due) = pages.try_next().await.map_err(db_failed)? {
        let results = laravel::task::map(due, 5, async |attempt| {
            Ok::<_, Error>(process(attempt).await)
        })
        .await?;
        for result in results {
            match result {
                Ok(()) => count += 1,
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
    }
    let refunds = refunds::run_due(now).await;
    let expired = expire_idle(now).await?;
    failure.map_or(Ok(count + refunds? + expired), Err)
}

async fn expire_idle(now: Timestamp) -> Result<u64, Error> {
    let active = PaymentAttempt::query()
        .filter(super::ongoing())
        .select_column(PaymentAttempt::order_id);
    let ids = Order::query()
        .use_write_connection()
        .filter(
            Order::status.eq(OrderStatus::AwaitingPayment)
                & Order::expires_at.le(now)
                & !Order::id.is_in(active),
        )
        .order_by(Order::expires_at.asc())
        .order_by(Order::id.asc())
        .limit(100)
        .pluck(Order::id)
        .await
        .map_err(db_failed)?;
    let mut count = 0;
    for order in ids {
        match dispatch(ExpireOrder { order }).await {
            Ok(_) => count += 1,
            // A concurrent payment or order transition won the lock.
            Err(error) if error.kind == ErrorKind::Conflict => {}
            Err(error) => return Err(error),
        }
    }
    Ok(count)
}
