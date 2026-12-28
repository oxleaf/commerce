//! Reserve one attempt under the order lock. Claim and record it in separate actions so the
//! provider only sees a committed request and a callback can arrive while creation is in flight.

use std::future::{Ready, ready};
use std::sync::Arc;
use std::time::Duration;

use laravel::db;
use laravel::str::Uuid;
use laravel::time::{Timestamp, ToSpan};
use oxleaf::Error;
use oxleaf::action::Outcome;
use serde::Deserialize;
use serde_json::json;

use super::gateways::unavailable;
use super::reads::{PaymentSummary, summary};
use super::{
    Amount, Payment, PaymentProvider, PaymentRequest, PaymentStatus, ProviderError, active,
    changed, dispatch, find, locked_order, locked_payment, matches_payment,
};
use crate::catalog::{db_failed, next_version};
use crate::markets::CommerceSettings;
use crate::models::{Order, OrderStatus, PaymentAttempt};
use crate::ops::{OpCx, errors};
use crate::prices::stored_currency;

const RETRY_DELAY: Duration = Duration::from_mins(1);
// Leave time for delivery before the provider's one-hour idempotency guarantee runs out.
const REPLAY_WINDOW: Duration = Duration::from_mins(59);

/// Start or resume payment of the frozen gross amount on the original order site.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct StartPayment {
    pub(crate) order: Uuid,
    pub(crate) gateway: Option<String>,
    /// Only the handler that verified the private receipt can request guest access.
    #[serde(skip)]
    pub(crate) guest: bool,
}

