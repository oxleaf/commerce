//! Options and variants (spec catalog.md 5.1).

use laravel::db;
use laravel::model::model;
use laravel::prelude::Enum;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

/// A row of `commerce_options`: a choice a purchasable leaf offers, such as `size`.
#[model(table = "commerce_options")]
pub(crate) struct ProductOption {
    pub(crate) id: Uuid,
    pub(crate) leaf_id: Uuid,
    pub(crate) handle: String,
    pub(crate) label: String,
    pub(crate) position: i32,
    pub(crate) version: i64,
    /// The kind of actor that last changed the row: `user`, `token`, `system` or `extension`.
    pub(crate) updated_by_kind: String,
    /// The user or token that last changed the row; `None` for the system and an extension.
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

/// A row of `commerce_option_values`: one value of an option, such as `m`.
#[model(table = "commerce_option_values")]
pub(crate) struct OptionValue {
    pub(crate) id: Uuid,
    pub(crate) option_id: Uuid,
    pub(crate) handle: String,
    pub(crate) label: String,
    pub(crate) position: i32,
}

/// A row of `commerce_variants`: what is sold, with its SKU and measures.
#[model(table = "commerce_variants")]
pub(crate) struct Variant {
    pub(crate) id: Uuid,
    pub(crate) leaf_id: Uuid,
    pub(crate) sku: String,
    pub(crate) status: VariantStatus,
    pub(crate) leaf_state: LeafState,
    pub(crate) weight_g: Option<i32>,
    pub(crate) length_mm: Option<i32>,
    pub(crate) width_mm: Option<i32>,
    pub(crate) height_mm: Option<i32>,
    pub(crate) position: i32,
    pub(crate) version: i64,
    /// The kind of actor that last changed the row: `user`, `token`, `system` or `extension`.
    pub(crate) updated_by_kind: String,
    /// The user or token that last changed the row; `None` for the system and an extension.
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

/// Whether a variant is for sale. A variant is never deleted: it is archived (spec 5.2, rule 5).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VariantStatus {
    Active,
    Inactive,
    Archived,
}

/// Whether a variant's leaf is in the trash, which commerce follows from core's events (spec 13).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LeafState {
    Present,
    Trashed,
}

/// A row of `commerce_variant_option_values`: the value a variant has of one option.
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct VariantOptionValue {
    pub(crate) variant_id: Uuid,
    pub(crate) option_value_id: Uuid,
}
