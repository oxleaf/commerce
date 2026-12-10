//! Price lists, their markets and currencies, and their prices (spec catalog.md 7.1).

use laravel::db;
use laravel::model::model;
use laravel::prelude::Enum;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf_money::RoundingRule;
use serde::{Deserialize, Serialize};

/// A row of `commerce_price_lists`. `customer_group_id` is set exactly for a `group` list and
/// `company_id` exactly for a `company` list.
#[model(table = "commerce_price_lists")]
pub(crate) struct PriceList {
    pub(crate) id: Uuid,
    pub(crate) handle: String,
    pub(crate) name: String,
    pub(crate) kind: PriceListKind,
    pub(crate) customer_group_id: Option<Uuid>,
    pub(crate) company_id: Option<Uuid>,
    pub(crate) base_currency: String,
    pub(crate) prices_include_tax: bool,
    #[default]
    pub(crate) priority: i32,
    pub(crate) status: PriceListStatus,
    pub(crate) starts_at: Option<Timestamp>,
    pub(crate) ends_at: Option<Timestamp>,
    pub(crate) version: i64,
    /// The kind of actor that last changed the row: `user`, `token`, `system` or `extension`.
    pub(crate) updated_by_kind: String,
    /// The user or token that last changed the row; `None` for the system and an extension.
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

/// Whom a price list is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PriceListKind {
    Default,
    Group,
    Company,
}

/// Whether a price list can be in effect (spec 7.2, rule 6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PriceListStatus {
    Active,
    Inactive,
}

/// A row of `commerce_price_list_markets`: a market a list prices for.
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct PriceListMarket {
    pub(crate) price_list_id: Uuid,
    pub(crate) market: String,
}

/// A row of `commerce_price_list_currencies`: a currency a list offers beside its base currency,
/// and how its prices come about (spec 7.2, rule 2).
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct PriceListCurrency {
    pub(crate) price_list_id: Uuid,
    pub(crate) currency: String,
    pub(crate) mode: CurrencyMode,
    /// A canonical decimal string, set only for `derived_margin`.
    pub(crate) margin: Option<String>,
    #[db(json)]
    pub(crate) rounding: RoundingRule,
}

/// How the prices of an offered currency come about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CurrencyMode {
    Fixed,
    Derived,
    DerivedMargin,
}

/// A row of `commerce_prices`: a variant's amount in minor units from a quantity on.
#[expect(
    clippy::struct_field_names,
    reason = "the fields are the table's columns"
)]
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct Price {
    pub(crate) price_list_id: Uuid,
    pub(crate) variant_id: Uuid,
    pub(crate) currency: String,
    pub(crate) min_quantity: i64,
    pub(crate) amount: i64,
}
