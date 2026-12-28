//! Order transitions run under the order's row lock. Stock and the held cart change in
//! the same transaction, before the dispatcher audits the transition and emits its event.

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::storage::Version;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::reads::{OrderSummary, summary};
use crate::catalog::{db_failed, next_version};
use crate::events::{OrderCancelled, OrderExpired, OrderFulfilled, OrderPaid, OrderVatReviewed};
use crate::models::{Order, OrderStatus, PaymentAttempt};
use crate::ops::{OpCx, Target, changed, errors, input::check_base};
use crate::payments;

#[derive(Clone, Copy, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CancellationState {
    Available,
    Pending,
    Blocked,
}

impl CancellationState {
    pub(crate) fn for_payment(payment: Option<&PaymentAttempt>) -> Self {
        let Some(payment) = payment else {
            return Self::Available;
        };
        if payment.confirmed_at.is_some() {
            Self::Blocked
        } else if payment.cancel_requested {
            Self::Pending
        } else if not_submitted(payment) || (payment.cancelable && payment.provider_id.is_some()) {
            Self::Available
        } else {
            Self::Blocked
        }
    }
}

fn not_submitted(payment: &PaymentAttempt) -> bool {
    payment.status == "requested" && payment.submitted_at.is_none()
}

pub(crate) fn vat_review_open(order: &Order) -> bool {
    order.vat_review.as_deref() == Some("pending")
        && !matches!(order.status, OrderStatus::Cancelled | OrderStatus::Expired)
}

/// A review records the tax decision. Any correction and refund are separate operations.
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Decision {
    VatDue,
    CorrectionRequired,
}

impl Decision {
    fn key(self) -> &'static str {
        match self {
            Self::VatDue => "vat_due",
            Self::CorrectionRequired => "correction_required",
        }
    }
}

#[derive(Clone, Copy)]
enum Change {
    Cancel(Version),
    CompleteCancellation,
    Fulfill(Version),
    Review(Version, Decision),
    Confirm,
    Expire,
}

/// Staff supply the version they saw. Internal confirmations and expiry act on the
/// current locked state, including a VAT assessment made since placement.
macro_rules! order_action {
    ($name:ident { $($field:ident: $ty:ty),* } => $change:expr) => {
        #[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub(crate) struct $name {
            pub(crate) order: Uuid,
            $($field: $ty,)*
        }

        impl $name {
            pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
                $(let $field = self.$field;)*
                $change.checked(cx, self.order).await.map(drop)
            }

            pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<OrderSummary>, Error> {
                $(let $field = self.$field;)*
                $change.execute(cx, self.order).await
            }
        }
    };
}

order_action!(CancelOrder { base_version: Version } => Change::Cancel(base_version));
order_action!(CompleteOrderCancellation {} => Change::CompleteCancellation);
order_action!(FulfillOrder { base_version: Version } => Change::Fulfill(base_version));
order_action!(ReviewOrderVat { base_version: Version, outcome: Decision } => Change::Review(base_version, outcome));
order_action!(ConfirmOrderPayment {} => Change::Confirm);
order_action!(ExpireOrder {} => Change::Expire);

impl Change {
    async fn checked(self, cx: &OpCx<'_>, id: Uuid) -> Result<Order, Error> {
        let order = payments::locked_order(id).await?;
        if let Self::Cancel(version) | Self::Fulfill(version) | Self::Review(version, _) = self {
            check_base("order", version, &order)?;
        }

        let allowed = match self {
            Self::Cancel(_) | Self::CompleteCancellation => {
                order.status == OrderStatus::AwaitingPayment
            }
            Self::Fulfill(_) => order.status == OrderStatus::Paid,
            Self::Review(_, _) => vat_review_open(&order),
            Self::Confirm => matches!(
                order.status,
                OrderStatus::AwaitingPayment | OrderStatus::Paid | OrderStatus::Fulfilled
            ),
            Self::Expire => {
                order.status == OrderStatus::AwaitingPayment && cx.now >= order.expires_at
            }
        };
        if !allowed {
            return Err(errors::conflict(
                "order_transition",
                json!({"status":order.status}),
                "The order cannot make this transition.",
            ));
        }
        Ok(order)
    }

