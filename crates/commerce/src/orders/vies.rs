//! VIES checks registration. Ordinary VAT stays charged while a potential intra-Community
//! supply or a failed verification waits for manual assessment.

use laravel::http::client;
use laravel::time::{Timestamp, ToSpan};
use oxleaf::Error;
use oxleaf_commerce_pricing::Country;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::input::{CheckoutInput, Object};
use super::messages::VAT_INVALID;
use crate::markets::ConfiguredMarket;
use crate::ops::errors::{problem, validation_failed};
use crate::ops::input::WireTime;

const VIES: &str = "https://ec.europa.eu/taxation_customs/vies/rest-api/check-vat-number";

/// A negative registration result blocks checkout and never becomes the status of an order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VatStatus {
    NotProvided,
    Valid,
    Unverified,
}

/// The review result that follows the order. The provider's name and address never enter it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct VatCheck {
    pub(crate) status: VatStatus,
    #[serde(
        serialize_with = "crate::ops::time::serialize_option",
        deserialize_with = "crate::ops::time::deserialize_option"
    )]
    #[schemars(with = "Option<WireTime>")]
    pub(crate) checked_at: Option<Timestamp>,
    pub(crate) pending: bool,
}

impl VatCheck {
    pub(crate) fn is_unverified(&self) -> bool {
        self.status == VatStatus::Unverified
    }
}

impl CheckoutInput {
    /// Check the validated, authorized checkout before opening the placement transaction.
    pub(crate) async fn verify(&self, market: &ConfiguredMarket) -> Result<VatCheck, Error> {
        let Some(number) = &self.vat_number else {
            return Ok(VatCheck {
                status: VatStatus::NotProvided,
                checked_at: None,
                pending: false,
            });
        };
        let (prefix, national) = parts(number).ok_or_else(invalid_number)?;
        let status = match registration(prefix, national).await {
            Some(false) => return Err(invalid_number()),
            Some(true) => VatStatus::Valid,
            None => VatStatus::Unverified,
        };
        Ok(VatCheck {
            status,
            checked_at: Some(oxleaf::clock::now()),
            pending: self.needs_review(market, status),
        })
    }

    /// The VIES result belongs to the submitted number, while the review decision also
    /// depends on the dispatch country at placement. Recheck it without contacting VIES.
    pub(crate) fn needs_review(&self, market: &ConfiguredMarket, status: VatStatus) -> bool {
        match status {
            VatStatus::NotProvided => return false,
            VatStatus::Unverified => return true,
            VatStatus::Valid => {}
        }
        let Some(origin) = market.tax_origin else {
            return false;
        };
        let prefix = self
            .vat_number
            .as_deref()
            .and_then(|number| number.get(..2));
        let issuer = match prefix {
            Some("EL") => "GR",
            Some("XI") => "GB",
            Some(code) => code,
            None => return false,
        };
        let destination = self.delivery();
        // GB alone does not distinguish Northern Ireland. Leave an ambiguous shipment
        // for a reviewer. No registration or territory here changes the amount payable.
        let delivery_in_scope = match destination.region.as_deref() {
            // Overseas departments may be supplied by code or by their French department number.
            Some(
                "ES-CN" | "ES-GC" | "ES-TF" | "ES-CE" | "ES-ML" | "FI-01" | "GR-69" | "FR-971"
                | "FR-972" | "FR-973" | "FR-974" | "FR-976" | "FR-977" | "FR-978" | "FR-GP"
                | "FR-MQ" | "FR-GF" | "FR-RE" | "FR-YT" | "FR-MF" | "FR-BL" | "FR-NC" | "FR-PF"
                | "FR-PM" | "FR-TF" | "FR-WF",
            ) => false,
            // Northern Ireland, including its eleven districts, participates for goods.
            Some(
                "GB-NIR" | "GB-ANN" | "GB-AND" | "GB-ABC" | "GB-BFS" | "GB-CCG" | "GB-DRS"
                | "GB-FMO" | "GB-LBC" | "GB-MEA" | "GB-MUL" | "GB-NMD",
            ) => true,
            None if destination.country == "GB" => true,
            _ => destination
                .country
                .parse::<Country>()
                .is_ok_and(Country::is_eu_member),
        };
        delivery_in_scope
            && (origin.is_eu_member() || origin.as_str() == "GB")
            && origin.as_str() != destination.country
            && origin.as_str() != issuer
    }
}

/// Read exactly the fields that distinguish an answer for this registration from a service
/// failure. A non-success envelope can arrive with HTTP 200.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reply {
    country_code: String,
    vat_number: String,
    valid: bool,
    action_succeed: Option<bool>,
    #[serde(default)]
    error_wrappers: Vec<serde::de::IgnoredAny>,
}

/// Only a successful answer for the submitted number has a positive or negative verdict.
async fn registration(prefix: &str, national: &str) -> Option<bool> {
    let Object(reply): Object<Reply> = client::post(VIES)
        .json(json!({"countryCode":prefix, "vatNumber":national}))
        .timeout(5.seconds())
        .ensure_successful()
        .await
        .ok()?
        .json()
        .ok()?;
    (reply.action_succeed != Some(false)
        && reply.error_wrappers.is_empty()
        && reply.country_code == prefix
        && reply.vat_number == national)
        .then_some(reply.valid)
}

