//! Staff see attempts on the order's site. Reviewing a receipt never moves money.

use std::collections::BTreeMap;

use laravel::db::{self, FromRow};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::action::{Outcome, ReadCx};
use oxleaf::query::Page;
use oxleaf::storage::Version;
use oxleaf::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::refunds::{self, RefundView};
use crate::capabilities::{ORDERS_MANAGE, ORDERS_VIEW};
use crate::catalog::{db_failed, next_version};
use crate::models::{Order, PaymentAttempt, PaymentRefund};
use crate::ops::input::{Paging, WireTime, check_base, stored_version};
use crate::ops::{OpCx, errors};
use crate::orders;

/// The attempt and its balance, independent of order fulfillment.
#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct PaymentSummary {
    pub(crate) id: Uuid,
    order: Uuid,
    pub(crate) site: String,
    pub(crate) payment_reference: String,
    pub(crate) gateway: String,
    #[serde(skip)]
    pub(crate) mode: String,
    pub(crate) currency: String,
    pub(crate) amount: i64,
    pub(crate) status: String,
    pub(crate) financial_status: FinancialStatus,
    pub(crate) refunded: i64,
    pub(crate) reserved: i64,
    pub(crate) remaining: i64,
    pub(crate) charged_back: i64,
    attention: Option<String>,
    pub(crate) attention_reasons: Vec<String>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    chargeback_opened_at: Option<Timestamp>,
    pub(crate) reviewed_reason: Option<String>,
    pub(crate) reviewed_by: Option<Reviewer>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    pub(crate) reviewed_at: Option<Timestamp>,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
}

#[derive(Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FinancialStatus {
    Unconfirmed,
    Paid,
    PartiallyRefunded,
    Refunded,
    ChargedBack,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct Reviewer {
    pub(crate) kind: String,
    pub(crate) id: Option<Uuid>,
}

pub(crate) async fn summary(
    attempt: &PaymentAttempt,
    order: &Order,
) -> Result<PaymentSummary, Error> {
    let refunds = refunds::history(attempt.id).await?;
    PaymentSummary::new(attempt, &order.site, &order.number, &refunds)
}

impl PaymentSummary {
    fn new(
        payment: &PaymentAttempt,
        site: &str,
        order_number: &str,
        history: &[PaymentRefund],
    ) -> Result<Self, Error> {
        let totals = refunds::totals(payment, history);
        let financial_status = if payment.confirmed_at.is_none() {
            FinancialStatus::Unconfirmed
        } else if payment.charged_back > 0 {
            FinancialStatus::ChargedBack
        } else if totals.refunded >= payment.amount {
            FinancialStatus::Refunded
        } else if totals.refunded > 0 {
            FinancialStatus::PartiallyRefunded
        } else {
            FinancialStatus::Paid
        };
        let mut reasons = Vec::new();
        if payment.chargeback_opened_at.is_some() {
            reasons.push("chargeback".to_owned());
        }
        reasons.extend(payment.attention.clone());
        if history.iter().any(|refund| refund.status == "uncertain") {
            reasons.push("refund_uncertain".to_owned());
        }
        Ok(Self {
            id: payment.id,
            order: payment.order_id,
            site: site.to_owned(),
            payment_reference: super::reference(order_number, payment.attempt_number),
            gateway: payment.gateway.clone(),
            mode: payment.mode.clone(),
            currency: payment.currency.clone(),
            amount: payment.amount,
            status: payment.status.clone(),
            financial_status,
            refunded: totals.refunded,
            reserved: totals.reserved,
            remaining: totals.remaining,
            charged_back: payment.charged_back,
            attention: reasons.first().cloned(),
            attention_reasons: reasons,
            chargeback_opened_at: payment.chargeback_opened_at,
            reviewed_reason: payment.reviewed_reason.clone(),
            reviewed_by: payment.reviewed_by_kind.as_ref().map(|kind| Reviewer {
                kind: kind.clone(),
                id: payment.reviewed_by_id,
            }),
            reviewed_at: payment.reviewed_at,
            version: stored_version(payment.version)?,
            created_at: payment.created_at,
        })
    }
}

/// A page of attempts. Set `attention` to true for the outstanding worklist.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PaymentList {
    site: Option<String>,
    order: Option<Uuid>,
    attention: Option<bool>,
    page: Option<u32>,
    per_page: Option<u32>,
}

impl PaymentList {
    pub(crate) async fn for_order(
        cx: &ReadCx<'_>,
        order: Uuid,
        page: Option<u32>,
        per_page: Option<u32>,
    ) -> Result<Page<PaymentSummary>, Error> {
        let site = Order::query()
            .use_write_connection()
            .filter(Order::id.eq(order))
            .value(Order::site)
            .await
            .map_err(db_failed)?
            .ok_or_else(|| errors::not_found("order", order))?;
        Self {
            site: Some(site),
            order: Some(order),
            attention: None,
            page,
            per_page,
        }
        .run(cx)
        .await
    }

