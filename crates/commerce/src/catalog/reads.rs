//! The reads of options and variants: `commerce_option_list`, `commerce_variant_list` and
//! `commerce_variant_get`.

use std::collections::BTreeMap;

use laravel::db::{self, col};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::id::LeafId;
use oxleaf::query::Page;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::VariantId;
use serde::{Deserialize, Serialize};

use super::sellable::Where;
use super::{LoadedOption, Variants, db_failed, find_variant, leaf_id, options_of};
use crate::markets::CommerceSettings;
use crate::models::{LeafState, Variant, VariantStatus};
use crate::ops::input::{Paging, WireTime, stored_version};

/// A variant as the reads and the variant actions return it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct VariantView {
    /// The record key.
    pub(crate) id: VariantId,
    pub(crate) leaf: LeafId,
    pub(crate) sku: String,
    pub(crate) status: VariantStatus,
    pub(crate) leaf_state: LeafState,
    /// The handle of the tax category whose rates apply to the variant.
    pub(crate) tax_category: String,
    pub(crate) stock: Option<i32>,
    /// Whether the variant is sellable where the read or action asked: on its `site`, or else in
    /// any market.
    pub(crate) sellable: bool,
    /// The value of each option: option handle to value handle.
    pub(crate) option_values: BTreeMap<String, String>,
    pub(crate) weight_g: Option<i32>,
    pub(crate) length_mm: Option<i32>,
    pub(crate) width_mm: Option<i32>,
    pub(crate) height_mm: Option<i32>,
    pub(crate) position: i32,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) updated_at: Timestamp,
}

/// The views of `variants`, in their order, with `sellable` at `place` under `settings`.
///
/// # Errors
///
/// `Internal` when the database fails or holds a row no view can show.
pub(crate) async fn views(
    variants: Vec<Variant>,
    settings: &CommerceSettings,
    place: Where<'_>,
) -> Result<Vec<VariantView>, Error> {
    let ids: Vec<Uuid> = variants.iter().map(|variant| variant.id).collect();
    let sellable = place.sellable_among(settings, Variants::Ids(&ids)).await?;
    views_with(variants, |id| sellable.contains(&id)).await
}

/// The views of `variants`, in their order, each with the `sellable` that `sellable` gives for its
/// id.
///
/// # Errors
///
/// `Internal` when the database fails or holds a row no view can show.
async fn views_with(
    variants: Vec<Variant>,
    sellable: impl Fn(Uuid) -> bool,
) -> Result<Vec<VariantView>, Error> {
    let ids: Vec<Uuid> = variants.iter().map(|variant| variant.id).collect();
    let mut values = option_values_of(&ids).await?;
    variants
        .into_iter()
        .map(|variant| {
            let option_values = values.remove(&variant.id).unwrap_or_default();
            let sellable = sellable(variant.id);
            view(variant, option_values, sellable)
        })
        .collect()
}

/// The value of each option of each of the variants `ids`, in one query: option handle to value
/// handle, by variant. A variant without option values is left out.
///
/// # Errors
///
/// `Internal` when the database fails.
pub(crate) async fn option_values_of(
    ids: &[Uuid],
) -> Result<BTreeMap<Uuid, BTreeMap<String, String>>, Error> {
    let rows: Vec<(Uuid, String, String)> = db::table("commerce_variant_option_values as vov")
        .use_write_connection()
        .join(
            "commerce_option_values as ov",
            col("ov.id").eq(col("vov.option_value_id")),
        )
        .join("commerce_options as o", col("o.id").eq(col("ov.option_id")))
        .select(["vov.variant_id", "o.handle", "ov.handle"])
        .filter(col("vov.variant_id").is_in(ids))
        .get()
        .await
        .map_err(db_failed)?;
    let mut values: BTreeMap<Uuid, BTreeMap<String, String>> = BTreeMap::new();
    for (variant, option, value) in rows {
        values.entry(variant).or_default().insert(option, value);
    }
    Ok(values)
}

/// The view of one variant, with `sellable` at `place` under `settings`.
pub(crate) async fn view_of(
    variant: Variant,
    settings: &CommerceSettings,
    place: Where<'_>,
) -> Result<VariantView, Error> {
    let mut views = views(vec![variant], settings, place).await?;
    views
        .pop()
        .ok_or_else(|| crate::ops::errors::internal("a variant has no view"))
}

fn view(
    variant: Variant,
    option_values: BTreeMap<String, String>,
    sellable: bool,
) -> Result<VariantView, Error> {
    Ok(VariantView {
        id: VariantId(variant.id),
        leaf: leaf_id(variant.leaf_id)?,
        sellable,
        sku: variant.sku,
        status: variant.status,
        leaf_state: variant.leaf_state,
        tax_category: variant.tax_category,
        stock: variant.stock,
        option_values,
        weight_g: variant.weight_g,
        length_mm: variant.length_mm,
        width_mm: variant.width_mm,
        height_mm: variant.height_mm,
        position: variant.position,
        version: stored_version(variant.version)?,
        created_at: variant.created_at,
        updated_at: variant.updated_at,
    })
}

/// An option with its values, as the option reads and writes return it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct OptionView {
    /// The record key.
    pub(crate) id: Uuid,
    pub(crate) leaf: LeafId,
    pub(crate) handle: String,
    pub(crate) label: String,
    pub(crate) position: i32,
    /// By position.
    pub(crate) values: Vec<OptionValueView>,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) updated_at: Timestamp,
}

