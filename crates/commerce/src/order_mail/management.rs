//! Order mail history and new deliveries use the permissions of the original order site.

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{Outcome, ReadCx};
use oxleaf::query::Page;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{MailKind, delivery, requested};
use crate::capabilities::ORDERS_VIEW;
use crate::catalog::db_failed;
use crate::models::{Order, OrderMail, OrderStatus};
use crate::ops::input::{Paging, WireTime};
use crate::ops::{OpCx, errors};
use crate::payments;

/// Delivery metadata only. The address and private link belong to the outgoing message.
#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct MailSummary {
    pub(crate) id: Uuid,
    order: Uuid,
    kind: String,
    status: String,
    reason: Option<String>,
    attempts: i64,
    manual: bool,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    created_at: Timestamp,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    completed_at: Option<Timestamp>,
}

impl From<&OrderMail> for MailSummary {
    fn from(mail: &OrderMail) -> Self {
        Self {
            id: mail.id,
            order: mail.order_id,
            kind: mail.kind.clone(),
            status: mail.status.clone(),
            reason: mail.reason.clone(),
            attempts: mail.attempts,
            manual: mail.request_id.is_some(),
            created_at: mail.created_at,
            completed_at: mail.completed_at,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrderMailList {
    order: Uuid,
    page: Option<u32>,
    per_page: Option<u32>,
}

impl OrderMailList {
    pub(crate) fn for_order(order: Uuid, page: Option<u32>, per_page: Option<u32>) -> Self {
        Self {
            order,
            page,
            per_page,
        }
    }

    pub(crate) async fn run(self, cx: &ReadCx<'_>) -> Result<Page<MailSummary>, Error> {
        let site = Order::query()
            .use_write_connection()
            .filter(Order::id.eq(self.order))
            .value(Order::site)
            .await
            .map_err(db_failed)?
            .ok_or_else(|| errors::not_found("order", self.order))?;
        cx.access()
            .capability(cx.principal(), ORDERS_VIEW.into(), Some(&site))
            .await?;

        let paging = Paging::checked(self.page, self.per_page)?;
        let query = OrderMail::query()
            .use_write_connection()
            .filter(OrderMail::order_id.eq(self.order));
        let total = query.count().await.map_err(db_failed)?;
        let mails: Vec<OrderMail> = query
            .order_by(OrderMail::created_at.desc())
            .order_by(OrderMail::id.desc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        Ok(paging.page(mails.iter().map(MailSummary::from).collect(), total))
    }
}

/// Request one new delivery to the buyer recorded at checkout.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResendOrderMail {
    pub(crate) order: Uuid,
    kind: MailKind,
    /// Reuse this UUID only for an identical retry on the same order.
    request_id: Uuid,
}

impl ResendOrderMail {
    #[expect(
        clippy::unused_self,
        reason = "the order and request must be checked together under the order lock"
    )]
    pub(crate) fn validate(&self, _: &OpCx<'_>) -> std::future::Ready<Result<(), Error>> {
        std::future::ready(Ok(()))
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<MailSummary>, Error> {
        let order = payments::locked_order(self.order).await?;
        if let Some(previous) = OrderMail::query()
            .use_write_connection()
            .filter(OrderMail::request_id.eq(self.request_id))
            .first()
            .await
            .map_err(db_failed)?
        {
            if previous.order_id != order.id || previous.kind != self.kind.key() {
                return Err(reused_request());
            }
            return Ok(Outcome::unchanged(MailSummary::from(&previous)));
        }

        if self.kind == MailKind::Paid && !settled(&order) {
            return Err(errors::conflict(
                "order_not_paid",
                json!({}),
                "Only a settled order with a positive total has a payment receipt.",
            ));
        }
        let mail = delivery::prepare(cx, &order, self.kind, Some(self.request_id)).await?;
        Ok(requested(cx, MailSummary::from(&mail), &order, &mail))
    }
}

pub(crate) fn settled(order: &Order) -> bool {
    matches!(order.status, OrderStatus::Paid | OrderStatus::Fulfilled)
        && order.gross > 0
        && !order.no_payment_required
        && order.payment_id.is_some()
        && order.paid_at.is_some()
}

pub(super) fn reused_request() -> Error {
    errors::conflict(
        "mail_request_reused",
        json!({}),
        "This request ID was used for a different order or message.",
    )
}