    pub(crate) async fn run(self, cx: &ReadCx<'_>) -> Result<Page<PaymentSummary>, Error> {
        let sites = orders::visible_sites(cx, self.site.as_deref()).await?;
        let paging = Paging::checked(self.page, self.per_page)?;
        let mut query = db::table("commerce_payments")
            .use_write_connection()
            .join("commerce_orders", Order::id.eq(PaymentAttempt::order_id))
            .filter(Order::site.is_in(sites));
        if let Some(order) = self.order {
            query = query.filter(PaymentAttempt::order_id.eq(order));
        }
        if let Some(attention) = self.attention {
            let pending = PaymentAttempt::attention.is_not_null()
                | PaymentAttempt::chargeback_opened_at.is_not_null()
                | PaymentAttempt::id.is_in(
                    PaymentRefund::query()
                        .filter(PaymentRefund::status.eq("uncertain"))
                        .select_column(PaymentRefund::payment_id),
                );
            query = query.filter(if attention { pending } else { !pending });
        }
        let total = query.count().await.map_err(db_failed)?;
        let query = query.order_by(PaymentAttempt::created_at.desc());
        let query = if self.order.is_some() {
            query.order_by(PaymentAttempt::attempt_number.desc())
        } else {
            query
        };
        let rows: Vec<PaymentRow> = query
            .select([
                "commerce_payments.*",
                "commerce_orders.site",
                "commerce_orders.number",
            ])
            .order_by(PaymentAttempt::id.desc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;

        let ids = rows.iter().map(|row| row.attempt.id).collect::<Vec<_>>();
        let mut history = BTreeMap::<Uuid, Vec<PaymentRefund>>::new();
        if !ids.is_empty() {
            let refunds = PaymentRefund::query()
                .use_write_connection()
                .filter(PaymentRefund::payment_id.is_in(ids))
                .get()
                .await
                .map_err(db_failed)?;
            for refund in refunds {
                history.entry(refund.payment_id).or_default().push(refund);
            }
        }
        let items = rows
            .iter()
            .map(|row| {
                let refunds = history.get(&row.attempt.id).map_or(&[][..], Vec::as_slice);
                PaymentSummary::new(&row.attempt, &row.site, &row.order_number, refunds)
            })
            .collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }
}

struct PaymentRow {
    attempt: PaymentAttempt,
    site: String,
    order_number: String,
}

impl FromRow for PaymentRow {
    fn from_row(row: &db::Row) -> laravel::Result<Self> {
        Ok(Self {
            attempt: PaymentAttempt::from_row(row)?,
            site: row.try_get("site")?,
            order_number: row.try_get("number")?,
        })
    }
}

/// Inspect one attempt and its refund history.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PaymentGet {
    payment: Uuid,
}

/// Only an order manager can resume an open checkout.
#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct PaymentDetail {
    #[serde(flatten)]
    summary: PaymentSummary,
    refunds: Vec<RefundView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    checkout_url: Option<String>,
}

impl PaymentGet {
    pub(crate) async fn run(self, cx: &ReadCx<'_>) -> Result<PaymentDetail, Error> {
        let attempt = super::find(self.payment).await?;
        let order = orders::find(attempt.order_id).await?;
        cx.access()
            .capability(cx.principal(), ORDERS_VIEW.into(), Some(&order.site))
            .await?;
        let refunds = refunds::history(self.payment).await?;
        Ok(PaymentDetail {
            summary: PaymentSummary::new(&attempt, &order.site, &order.number, &refunds)?,
            refunds: refunds.iter().map(refunds::view).collect(),
            checkout_url: checkout_url(cx, &order, &attempt).await?,
        })
    }
}

async fn checkout_url(
    cx: &ReadCx<'_>,
    order: &Order,
    attempt: &PaymentAttempt,
) -> Result<Option<String>, Error> {
    if attempt.status != "open"
        || attempt.cancel_requested
        || !super::start::payable(order, cx.now())
    {
        return Ok(None);
    }
    match cx
        .access()
        .capability(cx.principal(), ORDERS_MANAGE.into(), Some(&order.site))
        .await
    {
        Ok(()) => super::checkout_url(order, attempt, cx.now()).await,
        Err(error) if error.kind == ErrorKind::PermissionDenied => Ok(None),
        Err(error) => Err(error),
    }
}

/// Acknowledge the financial exception on the version the manager inspected.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReviewPayment {
    pub(crate) payment: Uuid,
    base_version: Version,
    /// Name the financial issue when several are awaiting review.
    reason: Option<String>,
}

impl ReviewPayment {
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check(&super::find(self.payment).await?).map(drop)
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<PaymentSummary>, Error> {
        let (order, mut payment) = super::locked_payment(self.payment).await?;
        let reason = self.check(&payment)?.to_owned();
        let details = json!({"reviewed":reason});
        let version = next_version(payment.version)?;
        let history = refunds::history(self.payment).await?;
        let mut update = payment
            .update()
            .reviewed_reason(&reason)
            .reviewed_at(cx.now)
            .reviewed_by_kind(cx.updated_by_kind())
            .reviewed_by_id(cx.updated_by_id())
            .updated_by_kind(cx.updated_by_kind())
            .updated_by_id(cx.updated_by_id())
            .updated_at(cx.now)
            .version(version);
        if reason == "chargeback" {
            update = update.chargeback_opened_at(None::<Timestamp>);
        } else {
            update = update.attention(None::<String>);
        }
        update.await.map_err(db_failed)?;
        Ok(super::changed(
            cx,
            PaymentSummary::new(&payment, &order.site, &order.number, &history)?,
            &order,
            self.payment,
            details,
        ))
    }

    fn check(&self, payment: &PaymentAttempt) -> Result<&'static str, Error> {
        check_base("payment", self.base_version, payment)?;
        let receipt = match payment.attention.as_deref() {
            Some("late_payment") => Some("late_payment"),
            Some("duplicate_payment") => Some("duplicate_payment"),
            _ => None,
        };
        let bank = payment.chargeback_opened_at.map(|_| "chargeback");
        let mut choices = bank.into_iter().chain(receipt).filter(|reason| {
            self.reason
                .as_deref()
                .is_none_or(|selected| selected == *reason)
        });
        if let Some(reason) = choices.next()
            && choices.next().is_none()
        {
            return Ok(reason);
        }
        Err(errors::conflict(
            "payment_review",
            json!({}),
            "Select one open financial exception to acknowledge.",
        ))
    }
}
