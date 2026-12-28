//! The frozen order and its independent payment, fulfillment and VAT assessment state.

use laravel::model::model;
use laravel::prelude::Enum;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

#[model(table = "commerce_orders")]
pub(crate) struct Order {
    pub(crate) id: Uuid,
    pub(crate) cart_id: Uuid,
    pub(crate) confirmation_digest: String,
    pub(crate) number: String,
    pub(crate) market: String,
    pub(crate) site: String,
    pub(crate) locale: String,
    pub(crate) status: OrderStatus,
    pub(crate) currency: String,
    pub(crate) net: i64,
    pub(crate) tax: i64,
    pub(crate) gross: i64,
    pub(crate) shipping: i64,
    pub(crate) oversold: bool,
    pub(crate) gateway: Option<String>,
    pub(crate) payment_id: Option<Uuid>,
    pub(crate) no_payment_required: bool,
    /// Contact and addresses encrypted with the application's key.
    pub(crate) customer: String,
    /// Lookup of the checkout email under the application key.
    #[serde(skip)]
    pub(crate) email_index: Option<String>,
    /// The immutable price, tax, shipping and line details at placement.
    pub(crate) snapshot: String,
    pub(crate) vat_status: String,
    pub(crate) vat_checked_at: Option<Timestamp>,
    pub(crate) vat_review: Option<String>,
    pub(crate) vat_reviewed_at: Option<Timestamp>,
    pub(crate) vat_reviewed_by_kind: Option<String>,
    pub(crate) vat_reviewed_by_id: Option<Uuid>,
    pub(crate) expires_at: Timestamp,
    pub(crate) paid_at: Option<Timestamp>,
    pub(crate) fulfilled_at: Option<Timestamp>,
    pub(crate) cancelled_at: Option<Timestamp>,
    pub(crate) expired_at: Option<Timestamp>,
    pub(crate) version: i64,
    pub(crate) updated_by_kind: String,
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum OrderStatus {
    AwaitingPayment,
    Paid,
    Fulfilled,
    Cancelled,
    Expired,
}

/// One automatic or manually requested email, without its recipient or rendered content.
#[model(table = "commerce_order_mails")]
pub(crate) struct OrderMail {
    pub(crate) id: Uuid,
    pub(crate) order_id: Uuid,
    pub(crate) kind: String,
    pub(crate) automatic_key: Option<String>,
    pub(crate) request_id: Option<Uuid>,
    pub(crate) status: String,
    pub(crate) reason: Option<String>,
    pub(crate) attempts: i64,
    pub(crate) next_attempt_at: Option<Timestamp>,
    pub(crate) completed_at: Option<Timestamp>,
    pub(crate) created_by_kind: String,
    pub(crate) created_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}