    async fn execute(self, cx: &OpCx<'_>, id: Uuid) -> Result<Outcome<OrderSummary>, Error> {
        let mut order = self.checked(cx, id).await?;
        if matches!(self, Self::Confirm) && order.status != OrderStatus::AwaitingPayment {
            return Ok(Outcome::unchanged(summary(&order)?));
        }

        let receipt = match self {
            Self::Confirm => {
                let payment = payments::active(id)
                    .await?
                    .filter(|payment| {
                        payment.status == "paid"
                            && payment.confirmed_at.is_some()
                            && payment.settles_order
                    })
                    .ok_or_else(payment_in_progress)?;
                Some(payment)
            }
            Self::Expire if payments::active(id).await?.is_some() => {
                return Err(payment_in_progress());
            }
            Self::Cancel(_) | Self::CompleteCancellation => {
                if let Some(pending) = self.cancellation(cx, &order).await? {
                    return Ok(pending);
                }
                None
            }
            _ => None,
        };
        let version = next_version(order.version)?;
        let update = order
            .update()
            .version(version)
            .updated_at(cx.now)
            .updated_by_kind(cx.updated_by_kind())
            .updated_by_id(cx.updated_by_id());
        let update = match self {
            Self::Cancel(_) | Self::CompleteCancellation => {
                update.status(OrderStatus::Cancelled).cancelled_at(cx.now)
            }
            Self::Fulfill(_) => update.status(OrderStatus::Fulfilled).fulfilled_at(cx.now),
            Self::Review(_, decision) => update
                .vat_review(decision.key())
                .vat_reviewed_at(cx.now)
                .vat_reviewed_by_kind(cx.updated_by_kind())
                .vat_reviewed_by_id(cx.updated_by_id()),
            Self::Confirm => {
                let mut payment = receipt.ok_or_else(payment_in_progress)?;
                let oversold = take_stock(cx, id).await?;
                let payment_version = next_version(payment.version)?;
                let attention = payment
                    .attention
                    .clone()
                    .filter(|reason| reason != "stock_out_of_range");
                payment
                    .update()
                    .attention(attention)
                    .next_check_at(None::<laravel::time::Timestamp>)
                    .version(payment_version)
                    .updated_at(cx.now)
                    .updated_by_kind(cx.updated_by_kind())
                    .updated_by_id(cx.updated_by_id())
                    .await
                    .map_err(db_failed)?;
                update
                    .status(OrderStatus::Paid)
                    .paid_at(cx.now)
                    .payment_id(payment.id)
                    .oversold(oversold)
            }
            Self::Expire => update.status(OrderStatus::Expired).expired_at(cx.now),
        };
        update.await.map_err(db_failed)?;

        if matches!(self, Self::Confirm) {
            crate::order_mail::delivery::prepare(
                cx,
                &order,
                crate::order_mail::MailKind::Paid,
                None,
            )
            .await?;
        } else if matches!(
            self,
            Self::Cancel(_) | Self::CompleteCancellation | Self::Expire
        ) {
            crate::order_mail::delivery::close(cx, &order).await?;
        }
        if matches!(
            self,
            Self::Cancel(_) | Self::CompleteCancellation | Self::Confirm | Self::Expire
        ) {
            db::table("commerce_carts")
                .filter(col("id").eq(order.cart_id))
                .delete()
                .await
                .map_err(db_failed)?;
        }
        self.outcome(cx, &order)
    }

