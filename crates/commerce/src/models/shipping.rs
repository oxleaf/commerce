//! Shipping methods, their countries, rates and free-from amounts.

use std::fmt;

use laravel::db;
use laravel::model::model;
use laravel::prelude::Enum;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::de::{self, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A row of `commerce_shipping_methods`: a way to ship to the countries of one market, priced per
/// currency by weight. Its countries, rates and free-from amounts are rows of their own.
#[model(table = "commerce_shipping_methods")]
pub(crate) struct ShippingMethod {
    pub(crate) id: Uuid,
    pub(crate) handle: String,
    /// The handle of the configured market the method belongs to.
    pub(crate) market: String,
    pub(crate) names: ShippingNames,
    /// The carrier's name, shown with the method; nothing more than a name.
    pub(crate) carrier: Option<String>,
    pub(crate) status: ShippingMethodStatus,
    /// Methods are listed by `position`, then `handle`.
    pub(crate) position: i32,
    /// Whether the method's amounts include tax.
    pub(crate) prices_include_tax: bool,
    /// The heaviest shipment in grams the method takes; `None` for no maximum.
    pub(crate) max_weight_g: Option<i64>,
    pub(crate) version: i64,
    /// The kind of actor that last changed the row: `user`, `token`, `system` or `extension`.
    pub(crate) updated_by_kind: String,
    /// The user or token that last changed the row; `None` for the system and an extension.
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

/// Whether a shipping method can be offered.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ShippingMethodStatus {
    Active,
    Inactive,
}

/// The texts of a shipping method's name by locale, in the order they were stored. Its JSON form
/// is an object of locale to text, read and written in that order, so the first locale stored
/// stays the first one; a locale named twice is refused.
#[derive(Clone, Debug, Default, PartialEq, Eq, db::Json)]
pub(crate) struct ShippingNames(Vec<(String, String)>);

impl ShippingNames {
    /// The names of `entries`, a locale and its text each, in their order. The caller keeps the
    /// locales distinct.
    pub(crate) fn new(entries: Vec<(String, String)>) -> Self {
        Self(entries)
    }

    /// Each locale with its text, in the stored order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .map(|(locale, text)| (locale.as_str(), text.as_str()))
    }

    /// The text for `locale`, else the first one stored; `None` when there are no names.
    pub(crate) fn text_for(&self, locale: &str) -> Option<&str> {
        self.iter()
            .find(|(stored, _)| *stored == locale)
            .or_else(|| self.iter().next())
            .map(|(_, text)| text)
    }
}

impl schemars::JsonSchema for ShippingNames {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ShippingNames".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "object",
            "additionalProperties": { "type": "string" },
        })
    }
}

impl Serialize for ShippingNames {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (locale, text) in &self.0 {
            map.serialize_entry(locale, text)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for ShippingNames {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct NamesVisitor;

        impl<'de> Visitor<'de> for NamesVisitor {
            type Value = ShippingNames;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object of locale to text")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut entries: Vec<(String, String)> =
                    Vec::with_capacity(map.size_hint().unwrap_or(0));
                while let Some((locale, text)) = map.next_entry::<String, String>()? {
                    if entries.iter().any(|(stored, _)| *stored == locale) {
                        return Err(de::Error::custom(format_args!(
                            "names give the locale {locale} twice"
                        )));
                    }
                    entries.push((locale, text));
                }
                Ok(ShippingNames(entries))
            }
        }

        deserializer.deserialize_map(NamesVisitor)
    }
}

/// A row of `commerce_shipping_method_countries`: a country a method serves. A method without
/// rows serves every country of its market.
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct ShippingMethodCountry {
    pub(crate) method_id: Uuid,
    /// An ISO 3166-1 alpha-2 code in upper case.
    pub(crate) country: String,
}

/// A row of `commerce_shipping_rates`: a weight tier, the amount in minor units of `currency` for
/// a shipment from `min_weight_g` on. A currency's first tier is at 0 g.
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct ShippingRate {
    pub(crate) method_id: Uuid,
    pub(crate) currency: String,
    pub(crate) min_weight_g: i64,
    pub(crate) amount: i64,
}

/// A row of `commerce_shipping_free_from`: the goods total in minor units of `currency` from which
/// a shipment with the method costs nothing.
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct ShippingFreeFrom {
    pub(crate) method_id: Uuid,
    pub(crate) currency: String,
    pub(crate) amount: i64,
}
