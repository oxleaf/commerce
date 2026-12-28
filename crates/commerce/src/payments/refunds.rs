//! Reserve an exact amount on one confirmed payment. Refunds never change the order.

mod processing;
mod reconcile;

use std::future::{Ready, ready};

use laravel::db;
use laravel::model::create;
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::storage::Version;
use oxleaf_money::Currency;
use serde::{Deserialize, Serialize};
use serde_json::json;

pub(crate) use processing::{ClaimRefund, RecordRefund, run_due};
pub(crate) use reconcile::reconcile;

use super::{changed, locked_payment, provider};
use crate::catalog::{db_failed, next_version};
use crate::models::{PaymentAttempt, PaymentRefund};
use crate::ops::{OpCx, errors, input::check_base};

/// The request identity also identifies this refund if the initial response is lost.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RefundPayment {
    pub(crate) payment: Uuid,
    /// Reuse this UUID only for an identical retry on this payment.
    request_id: Uuid,
    /// Positive minor units in the payment currency. Omit for the remaining amount.
    amount: Option<i64>,
}

/// A refund as seen by staff. Only a refunded amount has been returned.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub(crate) struct RefundView {
    pub(crate) id: Uuid,
    pub(crate) amount: i64,
    pub(crate) currency: String,
    pub(crate) status: String,
    pub(crate) source: &'static str,
}

pub(crate) fn view(refund: &PaymentRefund) -> RefundView {
    RefundView {
        id: refund.id,
        amount: refund.amount,
        currency: refund.currency.clone(),
        status: refund.status.clone(),
        source: source(&refund.created_by_kind),
    }
}

pub(crate) fn source(created_by_kind: &str) -> &'static str {
    if created_by_kind == "extension" {
        "dashboard"
    } else {
        "commerce"
    }
}

/// The payment state confirmed by an administrator.
pub(crate) struct RefundConfirmation {
    pub(crate) order: Uuid,
    pub(crate) currency: Currency,
    pub(crate) version: Version,
}

/// The local charge and the provider balance each impose a ceiling.
#[derive(Default)]
pub(crate) struct Totals {
    pub(crate) refunded: i64,
    pub(crate) reserved: i64,
    pub(crate) remaining: i64,
}

pub(crate) fn totals(payment: &PaymentAttempt, refunds: &[PaymentRefund]) -> Totals {
    let mut totals = Totals::default();
    let mut available = payment.refundable.unwrap_or_default();
    for refund in refunds {
        match refund.status.as_str() {
            "refunded" => totals.refunded = totals.refunded.saturating_add(refund.amount),
            "failed" | "canceled" => {}
            _ => {
                totals.reserved = totals.reserved.saturating_add(refund.amount);
                // The provider balance already includes refunds it has acknowledged.
                if refund.provider_id.is_none() {
                    available = available.saturating_sub(refund.amount);
                }
            }
        }
    }
    if payment.status == "paid" && payment.confirmed_at.is_some() && payment.provider_id.is_some() {
        totals.remaining = payment
            .amount
            .saturating_sub(payment.charged_back)
            .saturating_sub(totals.refunded)
            .saturating_sub(totals.reserved)
            .min(available)
            .max(0);
    }
    totals
}

impl RefundPayment {
    pub(crate) const fn new(payment: Uuid, request_id: Uuid, amount: Option<i64>) -> Self {
        Self {
            payment,
            request_id,
            amount,
        }
    }

