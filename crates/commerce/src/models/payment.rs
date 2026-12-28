//! Payment and refund records retain the original amounts even when the catalogue changes.

use laravel::model::model;
use laravel::str::Uuid;
use laravel::time::Timestamp;

#[model(table = "commerce_payments")]
pub(crate) struct PaymentAttempt {
    pub(crate) id: Uuid,
    pub(crate) order_id: Uuid,
    pub(crate) attempt_number: i64,
    pub(crate) gateway: String,
    pub(crate) mode: String,
    pub(crate) credential_id: String,
    pub(crate) currency: String,
    pub(crate) amount: i64,
    pub(crate) status: String,
    pub(crate) provider_id: Option<String>,
    /// An encrypted checkout address is only useful while this attempt is open.
    pub(crate) checkout_url: Option<String>,
    pub(crate) return_url: String,
    pub(crate) webhook_url: String,
    pub(crate) cancelable: bool,
    pub(crate) refundable: Option<i64>,
    pub(crate) charged_back: i64,
    /// Bank reversals can coexist with an unrelated settlement problem on this payment.
    pub(crate) chargeback_opened_at: Option<Timestamp>,
    pub(crate) attention: Option<String>,
    pub(crate) reviewed_reason: Option<String>,
    pub(crate) reviewed_at: Option<Timestamp>,
    pub(crate) reviewed_by_kind: Option<String>,
    pub(crate) reviewed_by_id: Option<Uuid>,
    /// Only an authenticated payment lookup triggered by a webhook can set this.
    pub(crate) confirmed_at: Option<Timestamp>,
    /// Select the receipt once, even when its stock deduction needs recovery.
    pub(crate) settles_order: bool,
    pub(crate) cancel_requested: bool,
    pub(crate) submitted_at: Option<Timestamp>,
    pub(crate) next_check_at: Option<Timestamp>,
    pub(crate) version: i64,
    pub(crate) updated_by_kind: String,
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

#[model(table = "commerce_refunds")]
pub(crate) struct PaymentRefund {
    pub(crate) id: Uuid,
    pub(crate) payment_id: Uuid,
    pub(crate) provider_id: Option<String>,
    pub(crate) currency: String,
    pub(crate) amount: i64,
    pub(crate) full: bool,
    pub(crate) status: String,
    pub(crate) submitted_at: Option<Timestamp>,
    pub(crate) next_check_at: Option<Timestamp>,
    pub(crate) created_by_kind: String,
    pub(crate) created_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}