    /// A request by staff stays pending until the provider confirms non-payment. The
    /// order lock also prevents another attempt between cancellation and cart retirement.
    async fn cancellation(
        self,
        cx: &OpCx<'_>,
        order: &Order,
    ) -> Result<Option<Outcome<OrderSummary>>, Error> {
        let Some(mut payment) = payments::active(order.id).await? else {
            return if matches!(self, Self::CompleteCancellation) {
                Err(payment_in_progress())
            } else {
                Ok(None)
            };
        };
        let complete = matches!(self, Self::CompleteCancellation);
        let unsent = not_submitted(&payment);
        if complete {
            if payment.confirmed_at.is_some()
                || !payment.cancel_requested
                || !payments::ended(&payment.status)
            {
                return Err(payment_in_progress());
            }
        } else {
            match CancellationState::for_payment(Some(&payment)) {
                CancellationState::Available => {}
                CancellationState::Pending => return Ok(Some(Outcome::unchanged(summary(order)?))),
                CancellationState::Blocked => return Err(payment_in_progress()),
            }
        }
        let waiting = !complete && !unsent;
        let version = next_version(payment.version)?;
        let mut update = payment
            .update()
            .cancel_requested(waiting)
            .next_check_at(waiting.then_some(cx.now))
            .version(version)
            .updated_by_kind(cx.updated_by_kind())
            .updated_by_id(cx.updated_by_id())
            .updated_at(cx.now);
        if unsent {
            update = update.status("canceled");
        }
        update.await.map_err(db_failed)?;
        if waiting {
            return Ok(Some(payments::changed(
                cx,
                summary(order)?,
                order,
                payment.id,
                json!({"outcome":"pending"}),
            )));
        }
        Ok(None)
    }

    fn outcome(self, cx: &OpCx<'_>, order: &Order) -> Result<Outcome<OrderSummary>, Error> {
        let output = summary(order)?;
        let details = match self {
            Self::Cancel(_) | Self::CompleteCancellation => json!({"outcome":"cancelled"}),
            Self::Review(_, decision) => json!({"outcome":decision.key()}),
            Self::Confirm => json!({"oversold":order.oversold}),
            _ => json!({}),
        };
        macro_rules! completed {
            ($event:ident) => {
                changed(
                    output,
                    Target::Order,
                    Some(order.id),
                    &order.number,
                    details,
                    $event {
                        meta: cx.event_meta(),
                        order: order.id,
                    },
                )
            };
        }
        let mut result = match self {
            Self::Cancel(_) | Self::CompleteCancellation => completed!(OrderCancelled),
            Self::Fulfill(_) => completed!(OrderFulfilled),
            Self::Review(_, _) => completed!(OrderVatReviewed),
            Self::Confirm => completed!(OrderPaid),
            Self::Expire => completed!(OrderExpired),
        };
        result.audit.site = Some(order.site.clone());
        Ok(result)
    }
}

fn payment_in_progress() -> Error {
    errors::conflict(
        "payment_in_progress",
        json!({}),
        "Wait for a definitive payment result before changing the order.",
    )
}

/// Read the quantities frozen at placement and lock all variants in the same order across
/// payments. A shortage is allowed. If the count would fall below the signed 64-bit
/// minimum, the entire transition must roll back until staff correct the stock.
pub(crate) async fn take_stock(cx: &OpCx<'_>, order: Uuid) -> Result<bool, Error> {
    let rows: Vec<(Uuid, Option<i64>, i64, i64)> = db::table("commerce_order_lines as line")
        .join(
            "commerce_variants as v",
            col("v.id").eq(col("line.variant_id")),
        )
        .select(["v.id", "v.stock", "v.version", "line.quantity"])
        .filter(col("line.order_id").eq(order))
        .order_by(col("v.id"))
        .lock_for_update()
        .get()
        .await
        .map_err(db_failed)?;
    let mut oversold = false;
    for (id, stock, version, quantity) in rows {
        let Some(stock) = stock else { continue };
        let remaining = stock.checked_sub(quantity).ok_or_else(|| {
            errors::conflict(
                "stock_out_of_range",
                json!({"variant":id}),
                "The remaining stock would fall below the signed 64-bit minimum. \
                 Correct the variant's stock and retry this payment confirmation.",
            )
        })?;
        oversold |= remaining < 0;
        db::table("commerce_variants")
            .filter(col("id").eq(id))
            .update(values! {
                stock: remaining,
                version: next_version(version)?,
                updated_at: cx.now,
                updated_by_kind: cx.updated_by_kind(),
                updated_by_id: cx.updated_by_id(),
            })
            .await
            .map_err(db_failed)?;
    }
    Ok(oversold)
}
