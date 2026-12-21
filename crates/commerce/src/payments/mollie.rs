//! The Mollie Payments API. Only the authenticated API can supply a payment or refund.

use super::provider::{
    Amount, Mode, Payment, PaymentProvider, PaymentRequest, PaymentStatus, ProviderError, Refund,
    RefundRequest, RefundStatus,
};
use crate::ops::digest;
use laravel::http::client::{Client, PendingRequest, reqwest};
use laravel::str::Uuid;
use laravel::time::ToSpan;
use oxleaf_money::Currency;
use rust_decimal::Decimal;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(test)]
mod tests;

/// One profile, shared by every site that offers Mollie.
pub(crate) struct Mollie {
    api: PendingRequest,
    mode: Mode,
    credential_id: String,
}

impl Mollie {
    pub(crate) fn new(key: &str) -> Option<Self> {
        let (prefix, token) = key.split_once('_')?;
        let mode = match prefix {
            "test" => Mode::Test,
            "live" => Mode::Live,
            _ => return None,
        };
        if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return None;
        }
        let api = Client::new()
            .configure_transport(|transport| {
                transport
                    .redirect(reqwest::redirect::Policy::none())
                    .retry(reqwest::retry::never())
            })
            .timeout(10.seconds())
            .base_url("https://api.mollie.com/v2")
            .redact_url()
            .accept_json()
            .token(key);
        Some(Self {
            api,
            mode,
            credential_id: digest(key),
        })
    }

    async fn payment(&self, request: PendingRequest, id: &str) -> Result<Payment, ProviderError> {
        let wire: WirePayment = send(request).await?;
        if wire.id != id {
            return Err(ProviderError::InvalidResponse);
        }
        wire.payment(self.mode)
    }
}

#[async_trait::async_trait]
impl PaymentProvider for Mollie {
    fn name(&self) -> &'static str {
        "mollie"
    }

    fn mode(&self) -> Mode {
        self.mode
    }

    fn credential_id(&self) -> String {
        self.credential_id.clone()
    }

    async fn available(&self, amount: Amount) -> Result<bool, ProviderError> {
        if amount.minor <= 0 {
            return Ok(false);
        }
        let amount = WireAmount::from(amount);
        let methods: Methods = send(self.api.get("/methods").query([
            ("amount[currency]", amount.currency.code()),
            ("amount[value]", &amount.value),
        ]))
        .await?;
        if methods
            .embedded
            .methods
            .iter()
            .any(|method| method.id.trim().is_empty())
        {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(!methods.embedded.methods.is_empty())
    }

    async fn create(&self, request: &PaymentRequest) -> Result<Payment, ProviderError> {
        if request.amount.minor <= 0 {
            return Err(ProviderError::Rejected);
        }
        let wire: WirePayment = send(
            self.api
                .post("/payments")
                .header("Idempotency-Key", request.request_id.to_string())
                .json(json!({
                    "amount": WireAmount::from(request.amount),
                    "description": request.number,
                    "redirectUrl": request.return_url,
                    "webhookUrl": request.webhook_url,
                    "metadata": {"attempt": request.request_id},
                })),
        )
        .await?;
        let payment = wire.payment(self.mode)?;
        if payment.reference != request.request_id || payment.amount != request.amount {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(payment)
    }

    async fn get(&self, id: &str) -> Result<Payment, ProviderError> {
        let request = self
            .api
            .get(payment_path(id)?)
            .query([("embed", "refunds")]);
        self.payment(request, id).await
    }

    async fn cancel(&self, id: &str) -> Result<Payment, ProviderError> {
        self.payment(self.api.delete(payment_path(id)?), id).await
    }

    async fn refund(&self, request: &RefundRequest) -> Result<Refund, ProviderError> {
        if request.amount.minor <= 0 {
            return Err(ProviderError::Rejected);
        }
        let path = payment_path(&request.payment_id)?;
        let wire: WireRefund = send(
            self.api
                .post(format!("{path}/refunds"))
                .header("Idempotency-Key", request.request_id.to_string())
                .json(json!({
                    "amount": WireAmount::from(request.amount),
                    "metadata": {"refund": request.request_id},
                })),
        )
        .await?;
        let refund = wire.refund(&request.payment_id, request.amount.currency, self.mode)?;
        if refund.amount != request.amount || refund.reference != Some(request.request_id) {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(refund)
    }
}

fn payment_path(id: &str) -> Result<String, ProviderError> {
    if !valid_id(id, "tr_") {
        return Err(ProviderError::InvalidResponse);
    }
    Ok(format!("/payments/{id}"))
}

fn valid_id(id: &str, prefix: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    })
}

/// A timeout, conflicting idempotency key or bad reply can follow an accepted operation.
async fn send<T: DeserializeOwned>(request: PendingRequest) -> Result<T, ProviderError> {
    let response = request.await.map_err(|_| ProviderError::Unavailable)?;
    match response.status().as_u16() {
        200..=299 => response.json().map_err(|_| ProviderError::InvalidResponse),
        422 => Err(ProviderError::Rejected),
        _ => Err(ProviderError::Unavailable),
    }
}

#[derive(Deserialize)]
struct Methods {
    #[serde(rename = "_embedded")]
    embedded: MethodList,
}

