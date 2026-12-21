//! An authenticated payment snapshot can arrive before the refund POST returns.

use laravel::model::create;
use laravel::time::Timestamp;
use oxleaf::Error;

use super::{history, processing::next_check};
use crate::catalog::db_failed;
use crate::models::{PaymentAttempt, PaymentRefund};
use crate::ops::{OpCx, errors};
use crate::payments::{Payment, Refund};

/// Called with the order and payment locked by the action recording this observation.
pub(crate) async fn reconcile(
    cx: &OpCx<'_>,
    payment: &PaymentAttempt,
    observed: &Payment,
) -> Result<bool, Error> {
    if observed.refunds.is_empty() {
        return Ok(false);
    }
    let mut local = history(payment.id).await?;
    let mut changed = false;
    for refund in &observed.refunds {
        if refund.payment_id != observed.id {
            return Err(mismatch());
        }
        changed |= merge(cx, payment, &mut local, refund).await?;
    }
    Ok(changed)
}

/// Reject a conflicting identity or amount without including the provider response.
fn mismatch() -> Error {
    errors::conflict(
        "refund_mismatch",
        serde_json::json!({}),
        "The provider refund could not be verified.",
    )
}

pub(super) async fn merge(
    cx: &OpCx<'_>,
    payment: &PaymentAttempt,
    local: &mut Vec<PaymentRefund>,
    remote: &Refund,
) -> Result<bool, Error> {
    if remote.id.is_empty()
        || payment
            .provider_id
            .as_ref()
            .is_some_and(|id| id != &remote.payment_id)
        || payment.currency != remote.amount.currency.code()
        || remote.amount.minor <= 0
    {
        return Err(mismatch());
    }

    let known = local
        .iter()
        .position(|row| row.provider_id.as_deref() == Some(&remote.id));
    let requested = local
        .iter()
        .position(|row| remote.reference == Some(row.id) && row.created_by_kind != "extension");
    let status = remote.status.key();
    if let Some(index) = requested {
        let row = &local[index];
        if row.submitted_at.is_none()
            || row.amount != remote.amount.minor
            || row.provider_id.as_deref().is_some_and(|id| id != remote.id)
        {
            return Err(mismatch());
        }
    }
    // A snapshot without metadata can have arrived before the response with our reference.
    if let (Some(previous), Some(index)) = (known, requested)
        && previous != index
    {
        let external = &local[previous];
        if external.created_by_kind != "extension" || external.amount != remote.amount.minor {
            return Err(mismatch());
        }
        let current = external.status.clone();
        let id = external.id;
        PaymentRefund::query()
            .filter(PaymentRefund::id.eq(id))
            .delete()
            .await
            .map_err(db_failed)?;
        let changed = apply(cx, &mut local[index], remote, latest(&current, status)).await?;
        local.swap_remove(previous);
        return Ok(changed);
    }

    if let Some(index) = requested.or(known) {
        let row = &mut local[index];
        if row.amount != remote.amount.minor
            || row.currency != remote.amount.currency.code()
            || (row.created_by_kind != "extension"
                && remote.reference.is_some_and(|id| id != row.id))
        {
            return Err(mismatch());
        }
        return apply(cx, row, remote, status).await;
    }

    let external = create!(PaymentRefund {
        payment_id: payment.id,
        provider_id: remote.id.clone(),
        amount: remote.amount.minor,
        currency: &payment.currency,
        full: false,
        status,
        next_check_at: refresh_at(cx.now, status)?,
        created_by_kind: "extension",
        created_at: cx.now,
        updated_at: cx.now,
    })
    .await
    .map_err(db_failed)?;
    local.push(external);
    Ok(true)
}

async fn apply(
    cx: &OpCx<'_>,
    row: &mut PaymentRefund,
    remote: &Refund,
    status: &str,
) -> Result<bool, Error> {
    let next = latest(&row.status, status);
    if row.provider_id.is_some() && next == row.status {
        return Ok(false);
    }
    let next_check_at = refresh_at(cx.now, next)?;
    let next = next.to_owned();
    row.update()
        .provider_id(remote.id.clone())
        .status(next)
        .updated_at(cx.now)
        .next_check_at(next_check_at)
        .await
        .map_err(db_failed)?;
    Ok(true)
}

fn latest<'a>(current: &'a str, observed: &'a str) -> &'a str {
    match (current, observed) {
        ("refunded" | "failed" | "canceled", _)
        | ("processing", "queued" | "pending")
        | ("pending", "queued") => current,
        _ => observed,
    }
}

fn refresh_at(now: Timestamp, status: &str) -> Result<Option<Timestamp>, Error> {
    match status {
        "refunded" | "failed" | "canceled" => Ok(None),
        _ => next_check(now).map(Some),
    }
}
