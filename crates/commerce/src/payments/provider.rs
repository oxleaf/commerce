//! Hosted payment providers work with the order's frozen amount in whole minor units.

use laravel::str::Uuid;
use serde::{Deserialize, Serialize};

pub use oxleaf_money::Money as Amount;

/// A hosted checkout gateway configured by the site.
///
/// The provider talks to its own authenticated API outside the order transaction.
/// Keep credentials, raw responses and customer information out of all results.
#[async_trait::async_trait]
pub trait PaymentProvider: Send + Sync + 'static {
    /// The stable gateway handle stored on each attempt.
    fn name(&self) -> &'static str;

    /// The environment selected by the configured credential.
    fn mode(&self) -> Mode;

    /// A nonempty, stable, non-secret digest that changes when the credential rotates.
    fn credential_id(&self) -> String;

    /// Whether a hosted method is available for this exact charge.
    ///
    /// # Errors
    ///
    /// Return a [`ProviderError`] if availability cannot be established.
    async fn available(&self, amount: Amount) -> Result<bool, ProviderError>;

    /// Create a hosted payment with the supplied idempotency key and reference.
    /// For at least one hour, identical requests with the same credential and
    /// `request_id` must produce at most one payment, even on concurrent submission.
    ///
    /// # Errors
    ///
    /// Only [`ProviderError::Rejected`] establishes that no payment was created.
    async fn create(&self, request: &PaymentRequest) -> Result<Payment, ProviderError>;

    /// Look up the current payment and its refunds by provider id.
    ///
    /// # Errors
    ///
    /// Return a [`ProviderError`] when the payment cannot be authenticated or read.
    async fn get(&self, id: &str) -> Result<Payment, ProviderError>;

    /// Request cancellation of a cancelable payment and return its actual status.
    ///
    /// # Errors
    ///
    /// On any [`ProviderError`], the order must still await a definitive outcome.
    async fn cancel(&self, id: &str) -> Result<Payment, ProviderError>;

    /// Return a reserved amount against a specific payment.
    ///
    /// # Errors
    ///
    /// Only [`ProviderError::Rejected`] releases a reservation immediately.
    /// Reconcile other failures through [`Self::get`] before taking further action.
    async fn refund(&self, request: &RefundRequest) -> Result<Refund, ProviderError>;
}

/// Terms of one attempt, fixed before the provider call.
#[derive(Clone, Debug)]
pub struct PaymentRequest {
    /// Stable idempotency key and merchant reference.
    pub request_id: Uuid,
    /// Order number for the payment description.
    pub number: String,
    /// Original gross total including tax and delivery.
    pub amount: Amount,
    /// Public notification endpoint on the order's site.
    pub webhook_url: String,
    /// Public return page on that site.
    pub return_url: String,
}

/// Terms of one full or partial refund.
#[derive(Clone, Debug)]
pub struct RefundRequest {
    /// Stable idempotency key and merchant reference.
    pub request_id: Uuid,
    /// The original payment's provider id.
    pub payment_id: String,
    /// The exact amount reserved for this request.
    pub amount: Amount,
}

/// An authenticated snapshot of one attempt. Only a verified notification can settle it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payment {
    /// Provider payment id.
    pub id: String,
    /// Current status at the provider.
    pub status: PaymentStatus,
    /// Original charge in the order currency.
    pub amount: Amount,
    /// The attempt reference supplied on creation.
    pub reference: Uuid,
    /// Environment that processed the payment.
    pub mode: Mode,
    /// The hosted link for an open checkout.
    pub checkout_url: Option<String>,
    /// Whether the provider currently allows cancellation.
    pub cancelable: bool,
    /// Provider's remaining limit in minor units. Absent when refunds are unsupported.
    pub refundable: Option<i64>,
    /// Amount reversed by a bank in minor units.
    pub charged_back: i64,
    /// Refunds against this payment, including those initiated outside the shop.
    pub refunds: Vec<Refund>,
}

/// One provider refund, identified independently of the order's fulfillment state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refund {
    /// Provider refund id.
    pub id: String,
    /// Provider id of the payment being refunded.
    pub payment_id: String,
    /// Amount of this refund in the payment currency.
    pub amount: Amount,
    /// The request reference, absent for refunds initiated outside the shop.
    pub reference: Option<Uuid>,
    /// Current progress at the provider.
    pub status: RefundStatus,
}

/// A payment provider's environment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Simulated transactions.
    Test,
    /// Real transactions.
    Live,
}

impl Mode {
    /// The stored environment name.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Test => "test",
            Self::Live => "live",
        }
    }
}

/// The provider's state of one payment attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentStatus {
    /// Hosted checkout is open.
    Open,
    /// The payment is in progress.
    Pending,
    /// Funds have been authorized but have not been captured.
    Authorized,
    /// Funds have been received.
    Paid,
    /// The attempt ended unsuccessfully.
    Failed,
    /// The provider confirmed cancellation.
    Canceled,
    /// The provider closed the unpaid attempt.
    Expired,
}

impl PaymentStatus {
    /// The stored payment status.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Pending => "pending",
            Self::Authorized => "authorized",
            Self::Paid => "paid",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Expired => "expired",
        }
    }
}

/// The provider's state of one refund.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefundStatus {
    /// Awaiting submission at the provider.
    Queued,
    /// Accepted and awaiting processing.
    Pending,
    /// The provider is returning the funds.
    Processing,
    /// The provider has returned the funds.
    Refunded,
    /// The provider confirmed failure.
    Failed,
    /// The provider confirmed cancellation.
    Canceled,
}

impl RefundStatus {
    /// The stored refund status.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Pending => "pending",
            Self::Processing => "processing",
            Self::Refunded => "refunded",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }
}

/// Sanitized outcomes of a failed provider call.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum ProviderError {
    /// The provider definitively declined to execute this request.
    #[error("the payment provider rejected the request")]
    Rejected,
    /// No definitive outcome was received.
    #[error("the payment provider is unavailable")]
    Unavailable,
    /// The provider's reply could not be verified. The operation may have succeeded.
    #[error("the payment provider returned an invalid response")]
    InvalidResponse,
}

impl ProviderError {
    /// The error code, safe to report without any request or response data.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Rejected => "rejected",
            Self::Unavailable => "unavailable",
            Self::InvalidResponse => "invalid_response",
        }
    }
}
