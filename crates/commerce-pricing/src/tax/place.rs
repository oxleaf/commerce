//! Where tax is due: countries, regions, a destination and the buyer.

use std::borrow::Cow;

use super::countries;

/// An assigned ISO 3166-1 alpha-2 country code in upper case, such as `NL`.
///
/// Its wire form is the code. Parsing checks the code against the assigned codes, so a
/// `Country` is always one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Country(pub(super) &'static str);

impl Country {
    /// The code, such as `NL`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.0
    }

    /// Whether the country is one of the 27 member states of the EU.
    #[must_use]
    pub fn is_eu_member(self) -> bool {
        countries::EU_MEMBER_STATES.contains(&self)
    }
}

impl std::str::FromStr for Country {
    type Err = PlaceError;

    /// # Errors
    ///
    /// [`PlaceError::UnknownCountry`] when `code` is not an assigned code in upper case.
    fn from_str(code: &str) -> Result<Country, PlaceError> {
        countries::assigned(code)
            .map(Country)
            .ok_or_else(|| PlaceError::UnknownCountry(code.to_owned()))
    }
}

/// An ISO 3166-2 subdivision code, such as `ES-CN` (the Canary Islands): an assigned
/// country code, a hyphen, and one to three upper-case letters or digits.
///
/// Its wire form is the code. Parsing checks the shape and the country, not whether the
/// subdivision itself exists.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Region {
    country: Country,
    code: String,
}

impl Region {
    /// The code, such as `ES-CN`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.code
    }

    /// The country the region belongs to, its code's prefix.
    #[must_use]
    pub fn country(&self) -> Country {
        self.country
    }
}

impl std::str::FromStr for Region {
    type Err = PlaceError;

    /// # Errors
    ///
    /// [`PlaceError::InvalidRegion`] when `code` does not have the shape of a subdivision
    /// code, and [`PlaceError::UnknownCountry`] when its prefix is not an assigned country.
    fn from_str(code: &str) -> Result<Region, PlaceError> {
        let invalid = || PlaceError::InvalidRegion(code.to_owned());
        let (country, subdivision) = code.split_once('-').ok_or_else(invalid)?;
        let country_shape =
            country.len() == 2 && country.bytes().all(|byte| byte.is_ascii_uppercase());
        let subdivision_shape = (1..=3).contains(&subdivision.len())
            && subdivision
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
        if !country_shape || !subdivision_shape {
            return Err(invalid());
        }
        Ok(Region {
            country: country.parse()?,
            code: code.to_owned(),
        })
    }
}

/// Where goods are delivered: a country and, optionally, a region of that country.
///
/// Its wire form is `{"country": "ES", "region": "ES-CN"}`, with `region` `null` (or left
/// out when read) for none. A region always belongs to the destination's country.
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(try_from = "RawDestination")]
pub struct Destination {
    country: Country,
    region: Option<Region>,
}

impl Destination {
    /// A destination in `country`, in `region` when one is given.
    ///
    /// # Errors
    ///
    /// [`PlaceError::RegionOutsideCountry`] when `region` belongs to another country.
    pub fn new(country: Country, region: Option<Region>) -> Result<Destination, PlaceError> {
        match region {
            Some(region) if region.country() != country => Err(PlaceError::RegionOutsideCountry {
                country: country.as_str().to_owned(),
                region: region.code,
            }),
            region => Ok(Destination { country, region }),
        }
    }

    /// A destination in `country`, without a region.
    #[must_use]
    pub fn in_country(country: Country) -> Destination {
        Destination {
            country,
            region: None,
        }
    }

    /// The country.
    #[must_use]
    pub fn country(&self) -> Country {
        self.country
    }

    /// The region, if any.
    #[must_use]
    pub fn region(&self) -> Option<&Region> {
        self.region.as_ref()
    }
}

/// A destination as read, before its region is checked against its country.
#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(rename = "Destination")]
struct RawDestination {
    /// The country.
    country: Country,
    /// A region of the country, or `null` for none.
    #[serde(default)]
    region: Option<Region>,
}

impl TryFrom<RawDestination> for Destination {
    type Error = PlaceError;

    fn try_from(raw: RawDestination) -> Result<Destination, PlaceError> {
        Destination::new(raw.country, raw.region)
    }
}

/// Who buys, which decides whether reverse charge applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Buyer {
    /// A private person.
    Consumer,
    /// A business. Only a verified VAT number counts; an unverified one counts as none.
    Business {
        /// Whether the business's VAT number has been verified.
        vat_number_verified: bool,
    },
}

/// A country, region or destination that is not valid.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PlaceError {
    /// Not an assigned ISO 3166-1 alpha-2 code in upper case.
    #[error("unknown country code: {0}")]
    UnknownCountry(String),
    /// Not the shape of an ISO 3166-2 subdivision code (`ES-CN`).
    #[error("invalid region code: {0}")]
    InvalidRegion(String),
    /// A region whose prefix is not the country it is given with.
    #[error("the region {region} is not in the country {country}")]
    RegionOutsideCountry {
        /// The country given.
        country: String,
        /// The region given.
        region: String,
    },
}

impl serde::Serialize for Country {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.0)
    }
}

impl<'de> serde::Deserialize<'de> for Country {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Country, D::Error> {
        let code = Cow::<str>::deserialize(deserializer)?;
        code.parse().map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for Country {
    fn schema_name() -> Cow<'static, str> {
        "Country".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^[A-Z]{2}$",
            "description": "An assigned ISO 3166-1 alpha-2 country code, such as \"NL\"."
        })
    }
}

impl serde::Serialize for Region {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.code)
    }
}

impl<'de> serde::Deserialize<'de> for Region {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Region, D::Error> {
        let code = Cow::<str>::deserialize(deserializer)?;
        code.parse().map_err(serde::de::Error::custom)
    }
}

impl schemars::JsonSchema for Region {
    fn schema_name() -> Cow<'static, str> {
        "Region".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^[A-Z]{2}-[A-Z0-9]{1,3}$",
            "description": "An ISO 3166-2 subdivision code, such as \"ES-CN\"."
        })
    }
}

impl std::fmt::Display for Country {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::fmt::Display for Region {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.code)
    }
}