impl StartPayment {
    pub(crate) fn validate(&self, _: &OpCx<'_>) -> Ready<Result<(), Error>> {
        ready(if self.gateway.as_ref().is_some_and(String::is_empty) {
            Err(unavailable())
        } else {
            Ok(())
        })
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<PaymentSummary>, Error> {
        let order = locked_order(self.order).await?;
        if !payable(&order, cx.now) {
            return Err(not_payable());
        }
        if let Some(attempt) = active(order.id).await? {
            if attempt.confirmed_at.is_some() {
                return Err(not_payable());
            }
            if attempt.cancel_requested
                || self
                    .gateway
                    .as_ref()
                    .is_some_and(|handle| *handle != attempt.gateway)
            {
                return Err(errors::conflict(
                    "payment_in_progress",
                    json!({}),
                    "The current payment is still in progress.",
                ));
            }
            return Ok(Outcome::unchanged(summary(&attempt, &order).await?));
        }

        let reviewed = order.gateway.as_deref().ok_or_else(unavailable)?;
        let gateway = self.gateway.as_deref().unwrap_or(reviewed);
        if gateway != reviewed && !has_ended_attempt(order.id).await? {
            return Err(unavailable());
        }
        let provider = cx
            .settings
            .gateway(&order.site, gateway)
            .ok_or_else(unavailable)?;

        let site = crate::cart::reads::site(&order.site).await?;
        let attempt_number = next_attempt_number(order.id).await?;
        let id = laravel::str::uuid();
        let attempt = laravel::model::create!(PaymentAttempt {
            id: id,
            order_id: order.id,
            attempt_number: attempt_number,
            gateway: gateway,
            mode: provider.mode().key(),
            credential_id: provider.credential_id(),
            currency: &order.currency,
            amount: order.gross,
            status: "requested",
            return_url: site.url(cx.settings.payment_return_path(&order.site)),
            webhook_url: format!("{}/commerce/payments/{gateway}/webhook/{id}", site.origin()),
            settles_order: false,
            cancelable: false,
            cancel_requested: false,
            charged_back: 0,
            next_check_at: cx.now,
            version: 1,
            updated_by_kind: cx.updated_by_kind(),
            updated_by_id: cx.updated_by_id(),
            created_at: cx.now,
            updated_at: cx.now,
        })
        .await
        .map_err(db_failed)?;
        Ok(changed(
            cx,
            summary(&attempt, &order).await?,
            &order,
            id,
            json!({"status":"requested"}),
        ))
    }
}

// The caller holds the order lock that also serializes retries and cancellations.
async fn next_attempt_number(order: Uuid) -> Result<i64, Error> {
    db::table("commerce_payments")
        .use_write_connection()
        .filter(PaymentAttempt::order_id.eq(order))
        .max::<i64>(PaymentAttempt::attempt_number)
        .await
        .map_err(db_failed)?
        .unwrap_or(0)
        .checked_add(1)
        .ok_or_else(|| errors::internal("The payment attempt number cannot grow."))
}

pub(crate) fn payable(order: &Order, now: Timestamp) -> bool {
    order.status == OrderStatus::AwaitingPayment
        && order.gross > 0
        && !order.no_payment_required
        && order.payment_id.is_none()
        && now < order.expires_at
}

fn not_payable() -> Error {
    errors::conflict(
        "order_not_payable",
        json!({}),
        "This order cannot accept a payment.",
    )
}

pub(crate) async fn has_ended_attempt(order: Uuid) -> Result<bool, Error> {
    PaymentAttempt::query()
        .use_write_connection()
        .filter(
            PaymentAttempt::order_id.eq(order)
                & PaymentAttempt::status.is_in(["failed", "canceled", "expired"]),
        )
        .exists()
        .await
        .map_err(db_failed)
}

/// Process committed work from either the guest request or scheduled recovery.
pub(crate) async fn process(id: Uuid) -> Result<(), Error> {
    let Some(claimed) = claim(id).await? else {
        return Ok(());
    };
    let result = if oxleaf::clock::now() >= claimed.until
        || claimed.provider.credential_id() != claimed.credential_id
    {
        Err(ProviderError::Rejected)
    } else {
        laravel::task::timeout(10.seconds(), claimed.provider.create(&claimed.request))
            .await
            .unwrap_or(Err(ProviderError::Unavailable))
    };
    dispatch(RecordPaymentCreation {
        payment: id,
        version: claimed.version,
        result: Some(result),
        replay: claimed.replay,
    })
    .await
}

/// The credential itself stays inside the provider. Only its fingerprint is persisted.
pub(crate) struct Claimed {
    pub(crate) provider: Arc<dyn PaymentProvider>,
    pub(crate) request: PaymentRequest,
    credential_id: String,
    version: i64,
    until: Timestamp,
    replay: bool,
}

pub(crate) async fn claim(id: Uuid) -> Result<Option<Claimed>, Error> {
    if laravel::db::in_transaction().map_err(errors::internal)? {
        return Err(unavailable());
    }
    let attempt = find(id).await?;
    let now = oxleaf::clock::now();
    if !due(&attempt, now) {
        return Ok(None);
    }
    let order = crate::orders::find(attempt.order_id).await?;
    let settings = crate::reads::settings().await?;
    let provider = create_provider(&settings, &order, &attempt);
    let amount = Amount {
        minor: attempt.amount,
        currency: stored_currency(&attempt.currency)?,
    };
    let replay = attempt.submitted_at.is_some();
    let eligible = provider.is_some()
        && payable(&order, now)
        && (replay
            || settings
                .select_gateway(&order.site, amount, Some(&attempt.gateway))
                .await
                .is_ok());
    let version = dispatch(ClaimPayment {
        payment: id,
        version: attempt.version,
        eligible: Some(eligible),
    })
    .await?;
    let (Some(version), Some(provider)) = (version, provider) else {
        return Ok(None);
    };
    Ok(Some(Claimed {
        until: submit_until(&order, attempt.submitted_at.unwrap_or(now))?,
        provider,
        request: PaymentRequest {
            request_id: id,
            number: order.number,
            amount,
            return_url: attempt.return_url,
            webhook_url: attempt.webhook_url,
        },
        credential_id: attempt.credential_id,
        version,
        replay,
    }))
}

fn create_provider(
    settings: &CommerceSettings,
    order: &Order,
    attempt: &PaymentAttempt,
) -> Option<Arc<dyn PaymentProvider>> {
    settings
        .gateway(&order.site, &attempt.gateway)
        .filter(|provider| {
            provider.mode().key() == attempt.mode
                && provider.credential_id() == attempt.credential_id
        })
}

fn due(attempt: &PaymentAttempt, now: Timestamp) -> bool {
    matches!(
        attempt.status.as_str(),
        "requested" | "creating" | "uncertain"
    ) && attempt.provider_id.is_none()
        && attempt.confirmed_at.is_none()
        && !attempt.cancel_requested
        && attempt.next_check_at.is_some_and(|next| next <= now)
}

fn submit_until(order: &Order, first: Timestamp) -> Result<Timestamp, Error> {
    let limit = first.checked_add(REPLAY_WINDOW).map_err(errors::internal)?;
    Ok(order.expires_at.min(limit))
}

/// Recheck eligibility under lock after any gateway availability lookup.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ClaimPayment {
    payment: Uuid,
    version: i64,
    #[serde(skip)]
    eligible: Option<bool>,
}

