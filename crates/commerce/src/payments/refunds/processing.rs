//! Poll the original payment before any refund POST, including after a worker crash.

use std::collections::BTreeSet;
use std::future::{Ready, ready};
use std::time::Duration;

use laravel::str::Uuid;
use laravel::stream::TryStreamExt;
use laravel::task;
use laravel::time::{Timestamp, ToSpan};
use oxleaf::Error;
use oxleaf::action::Outcome;
use serde::Deserialize;
use serde_json::json;

use super::{history, reconcile::merge, totals, touch};
use crate::catalog::db_failed;
use crate::markets::CommerceSettings;
use crate::models::PaymentRefund;
use crate::ops::{OpCx, errors};
use crate::payments::{
    Amount, PaymentStatus, ProviderError, Refund, RefundRequest, RefundStatus, changed, dispatch,
    find, locked_payment, matches_payment, provider, sync,
};
use crate::prices::stored_currency;

pub(super) fn next_check(now: Timestamp) -> Result<Timestamp, Error> {
    now.checked_add(Duration::from_mins(1))
        .map_err(errors::internal)
}

/// A failed lookup must leave the rest of the batch free to finish.
pub(crate) async fn run_due(now: Timestamp) -> Result<u64, Error> {
    // Visit each page by id within the same run. A slow provider can skip scheduler
    // ticks, and unchanged observations deliberately leave the due rows in place.
    let mut pages = PaymentRefund::query()
        .use_write_connection()
        .filter(PaymentRefund::next_check_at.le(now))
        .chunk_by_id(crate::payments::BATCH);
    let settings = crate::reads::settings().await?;
    let mut count = 0;
    let mut failure = None;
    while let Some(mut due) = pages.try_next().await.map_err(db_failed)? {
        combine_polls(&mut due);
        let results = task::map(due, 5, async |refund| {
            Ok::<_, Error>(process(&settings, refund).await)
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
    failure.map_or(Ok(count), Err)
}

/// A GET reconciles the entire payment. Only submissions need individual decisions.
fn combine_polls(due: &mut Vec<PaymentRefund>) {
    let submission =
        |row: &PaymentRefund| matches!(row.status.as_str(), "requested" | "submitting");
    let mut polled: BTreeSet<_> = due
        .iter()
        .filter(|row| submission(row))
        .map(|row| row.payment_id)
        .collect();
    due.retain(|row| submission(row) || polled.insert(row.payment_id));
}

async fn process(settings: &CommerceSettings, refund: PaymentRefund) -> Result<(), Error> {
    let payment = find(refund.payment_id).await?;
    let unresolved = async || {
        if refund.status != "submitting" {
            return Ok(());
        }
        dispatch(RecordRefund {
            payment: payment.id,
            refund: refund.id,
            result: Some(ResultOfCheck::NoResult),
        })
        .await
    };
    let (Some(id), Ok(gateway)) = (payment.provider_id.as_deref(), provider(settings, &payment))
    else {
        return unresolved().await;
    };
    let Ok(Ok(observed)) = task::timeout(10.seconds(), gateway.get(id)).await else {
        return unresolved().await;
    };
    if observed.status != PaymentStatus::Paid || !matches_payment(&payment, &observed) {
        return unresolved().await;
    }

    let current = match sync::record(&payment, observed, false).await {
        Ok(current) => current,
        Err(error) => {
            unresolved().await?;
            return Err(error);
        }
    };
    if refund.status != "requested"
        || current.status != PaymentStatus::Paid
        || !matches_payment(&payment, &current)
    {
        return unresolved().await;
    }
    let available = current.refundable.unwrap_or_default();

    let request = RefundRequest {
        request_id: refund.id,
        payment_id: id.to_owned(),
        amount: Amount::new(refund.amount, stored_currency(&refund.currency)?),
    };
    if !dispatch(ClaimRefund {
        payment: payment.id,
        refund: refund.id,
        available: Some(available),
    })
    .await?
    {
        return Ok(());
    }

    // The durable claim is the last point at which the request is known to be unsent.
    let response = task::timeout(10.seconds(), gateway.refund(&request))
        .await
        .unwrap_or(Err(ProviderError::Unavailable));
    dispatch(RecordRefund::submitted(payment.id, refund.id, response)).await
}

/// Only a committed, still-eligible reservation can become a submission.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClaimRefund {
    payment: Uuid,
    refund: Uuid,
    #[serde(skip)]
    available: Option<i64>,
}

impl ClaimRefund {
    pub(crate) fn validate(&self, _: &OpCx<'_>) -> Ready<Result<(), Error>> {
        ready(self.available.map(drop).ok_or_else(missing_observation))
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<bool>, Error> {
        let (order, mut payment) = locked_payment(self.payment).await?;
        let mut refunds = history(self.payment).await?;
        let Some(index) = refunds.iter().position(|row| row.id == self.refund) else {
            return Ok(Outcome::unchanged(false));
        };
        let mut refund = refunds.swap_remove(index);
        if refund.status != "requested"
            || refund.submitted_at.is_some()
            || refund.next_check_at.is_none_or(|next| next > cx.now)
        {
            return Ok(Outcome::unchanged(false));
        }

        let available = self.available.ok_or_else(missing_observation)?;
        let allowed =
            refund.amount <= available && refund.amount <= totals(&payment, &refunds).remaining;
        let (status, submitted, next) = if allowed {
            ("submitting", Some(cx.now), Some(next_check(cx.now)?))
        } else {
            ("failed", None, None)
        };
        refund
            .update()
            .status(status)
            .submitted_at(submitted)
            .next_check_at(next)
            .updated_at(cx.now)
            .await
            .map_err(db_failed)?;
        touch(cx, &mut payment, &refunds, 0).await?;
        Ok(changed(
            cx,
            allowed,
            &order,
            self.payment,
            json!({"refund":self.refund,"status":status}),
        ))
    }
}

enum ResultOfCheck {
    NoResult,
    Submitted(Result<Refund, ProviderError>),
}

/// Record a POST result or mark an interrupted submission as uncertain.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordRefund {
    payment: Uuid,
    refund: Uuid,
    #[serde(skip)]
    result: Option<ResultOfCheck>,
}

impl RecordRefund {
    pub(crate) fn submitted(
        payment: Uuid,
        refund: Uuid,
        response: Result<Refund, ProviderError>,
    ) -> Self {
        Self {
            payment,
            refund,
            result: Some(ResultOfCheck::Submitted(response)),
        }
    }

    pub(crate) fn validate(&self, _: &OpCx<'_>) -> Ready<Result<(), Error>> {
        ready(
            self.result
                .as_ref()
                .map(drop)
                .ok_or_else(missing_observation),
        )
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<()>, Error> {
        let (order, mut payment) = locked_payment(self.payment).await?;
        let mut refunds = history(self.payment).await?;
        let Some(row) = refunds.iter_mut().find(|row| row.id == self.refund) else {
            return Ok(Outcome::unchanged(()));
        };
        let result = self.result.ok_or_else(missing_observation)?;
        let status = match result {
            ResultOfCheck::Submitted(Ok(remote))
                if remote.reference == Some(self.refund)
                    && remote.amount.minor == row.amount
                    && remote.amount.currency.code() == row.currency
                    && Some(remote.payment_id.as_str()) == payment.provider_id.as_deref()
                    && !remote.id.is_empty() =>
            {
                let known = refunds
                    .iter()
                    .any(|r| r.provider_id.as_deref() == Some(&remote.id));
                if !merge(cx, &payment, &mut refunds, &remote).await? {
                    return Ok(Outcome::unchanged(()));
                }
                let accepted = if known
                    || matches!(remote.status, RefundStatus::Failed | RefundStatus::Canceled)
                {
                    0
                } else {
                    remote.amount.minor
                };
                touch(cx, &mut payment, &refunds, accepted).await?;
                remote.status.key()
            }
            ResultOfCheck::NoResult if row.next_check_at.is_none_or(|next| next > cx.now) => {
                return Ok(Outcome::unchanged(()));
            }
            result => {
                let failed = matches!(
                    result,
                    ResultOfCheck::Submitted(Err(ProviderError::Rejected))
                );
                let unresolved =
                    row.status == "submitting" || (failed && row.status == "uncertain");
                if row.provider_id.is_some() || !unresolved {
                    return Ok(Outcome::unchanged(()));
                }
                let (status, next) = if failed {
                    ("failed", None)
                } else {
                    ("uncertain", Some(next_check(cx.now)?))
                };
                row.update()
                    .status(status)
                    .next_check_at(next)
                    .updated_at(cx.now)
                    .await
                    .map_err(db_failed)?;
                touch(cx, &mut payment, &refunds, 0).await?;
                status
            }
        };
        Ok(changed(
            cx,
            (),
            &order,
            self.payment,
            json!({"refund":self.refund,"status":status}),
        ))
    }
}

fn missing_observation() -> Error {
    errors::invalid_input("", "missing", "A provider result is required.")
}