fn invalid_number() -> Error {
    validation_failed(vec![problem("vat_number", VAT_INVALID)])
}

/// Check the shape locally, leaving the check digits and registration status to VIES.
fn parts(number: &str) -> Option<(&str, &str)> {
    let (prefix, national) = number.split_at_checked(2)?;
    let bytes = national.as_bytes();
    if !(2..=12).contains(&bytes.len()) || !bytes.iter().any(u8::is_ascii_digit) {
        return None;
    }
    let digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    let valid = match prefix {
        "AT" => bytes.len() == 9 && bytes[0] == b'U' && digits(&bytes[1..]),
        "BG" => matches!(bytes.len(), 9 | 10) && digits(bytes),
        "CY" => bytes.len() == 9 && digits(&bytes[..8]) && bytes[8].is_ascii_uppercase(),
        "CZ" => matches!(bytes.len(), 8..=10) && digits(bytes),
        "DK" | "FI" | "HU" | "LU" | "MT" | "SI" => bytes.len() == 8 && digits(bytes),
        "DE" | "EE" | "EL" | "PT" => bytes.len() == 9 && digits(bytes),
        "BE" | "PL" | "SK" => bytes.len() == 10 && digits(bytes),
        "HR" | "IT" | "LV" => bytes.len() == 11 && digits(bytes),
        "LT" => matches!(bytes.len(), 9 | 12) && digits(bytes),
        "SE" => bytes.len() == 12 && digits(bytes),
        "NL" => {
            bytes.len() == 12 && digits(&bytes[..9]) && bytes[9] == b'B' && digits(&bytes[10..])
        }
        "FR" => {
            bytes.len() == 11
                && bytes[..2]
                    .iter()
                    .all(|c| c.is_ascii_alphanumeric() && !matches!(c, b'I' | b'O'))
                && digits(&bytes[2..])
        }
        "ES" => {
            bytes.len() == 9
                && digits(&bytes[1..8])
                && bytes[0].is_ascii_alphanumeric()
                && bytes[8].is_ascii_alphanumeric()
                && (bytes[0].is_ascii_uppercase() || bytes[8].is_ascii_uppercase())
        }
        "IE" => {
            (matches!(bytes.len(), 8 | 9)
                && digits(&bytes[..7])
                && bytes[7..].iter().all(u8::is_ascii_uppercase))
                || (bytes.len() == 8
                    && bytes[0].is_ascii_digit()
                    && (bytes[1].is_ascii_uppercase() || matches!(bytes[1], b'*' | b'+'))
                    && digits(&bytes[2..7])
                    && bytes[7].is_ascii_uppercase())
        }
        "RO" => bytes.len() <= 10 && digits(bytes),
        "XI" => {
            (matches!(bytes.len(), 9 | 12) && digits(bytes))
                || (bytes.len() == 5 && matches!(&bytes[..2], b"GD" | b"HA") && digits(&bytes[2..]))
        }
        _ => false,
    };
    valid.then_some((prefix, national))
}

#[cfg(test)]
mod tests {
    use super::parts;

    #[test]
    fn vies_gets_the_issuing_prefix_and_the_national_part_without_losing_zeroes() {
        for registration in [
            "ATU12345678",
            "BE0123456789",
            "BG123456789",
            "BG1234567890",
            "HR12345678901",
            "CY12345678A",
            "CZ12345678",
            "CZ123456789",
            "CZ1234567890",
            "DE123456789",
            "DK12345678",
            "EE123456789",
            "EL123456789",
            "ESX1234567Y",
            "ESX12345678",
            "ES12345678A",
            "FI12345678",
            "FR3A123456789",
            "HU12345678",
            "IE1234567A",
            "IE1234567AB",
            "IE1A23456B",
            "IE1+23456B",
            "IT12345678901",
            "LT123456789",
            "LT123456789012",
            "LU12345678",
            "LV12345678901",
            "MT12345678",
            "NL012345678B01",
            "PL1234567890",
            "PT123456789",
            "RO12",
            "RO1234567890",
            "SE123456789012",
            "SI12345678",
            "SK1234567890",
            "XI123456789",
            "XI123456789123",
            "XIGD123",
            "XIHA456",
        ] {
            assert_eq!(parts(registration), Some(registration.split_at(2)));
        }
        for malformed in [
            "",
            "A",
            "A😀",
            "😀",
            "XX123456789",
            "EU123456789",
            "GR123456789",
            "AT123456789",
            "NL012345678X01",
            "BE123456789",
            "CY123456789",
            "DE123",
            "DK1234567A",
            "FRIO123456789",
            "IE123456789",
            "ES123456789",
            "PL1234",
            "SE123456789A12",
        ] {
            assert_eq!(parts(malformed), None, "{malformed}");
        }
    }
}