    pub(crate) fn validate(&self, _: &OpCx<'_>) -> Ready<Result<(), Error>> {
        if self.amount.is_some_and(|amount| amount <= 0) {
            return ready(Err(errors::invalid_input(
                "/amount",
                "range",
                "A partial refund must be positive.",
            )));
        }
        ready(Ok(()))
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<RefundView>, Error> {
        self.reserve(cx, None).await
    }

    pub(crate) async fn reserve(
        self,
        cx: &OpCx<'_>,
        confirmed: Option<RefundConfirmation>,
    ) -> Result<Outcome<RefundView>, Error> {
        let (order, mut payment) = locked_payment(self.payment).await?;
        if let Some(confirmed) = &confirmed
            && (order.id != confirmed.order || payment.currency != confirmed.currency.code())
        {
            return Err(errors::conflict(
                "refund_payment_mismatch",
                json!({}),
                "The payment does not match the confirmed order and currency.",
            ));
        }
        if let Some(previous) = PaymentRefund::query()
            .use_write_connection()
            .filter(PaymentRefund::id.eq(self.request_id))
            .first()
            .await
            .map_err(db_failed)?
        {
            if previous.payment_id != self.payment
                || previous.created_by_kind == "extension"
                || previous.full != self.amount.is_none()
                || self.amount.is_some_and(|amount| amount != previous.amount)
            {
                return Err(reused_request());
            }
            return Ok(Outcome::unchanged(view(&previous)));
        }

        // A committed reservation advanced the payment's version. Only a fresh request
        // needs to compare with the current version.
        if let Some(confirmed) = confirmed {
            check_base("payment", confirmed.version, &payment)?;
        }

        // A provider can key its idempotency cache across both payments and refunds.
        if PaymentAttempt::query()
            .use_write_connection()
            .filter(PaymentAttempt::id.eq(self.request_id))
            .exists()
            .await
            .map_err(db_failed)?
        {
            return Err(reused_request());
        }
        let refunds = history(payment.id).await?;
        let remaining = totals(&payment, &refunds).remaining;
        let amount = self.amount.unwrap_or(remaining);
        if amount <= 0 || amount > remaining {
            return Err(errors::conflict(
                "refund_unavailable",
                json!({"remaining":remaining}),
                "This payment does not have enough refundable funds.",
            ));
        }
        provider(cx.settings, &payment)?;

        let refund = create!(PaymentRefund {
            id: self.request_id,
            payment_id: self.payment,
            amount,
            currency: &payment.currency,
            full: self.amount.is_none(),
            status: "requested",
            next_check_at: cx.now,
            created_by_kind: cx.updated_by_kind(),
            created_by_id: cx.updated_by_id(),
            created_at: cx.now,
            updated_at: cx.now,
        })
        .await
        .map_err(|error| {
            if db::is_unique_violation(&error) {
                reused_request()
            } else {
                db_failed(error)
            }
        })?;
        touch(cx, &mut payment, &refunds, 0).await?;
        Ok(changed(
            cx,
            view(&refund),
            &order,
            self.payment,
            json!({"refund":refund.id,"amount":amount,"currency":refund.currency,"status":refund.status}),
        ))
    }
}

fn reused_request() -> Error {
    errors::conflict(
        "refund_request_reused",
        json!({}),
        "This request identity was used for different terms.",
    )
}

pub(crate) async fn history(payment: Uuid) -> Result<Vec<PaymentRefund>, Error> {
    PaymentRefund::query()
        .use_write_connection()
        .filter(PaymentRefund::payment_id.eq(payment))
        .order_by(PaymentRefund::created_at.asc())
        .order_by(PaymentRefund::id.asc())
        .get()
        .await
        .map_err(db_failed)
}

/// A full return resolves an extra receipt. Uncertain refunds are listed independently.
pub(crate) fn attention(
    payment: &PaymentAttempt,
    refunds: &[PaymentRefund],
    current: Option<String>,
) -> Option<String> {
    match current.as_deref() {
        Some("duplicate_payment" | "late_payment")
            if totals(payment, refunds).refunded >= payment.amount =>
        {
            None
        }
        _ => current,
    }
}

async fn touch(
    cx: &OpCx<'_>,
    payment: &mut PaymentAttempt,
    refunds: &[PaymentRefund],
    accepted: i64,
) -> Result<(), Error> {
    let version = next_version(payment.version)?;
    let attention = attention(payment, refunds, payment.attention.clone());
    let refundable = payment
        .refundable
        .map(|limit| limit.saturating_sub(accepted).max(0));
    payment
        .update()
        .version(version)
        .attention(attention)
        .refundable(refundable)
        .updated_at(cx.now)
        .updated_by_kind(cx.updated_by_kind())
        .updated_by_id(cx.updated_by_id())
        .await
        .map_err(db_failed)
}
