//! Contact and address input shared by the shop and authenticated checkout operations.

use std::fmt;
use std::marker::PhantomData;

use oxleaf::Error;
use oxleaf::schema::Email;
use oxleaf_commerce_pricing::{Country, Destination, Region};
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};

use super::messages::{COUNTRY, REGION, SHIPPING_CONFLICT};
use crate::markets::ConfiguredMarket;
use crate::messages::TAX_NO_ORIGIN;
use crate::ops::errors::{self, Problems};

/// The only information a buyer supplies at checkout. Prices and the tax treatment are
/// always determined by commerce.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckoutInput {
    #[serde(default, deserialize_with = "text")]
    #[schemars(required)]
    pub(crate) email: String,
    #[serde(default, deserialize_with = "optional_text")]
    pub(crate) phone: Option<String>,
    #[serde(default, deserialize_with = "object")]
    #[schemars(required)]
    pub(crate) billing: Address,
    pub(crate) same_as_billing: bool,
    #[serde(default, deserialize_with = "optional_address")]
    pub(crate) shipping: Option<Address>,
    #[serde(default, deserialize_with = "text")]
    #[schemars(required)]
    pub(crate) shipping_method: String,
    pub(crate) gateway: Option<String>,
    #[serde(default, deserialize_with = "vat_number")]
    pub(crate) vat_number: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Address {
    #[serde(default, deserialize_with = "text")]
    #[schemars(required)]
    pub(crate) name: String,
    #[serde(default, deserialize_with = "optional_text")]
    pub(crate) company: Option<String>,
    #[serde(default, deserialize_with = "text")]
    #[schemars(required)]
    pub(crate) line1: String,
    #[serde(default, deserialize_with = "optional_text")]
    pub(crate) line2: Option<String>,
    #[serde(default, deserialize_with = "text")]
    #[schemars(required)]
    pub(crate) postal_code: String,
    #[serde(default, deserialize_with = "text")]
    #[schemars(required)]
    pub(crate) city: String,
    #[serde(default, deserialize_with = "optional_text")]
    pub(crate) region: Option<String>,
    #[serde(default, deserialize_with = "text")]
    #[schemars(required)]
    pub(crate) country: String,
}

impl CheckoutInput {
    /// The delivery address of a validated checkout.
    pub(crate) fn delivery(&self) -> &Address {
        self.shipping.as_ref().unwrap_or(&self.billing)
    }

    /// Check both addresses before pricing the order or sending any VAT number to VIES.
    pub(crate) fn validate(&self, market: &ConfiguredMarket) -> Result<Destination, Error> {
        let mut problems = Problems::default();
        if self.email.is_empty() {
            problems.add("email", "validation.required");
        } else if Email::try_from(self.email.as_str()).is_err() {
            problems.add("email", "validation.email");
        }
        if self.shipping_method.is_empty() {
            problems.add("shipping_method", "validation.required");
        }
        if market.tax_origin.is_none() {
            problems.add("market", TAX_NO_ORIGIN);
        }
        let billing = self.billing.check(market, "billing", &mut problems);
        let destination = match (self.same_as_billing, &self.shipping) {
            (true, None) => billing,
            (false, Some(address)) => address.check(market, "shipping", &mut problems),
            (true, Some(_)) => {
                problems.add("shipping", SHIPPING_CONFLICT);
                None
            }
            (false, None) => {
                problems.add("shipping", "validation.required");
                None
            }
        };
        problems.finish()?;
        destination.ok_or_else(|| errors::internal("Validated checkout has no delivery country."))
    }
}

impl Address {
    fn check(
        &self,
        market: &ConfiguredMarket,
        address: &str,
        problems: &mut Problems,
    ) -> Option<Destination> {
        for (field, value) in [
            ("name", &self.name),
            ("line1", &self.line1),
            ("postal_code", &self.postal_code),
            ("city", &self.city),
        ] {
            if value.is_empty() {
                problems.add(format!("{address}.{field}"), "validation.required");
            }
        }
        let country = self
            .country
            .parse::<Country>()
            .ok()
            .filter(|country| market.countries.contains(country));
        let Some(country) = country else {
            let key = if self.country.is_empty() {
                "validation.required"
            } else {
                COUNTRY
            };
            problems.add(format!("{address}.country"), key);
            return None;
        };
        let destination = self
            .region
            .as_deref()
            .map(str::parse::<Region>)
            .transpose()
            .and_then(|region| Destination::new(country, region));
        if let Ok(place) = destination {
            Some(place)
        } else {
            problems.add(format!("{address}.region"), REGION);
            None
        }
    }
}

/// A normal struct decoder also admits positional arrays. Require named fields, keeping
/// duplicate keys visible to the struct's own decoder.
pub(crate) fn object<'de, D, T>(input: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Named<T>(PhantomData<T>);

    impl<'de, T: Deserialize<'de>> Visitor<'de> for Named<T> {
        type Value = T;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object")
        }

        fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
            T::deserialize(MapAccessDeserializer::new(map))
        }
    }

    input.deserialize_map(Named(PhantomData))
}

/// Require an object even when the value is optional or decoded by the HTTP client.
#[derive(Deserialize)]
#[serde(transparent, bound(deserialize = "T: Deserialize<'de>"))]
pub(super) struct Object<T>(#[serde(deserialize_with = "object")] pub(super) T);

fn optional_address<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Address>, D::Error> {
    Ok(Option::<Object<Address>>::deserialize(input)?.map(|value| value.0))
}

fn text<'de, D: Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    Ok(optional_text(input)?.unwrap_or_default())
}

fn optional_text<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(Option::<String>::deserialize(input)?
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty()))
}

fn vat_number<'de, D: Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    Ok(optional_text(input)?.map(|number| number.replace(' ', "").to_ascii_uppercase()))
}
