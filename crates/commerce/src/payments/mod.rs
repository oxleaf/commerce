//! A payment attempt belongs to one order. The order and its frozen amounts survive retries.

pub(crate) mod gateways;
mod mollie;
mod provider;
pub(crate) mod reads;
pub(crate) mod refunds;
pub(crate) mod start;
pub(crate) mod sync;
pub use provider::*;

use std::sync::Arc;

use laravel::http::client::reqwest::Url;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{Action, Dispatcher, Outcome, Principal};
use serde_json::Value;

use crate::Commerce;
use crate::access::Guarded;
use crate::catalog::db_failed;
use crate::events::PaymentUpdated;
use crate::markets::CommerceSettings;
use crate::models::{Order, PaymentAttempt};
use crate::ops::{self, OpCx, Target, errors};

pub(crate) async fn dispatch<A: Action>(action: A) -> Result<A::Output, Error> {
    laravel::resolve::<Dispatcher>()
        .await
        .map_err(errors::internal)?
        .dispatch(&Principal::extension::<Commerce>(), action)
        .await
}

pub(crate) async fn manage(cx: &impl Guarded, payment: Uuid) -> Result<(), Error> {
    crate::orders::manage(cx, find(payment).await?.order_id).await
}

pub(crate) fn reference(order_number: &str, attempt_number: i64) -> String {
    format!("{order_number}-{attempt_number:02}")
}

pub(crate) async fn find(id: Uuid) -> Result<PaymentAttempt, Error> {
    PaymentAttempt::query()
        .use_write_connection()
        .filter(PaymentAttempt::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("payment", id))
}

pub(crate) async fn locked_order(id: Uuid) -> Result<Order, Error> {
    Order::query()
        .lock_for_update()
        .filter(Order::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("order", id))
}

/// Every writer locks the order before its attempts, including refund and cancellation work.
pub(crate) async fn locked_payment(id: Uuid) -> Result<(Order, PaymentAttempt), Error> {
    let order = locked_order(find(id).await?.order_id).await?;
    let payment = PaymentAttempt::query()
        .lock_for_update()
        .filter(PaymentAttempt::id.eq(id) & PaymentAttempt::order_id.eq(order.id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("payment", id))?;
    Ok((order, payment))
}

/// A pending settlement or cancellation keeps the order locked even after the external
/// payment itself became terminal. Writers hold the order lock before checking.
pub(crate) async fn active(order: Uuid) -> Result<Option<PaymentAttempt>, Error> {
    PaymentAttempt::query()
        .use_write_connection()
        .filter(PaymentAttempt::order_id.eq(order) & ongoing())
        .order_by(PaymentAttempt::settles_order.desc())
        .first()
        .await
        .map_err(db_failed)
}

fn ongoing() -> laravel::db::Condition {
    PaymentAttempt::status.is_in([
        "requested",
        "creating",
        "uncertain",
        "open",
        "pending",
        "authorized",
    ]) | PaymentAttempt::settles_order.eq(true)
        | PaymentAttempt::cancel_requested.eq(true)
}

pub(crate) fn ended(status: &str) -> bool {
    matches!(status, "failed" | "canceled" | "expired")
}

/// Prioritize a verified receipt over any earlier or later hosted link. In particular
/// stock recovery must never ask the customer to pay a second time.
pub(crate) async fn checkout_url(
    order: &Order,
    attempt: &PaymentAttempt,
    now: Timestamp,
) -> Result<Option<String>, Error> {
    if attempt.status != "open" || attempt.cancel_requested || !start::payable(order, now) {
        return Ok(None);
    }
    let Some(current) = active(order.id).await?.filter(|current| {
        current.id == attempt.id && current.status == "open" && !current.cancel_requested
    }) else {
        return Ok(None);
    };
    current
        .checkout_url
        .as_deref()
        .map(laravel::crypt::decrypt::<String>)
        .transpose()
        .map_err(errors::internal)
}

const BATCH: u64 = 50;

/// A disabled gateway must still recognize previously submitted payments. A live
/// credential must never be used for a test attempt or vice versa.
pub(crate) fn original_provider(
    settings: &CommerceSettings,
    gateway: &str,
    mode: &str,
) -> Option<Arc<dyn PaymentProvider>> {
    settings
        .payment_provider(gateway)
        .filter(|provider| provider.mode().key() == mode)
}

fn provider(
    settings: &CommerceSettings,
    attempt: &PaymentAttempt,
) -> Result<Arc<dyn PaymentProvider>, Error> {
    original_provider(settings, &attempt.gateway, &attempt.mode).ok_or_else(gateways::unavailable)
}

fn matches_payment(attempt: &PaymentAttempt, observed: &Payment) -> bool {
    observed.reference == attempt.id
        && observed.mode.key() == attempt.mode
        && observed.amount.minor == attempt.amount
        && observed.amount.currency.code() == attempt.currency
        && !observed.id.is_empty()
        && attempt
            .provider_id
            .as_ref()
            .is_none_or(|id| id == &observed.id)
        && observed.charged_back >= 0
        && observed.refundable.is_none_or(|amount| amount >= 0)
        && observed.checkout_url.as_deref().is_none_or(|value| {
            Url::parse(value).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.has_host()
                    && url.username().is_empty()
                    && url.password().is_none()
            })
        })
}

pub(crate) fn changed<T>(
    cx: &OpCx<'_>,
    output: T,
    order: &Order,
    payment: Uuid,
    mut details: Value,
) -> Outcome<T> {
    details["payment"] = serde_json::json!(payment);
    let mut result = ops::changed(
        output,
        Target::Order,
        Some(order.id),
        &order.number,
        details,
        PaymentUpdated {
            meta: cx.event_meta(),
            order: order.id,
            payment,
        },
    );
    result.audit.site = Some(order.site.clone());
    result
}