impl ClaimPayment {
    pub(crate) fn validate(&self, _: &OpCx<'_>) -> Ready<Result<(), Error>> {
        ready(self.eligible.map(drop).ok_or_else(unavailable))
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<Option<i64>>, Error> {
        let (order, mut attempt) = locked_payment(self.payment).await?;
        if self.version != attempt.version || !due(&attempt, cx.now) {
            return Ok(Outcome::unchanged(None));
        }
        let first = attempt.submitted_at.unwrap_or(cx.now);
        let allowed = self.eligible.ok_or_else(unavailable)?
            && payable(&order, cx.now)
            && cx.now < submit_until(&order, first)?
            && create_provider(cx.settings, &order, &attempt).is_some()
            && active(order.id)
                .await?
                .is_some_and(|current| current.id == attempt.id);
        let (status, attention, submitted_at, next) = if allowed {
            let next = cx.now.checked_add(RETRY_DELAY).map_err(errors::internal)?;
            (
                "creating",
                attempt.attention.clone(),
                Some(first),
                Some(next),
            )
        } else if attempt.submitted_at.is_some() {
            // The order must stay locked until an authenticated callback proves the outcome.
            (
                "uncertain",
                Some("uncertain".to_owned()),
                attempt.submitted_at,
                None,
            )
        } else if cx.now >= order.expires_at {
            ("expired", None, None, None)
        } else {
            ("failed", None, None, None)
        };
        let version = next_version(attempt.version)?;
        attempt
            .update()
            .status(status)
            .attention(attention)
            .submitted_at(submitted_at)
            .next_check_at(next)
            .version(version)
            .updated_by_kind(cx.updated_by_kind())
            .updated_by_id(cx.updated_by_id())
            .updated_at(cx.now)
            .await
            .map_err(db_failed)?;
        crate::order_mail::delivery::attempt_ended(cx, &order, &attempt).await?;
        Ok(changed(
            cx,
            allowed.then_some(version),
            &order,
            attempt.id,
            json!({"status":status}),
        ))
    }
}

/// A webhook or a newer lease can win the race with a slow create response.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordPaymentCreation {
    payment: Uuid,
    version: i64,
    #[serde(skip)]
    result: Option<Result<Payment, ProviderError>>,
    #[serde(skip)]
    replay: bool,
}

impl RecordPaymentCreation {
    pub(crate) fn validate(&self, _: &OpCx<'_>) -> Ready<Result<(), Error>> {
        ready(self.result.as_ref().map(|_| ()).ok_or_else(unavailable))
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<()>, Error> {
        let (order, mut attempt) = locked_payment(self.payment).await?;
        if self.version != attempt.version || attempt.status != "creating" {
            return Ok(Outcome::unchanged(()));
        }
        let result = self.result.ok_or_else(unavailable)?.and_then(|payment| {
            if matches_payment(&attempt, &payment)
                && (payment.status != PaymentStatus::Open || payment.checkout_url.is_some())
            {
                Ok(payment)
            } else {
                Err(ProviderError::InvalidResponse)
            }
        });
        let version = next_version(attempt.version)?;
        let mut update = attempt
            .update()
            .version(version)
            .updated_by_kind(cx.updated_by_kind())
            .updated_by_id(cx.updated_by_id())
            .updated_at(cx.now);
        let (status, attention, next) = match result {
            Ok(payment) => {
                let checkout = if payment.status == PaymentStatus::Open {
                    payment
                        .checkout_url
                        .as_ref()
                        .map(laravel::crypt::encrypt)
                        .transpose()
                        .map_err(errors::internal)?
                } else {
                    None
                };
                update = update
                    .provider_id(payment.id)
                    .checkout_url(checkout)
                    .refundable(payment.refundable)
                    .cancelable(payment.status != PaymentStatus::Paid && payment.cancelable);
                if payment.status == PaymentStatus::Paid {
                    ("pending", Some("awaiting_webhook".to_owned()), None)
                } else {
                    (payment.status.key(), None, None)
                }
            }
            Err(ProviderError::Rejected) if !self.replay => ("failed", None, None),
            _ => {
                let next = cx.now.checked_add(RETRY_DELAY).map_err(errors::internal)?;
                ("uncertain", Some("uncertain".to_owned()), Some(next))
            }
        };
        update
            .status(status)
            .attention(attention)
            .next_check_at(next)
            .await
            .map_err(db_failed)?;
        crate::order_mail::delivery::attempt_ended(cx, &order, &attempt).await?;
        Ok(changed(
            cx,
            (),
            &order,
            attempt.id,
            json!({"status":status}),
        ))
    }
}
