//! Options and variants.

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
    /// The handle of the tax category whose rates apply; the database starts every variant in
    /// `standard`.
    #[default]
    pub(crate) tax_category: String,
    /// Available units, or `None` when stock is not tracked.
    pub(crate) stock: Option<i64>,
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

/// Whether a variant is for sale. A variant is never deleted: it is archived.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Enum, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum VariantStatus {
    Active,
    Inactive,
    Archived,
}

/// Whether a variant's leaf is in the trash, which commerce follows from core's events.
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

/// A row of `commerce_leaf_sites`: whether a leaf with variants is live on one site of its group,
/// keyed by (`leaf_id`, `site`). Commerce keeps it in step with core's leaf events, so a read can
/// tell where a variant is sellable without asking core per row.
#[derive(Clone, Debug, PartialEq, Eq, db::FromRow)]
pub(crate) struct LeafSite {
    pub(crate) leaf_id: Uuid,
    /// The site's handle.
    pub(crate) site: String,
    /// Whether the leaf's localization on the site is enabled and has a live version.
    pub(crate) live: bool,
    pub(crate) updated_at: Timestamp,
}