#[derive(Deserialize)]
struct MethodList {
    methods: Vec<Method>,
}

#[derive(Deserialize)]
struct Method {
    id: String,
}

#[derive(Deserialize, Serialize)]
struct WireAmount {
    currency: Currency,
    value: String,
}

impl From<Amount> for WireAmount {
    fn from(amount: Amount) -> Self {
        Self {
            currency: amount.currency,
            value: Decimal::new(amount.minor, u32::from(amount.currency.exponent())).to_string(),
        }
    }
}

impl WireAmount {
    /// Require exactly the currency's scale and reject signs, separators and exponent notation.
    fn amount(&self) -> Result<Amount, ProviderError> {
        let (whole, fraction) = match self.value.split_once('.') {
            None => (self.value.as_str(), ""),
            Some((_, "")) => return Err(ProviderError::InvalidResponse),
            Some(parts) => parts,
        };
        if whole.is_empty() || fraction.len() != usize::from(self.currency.exponent()) {
            return Err(ProviderError::InvalidResponse);
        }
        let mut minor = 0_i64;
        for byte in whole.bytes().chain(fraction.bytes()) {
            if !byte.is_ascii_digit() {
                return Err(ProviderError::InvalidResponse);
            }
            minor = minor
                .checked_mul(10)
                .and_then(|value| value.checked_add(i64::from(byte - b'0')))
                .ok_or(ProviderError::InvalidResponse)?;
        }
        Ok(Amount::new(minor, self.currency))
    }

    fn minor(&self, currency: Currency) -> Result<i64, ProviderError> {
        if self.currency != currency {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(self.amount()?.minor)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WirePayment {
    id: String,
    mode: Mode,
    amount: WireAmount,
    status: PaymentStatus,
    metadata: PaymentMetadata,
    #[serde(default)]
    is_cancelable: bool,
    amount_remaining: Option<WireAmount>,
    amount_charged_back: Option<WireAmount>,
    #[serde(default, rename = "_links")]
    links: Links,
    #[serde(default, rename = "_embedded")]
    embedded: Embedded,
}

#[derive(Deserialize)]
struct PaymentMetadata {
    attempt: Uuid,
}

#[derive(Default, Deserialize)]
struct Links {
    checkout: Option<Link>,
}

#[derive(Deserialize)]
struct Link {
    href: String,
}

impl Link {
    fn checkout_url(self) -> Result<String, ProviderError> {
        let url = reqwest::Url::parse(&self.href).map_err(|_| ProviderError::InvalidResponse)?;
        if !self.href.starts_with("https://")
            || self.href.contains(['\\', '\r', '\n', '\t'])
            || !url.username().is_empty()
            || url.password().is_some()
            || url.port().is_some()
            || !url
                .domain()
                .is_some_and(|host| host == "mollie.com" || host.ends_with(".mollie.com"))
        {
            return Err(ProviderError::InvalidResponse);
        }
        Ok(self.href)
    }
}

#[derive(Default, Deserialize)]
struct Embedded {
    #[serde(default)]
    refunds: Vec<WireRefund>,
}

impl WirePayment {
    fn payment(self, mode: Mode) -> Result<Payment, ProviderError> {
        let amount = self.amount.amount()?;
        if self.mode != mode || !valid_id(&self.id, "tr_") || amount.minor <= 0 {
            return Err(ProviderError::InvalidResponse);
        }
        let checkout_url = if self.status == PaymentStatus::Open {
            let link = self.links.checkout.ok_or(ProviderError::InvalidResponse)?;
            Some(link.checkout_url()?)
        } else {
            None
        };
        let refunds = self
            .embedded
            .refunds
            .into_iter()
            .map(|wire| wire.refund(&self.id, amount.currency, mode))
            .collect::<Result<_, _>>()?;
        Ok(Payment {
            id: self.id,
            mode,
            amount,
            reference: self.metadata.attempt,
            status: self.status,
            checkout_url,
            cancelable: self.is_cancelable,
            refundable: self
                .amount_remaining
                .map(|value| value.minor(amount.currency))
                .transpose()?,
            charged_back: self
                .amount_charged_back
                .map_or(Ok(0), |value| value.minor(amount.currency))?,
            refunds,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireRefund {
    id: String,
    payment_id: String,
    mode: Option<Mode>,
    amount: WireAmount,
    status: RefundStatus,
    #[serde(default)]
    metadata: Value,
}

impl WireRefund {
    fn refund(
        self,
        payment_id: &str,
        currency: Currency,
        mode: Mode,
    ) -> Result<Refund, ProviderError> {
        let amount = self.amount.amount()?;
        if self.payment_id != payment_id
            || self.mode.is_some_and(|reported| reported != mode)
            || !valid_id(&self.id, "re_")
            || amount.currency != currency
            || amount.minor <= 0
        {
            return Err(ProviderError::InvalidResponse);
        }
        let reference = self
            .metadata
            .get("refund")
            .and_then(Value::as_str)
            .and_then(|value| Uuid::parse_str(value).ok());
        Ok(Refund {
            id: self.id,
            payment_id: self.payment_id,
            amount,
            reference,
            status: self.status,
        })
    }
}