/// One value of an option.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct OptionValueView {
    pub(crate) id: Uuid,
    pub(crate) handle: String,
    pub(crate) label: String,
    pub(crate) position: i32,
}

/// The view of a loaded option.
///
/// # Errors
///
/// `Internal` when the stored row holds no leaf or no version.
pub(crate) fn option_view(loaded: LoadedOption) -> Result<OptionView, Error> {
    let LoadedOption { option, values } = loaded;
    Ok(OptionView {
        id: option.id,
        leaf: leaf_id(option.leaf_id)?,
        handle: option.handle,
        label: option.label,
        position: option.position,
        values: values
            .into_iter()
            .map(|value| OptionValueView {
                id: value.id,
                handle: value.handle,
                label: value.label,
                position: value.position,
            })
            .collect(),
        version: stored_version(option.version)?,
        created_at: option.created_at,
        updated_at: option.updated_at,
    })
}

/// The input of `commerce_option_list`: the options of `leaf` with their values, by position.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OptionList {
    pub(crate) leaf: LeafId,
}

/// What `commerce_option_list` returns.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct OptionListView {
    pub(crate) items: Vec<OptionView>,
}

impl OptionList {
    /// The leaf's options; none for a leaf without options or one that does not exist.
    ///
    /// # Errors
    ///
    /// `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<OptionListView, Error> {
        let items = options_of(self.leaf.as_uuid())
            .await?
            .into_iter()
            .map(option_view)
            .collect::<Result<_, _>>()?;
        Ok(OptionListView { items })
    }
}

/// The order of `commerce_variant_list`: by position (the default), by SKU, or the most recently
/// changed first. SKU breaks every tie, so the order is the same on both databases.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
pub(crate) enum VariantSort {
    #[default]
    #[serde(rename = "position")]
    Position,
    #[serde(rename = "sku")]
    Sku,
    #[serde(rename = "-updated_at")]
    UpdatedAtDesc,
}

/// The input of `commerce_variant_list`: a page of variants, filtered by `leaf`, `status` and
/// `sellable` (on `site` when given, else in any market), and by `q`, a prefix of the SKU compared
/// case sensitively.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct VariantList {
    pub(crate) leaf: Option<LeafId>,
    pub(crate) status: Option<VariantStatus>,
    /// `true`: only variants that are sellable; `false`: only the others.
    pub(crate) sellable: Option<bool>,
    /// The handle of the site `sellable` is on; without it, `sellable` is in any market.
    pub(crate) site: Option<String>,
    /// The start of the SKU, case sensitive.
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) sort: VariantSort,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl VariantList {
    /// The page of matching variants, with `sellable` at `place` under `settings`; `place` is
    /// the input's `site`, checked by the caller, or any market.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a page or page size out of range; `Internal` when the database fails.
    pub(crate) async fn run(
        self,
        settings: &CommerceSettings,
        place: Where<'_>,
    ) -> Result<Page<VariantView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let matching = || self.matching(settings, place);
        let total = matching().count().await.map_err(db_failed)?;
        let ordered = match self.sort {
            VariantSort::Position => matching()
                .order_by(Variant::position.asc())
                .order_by(Variant::sku.asc()),
            VariantSort::Sku => matching().order_by(Variant::sku.asc()),
            VariantSort::UpdatedAtDesc => matching()
                .order_by(Variant::updated_at.desc())
                .order_by(Variant::sku.asc()),
        };
        let variants = ordered
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        // A filter on `sellable` already decided the value of each variant it returns; reading
        // it again could contradict the filter after a concurrent write.
        let items = match self.sellable {
            Some(sellable) => views_with(variants, |_| sellable).await?,
            None => views(variants, settings, place).await?,
        };
        Ok(paging.page(items, total))
    }

    /// The variants that match the filters.
    fn matching(&self, settings: &CommerceSettings, place: Where<'_>) -> db::Builder<Variant> {
        let mut query = Variant::query().use_write_connection();
        if let Some(leaf) = self.leaf {
            query = query.filter(Variant::leaf_id.eq(leaf.as_uuid()));
        }
        if let Some(status) = self.status {
            query = query.filter(Variant::status.eq(status));
        }
        if let Some(sellable) = self.sellable {
            let is_sellable = place.condition(settings);
            query = query.filter(if sellable { is_sellable } else { !is_sellable });
        }
        if let Some(prefix) = self.q.as_deref().filter(|prefix| !prefix.is_empty()) {
            // `substr` and `=` compare code points on both databases, where `like` ignores case
            // on Postgres (`ilike`) and `glob` on SQLite treats `*`, `?` and `[` as patterns.
            // Integers bind as `bigint`, and Postgres has no `substr(text, integer, bigint)`.
            let length = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
            query = query.filter(db::raw!(
                "substr(sku, 1, cast({length} as integer)) = {prefix}"
            ));
        }
        query
    }
}

/// The input of `commerce_variant_get`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct VariantGet {
    pub(crate) variant: VariantId,
    /// The handle of the site `sellable` is on; without it, `sellable` is in any market.
    pub(crate) site: Option<String>,
}

impl VariantGet {
    /// The variant with its option values and `version`, with `sellable` at `place` under
    /// `settings`; `place` is the input's `site`, checked by the caller, or any market.
    ///
    /// # Errors
    ///
    /// `NotFound` for a variant that does not exist; `Internal` when the database fails.
    pub(crate) async fn run(
        self,
        settings: &CommerceSettings,
        place: Where<'_>,
    ) -> Result<VariantView, Error> {
        view_of(find_variant(self.variant.0).await?, settings, place).await
    }
}
