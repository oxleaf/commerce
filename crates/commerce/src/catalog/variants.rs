//! The variant writes: `CreateVariant`, `UpdateVariant`, `ReorderVariants`, `ArchiveVariant` and
//! `UnarchiveVariant`.

use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::{ContentEvent, EventMeta, Outcome};
use oxleaf::id::LeafId;
use oxleaf::storage::{LeafSummary, Version};
use oxleaf_commerce_pricing::{STANDARD_CATEGORY, VariantId};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::reads::{VariantView, view_of, views};
use super::sellable::{Where, has_sites, write_sites};
use super::{
    LoadedOption, SKU_INDEX, checked_variant, combination_taken, combinations_of, db_failed,
    find_variant, next_version, options_of, sku_taken, taken_or_failed, variants_of,
};
use crate::markets::CommerceSettings;
use crate::messages;
use crate::models::{LeafState, Variant, VariantStatus};
use crate::ops::errors::{Problems, problem, validation_failed};
use crate::ops::input::{Change, Sku, lost_race, stored_version};

/// The table of variants.
const VARIANTS: &str = "commerce_variants";
use crate::events::{
    VariantArchived, VariantCreated, VariantUnarchived, VariantUpdated, VariantsReordered,
};
use crate::ops::leaves::{LeafCheck, purchasable_leaf};
use crate::ops::{OpCx, Target, changed};

/// The input of `commerce_variant_create`: a variant of the purchasable `leaf` with one value of
/// each of the leaf's options. It starts `active`, unless `status` says `inactive`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateVariant {
    pub(crate) leaf: LeafId,
    pub(crate) sku: Sku,
    /// The value of each option of the leaf: option handle to value handle.
    #[serde(default)]
    pub(crate) option_values: BTreeMap<String, String>,
    pub(crate) status: Option<SettableStatus>,
    /// The handle of a configured tax category; `standard` when left out.
    pub(crate) tax_category: Option<String>,
    /// Available units, untracked when omitted or null.
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) stock: Option<i64>,
    /// In grams, from 0.
    pub(crate) weight_g: Option<i32>,
    /// In millimetres, from 0.
    pub(crate) length_mm: Option<i32>,
    /// In millimetres, from 0.
    pub(crate) width_mm: Option<i32>,
    /// In millimetres, from 0.
    pub(crate) height_mm: Option<i32>,
}

/// The statuses an input may set; `archived` is set only by `ArchiveVariant`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SettableStatus {
    Active,
    Inactive,
}

impl From<SettableStatus> for VariantStatus {
    fn from(status: SettableStatus) -> VariantStatus {
        match status {
            SettableStatus::Active => VariantStatus::Active,
            SettableStatus::Inactive => VariantStatus::Inactive,
        }
    }
}

impl CreateVariant {
    /// Checks the leaf, the SKU and the option values against the stored state. Writes nothing.
    ///
    /// # Errors
    ///
    /// `NotFound` for a leaf no site has; `ValidationFailed` with the problems of the input
    /// (`tax_category` / `commerce.variant.taxCategory.unknown` for a category the configuration
    /// does not have), and then with `option_values` / `commerce.variant.duplicate_combination`.
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        self.check(cx).await.map(drop)
    }

    /// Stores the variant last among the leaf's variants, at version 1, with its option values.
    /// For a leaf that has no rows in `commerce_leaf_sites` yet, it writes them from core's
    /// localizations first, so a leaf that was live before its first variant sells it at once.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again in the same transaction; `Internal` when
    /// the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<VariantView>, Error> {
        let (values, localizations) = self.check(cx).await?;
        if !has_sites(self.leaf).await? {
            write_sites(cx, self.leaf, &localizations, None).await?;
        }
        let leaf = self.leaf.as_uuid();
        let position = variants_of(leaf)
            .await?
            .iter()
            .map(|variant| variant.position)
            .max()
            .map_or(0, |last| last + 1);
        let status: VariantStatus = self.status.unwrap_or(SettableStatus::Active).into();
        let variant = laravel::model::create!(Variant {
            leaf_id: leaf,
            sku: self.sku.to_string(),
            status,
            leaf_state: LeafState::Present,
            tax_category: self
                .tax_category
                .clone()
                .unwrap_or_else(|| STANDARD_CATEGORY.to_owned()),
            stock: self.stock,
            weight_g: self.weight_g,
            length_mm: self.length_mm,
            width_mm: self.width_mm,
            height_mm: self.height_mm,
            position,
            version: 1,
            created_at: cx.now,
            updated_at: cx.now,
            updated_by_kind: cx.updated_by_kind().to_owned(),
            updated_by_id: cx.updated_by_id(),
        })
        .await
        .map_err(taken_or_failed(SKU_INDEX, "sku", messages::SKU_TAKEN))?;
        link_values(variant.id, &values).await?;

        let id = variant.id;
        let view = view_of(variant, cx.settings, Where::AnyMarket).await?;
        let label = view.sku.clone();
        let event = VariantCreated {
            meta: cx.event_meta(),
            variant: view.id,
            leaf: view.leaf,
        };
        Ok(changed(
            view,
            Target::Variant,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }

    /// The option values of the new variant and core's localizations of its leaf, when the input
    /// is valid.
    async fn check(&self, cx: &OpCx<'_>) -> Result<(BTreeSet<Uuid>, Vec<LeafSummary>), Error> {
        let mut problems = Problems::default();
        let LeafCheck {
            problem: leaf_problem,
            localizations,
        } = purchasable_leaf(cx, self.leaf).await?;
        let purchasable = leaf_problem.is_none();
        if let Some(leaf_problem) = leaf_problem {
            problems.push(leaf_problem);
        }
        if sku_taken(&self.sku, None).await? {
            problems.add("sku", messages::SKU_TAKEN);
        }
        check_tax_category(
            &mut problems,
            cx.settings,
            self.tax_category.as_deref(),
            None,
        );
        let values = if purchasable {
            let options = options_of(self.leaf.as_uuid()).await?;
            resolve_values(&options, &self.option_values, &mut problems)
        } else {
            None
        };
        check_stock(&mut problems, self.stock);
        check_measures(
            &mut problems,
            [
                ("weight_g", self.weight_g),
                ("length_mm", self.length_mm),
                ("width_mm", self.width_mm),
                ("height_mm", self.height_mm),
            ],
        );
        problems.finish()?;

        let values = values.unwrap_or_default();
        if combination_taken(self.leaf.as_uuid(), &values, None).await? {
            return Err(duplicate_combination("option_values"));
        }
        Ok((values, localizations))
    }
}

/// The ids of the values `input` names, one of every option of `options`, or `None` after adding a
/// problem at `option_values.<option>` for each option without a value, each value the option does
/// not have, and each handle that is no option of the leaf.
pub(crate) fn resolve_values(
    options: &[LoadedOption],
    input: &BTreeMap<String, String>,
    problems: &mut Problems,
) -> Option<BTreeSet<Uuid>> {
    let mut values = BTreeSet::new();
    let mut complete = true;
    for option in options {
        let path = format!("option_values.{}", option.option.handle);
        let value = input
            .get(&option.option.handle)
            .map(|handle| option.values.iter().find(|value| &value.handle == handle));
        match value {
            None => {
                problems.add(path, "validation.required");
                complete = false;
            }
            Some(None) => {
                problems.add(path, messages::OPTION_VALUE_UNKNOWN);
                complete = false;
            }
            Some(Some(value)) => {
                values.insert(value.id);
            }
        }
    }
    for handle in input.keys() {
        if !options.iter().any(|option| &option.option.handle == handle) {
            problems.add(format!("option_values.{handle}"), messages::OPTION_UNKNOWN);
            complete = false;
        }
    }
    complete.then_some(values)
}

/// `commerce.variant.taxCategory.unknown` at `tax_category` when `category` is no category of the
/// configuration. The category a variant has (`stored`) passes, so a category removed from the
/// configuration stays on the variants that have it until they are moved.
fn check_tax_category(
    problems: &mut Problems,
    settings: &CommerceSettings,
    category: Option<&str>,
    stored: Option<&str>,
) {
    let Some(category) = category else {
        return;
    };
    let configured = settings
        .tax_categories()
        .iter()
        .any(|configured| configured.handle == category);
    if !configured && stored != Some(category) {
        problems.add("tax_category", messages::VARIANT_TAX_CATEGORY_UNKNOWN);
    }
}

/// Only a confirmed payment can take the stock below zero.
fn check_stock(problems: &mut Problems, stock: Option<i64>) {
    if stock.is_some_and(|units| units < 0) {
        problems.push(problem("stock", "validation.intMin").with("min", 0_i64));
    }
}

/// `validation.intMin` with `min: 0` at each measure below 0.
fn check_measures<const N: usize>(problems: &mut Problems, measures: [(&str, Option<i32>); N]) {
    for (path, measure) in measures {
        if measure.is_some_and(|measure| measure < 0) {
            problems.push(problem(path, "validation.intMin").with("min", 0_i64));
        }
    }
}

/// `ValidationFailed` with `commerce.variant.duplicate_combination` at `path`.
pub(crate) fn duplicate_combination(path: &str) -> Error {
    validation_failed(vec![problem(path, messages::VARIANT_DUPLICATE_COMBINATION)])
}

/// Stores that the variant `variant` has the option values `values`.
async fn link_values(variant: Uuid, values: &BTreeSet<Uuid>) -> Result<(), Error> {
    if values.is_empty() {
        return Ok(());
    }
    let rows: Vec<_> = values
        .iter()
        .map(|value| laravel::db::values! { variant_id: variant, option_value_id: *value })
        .collect();
    laravel::db::table("commerce_variant_option_values")
        .insert(rows)
        .await
        .map_err(db_failed)?;
    Ok(())
}

/// The input of `commerce_variant_update`: the fields to change. A field left out keeps its
/// value; a measure set to `null` is cleared. An archived variant keeps its status until
/// `UnarchiveVariant`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateVariant {
    pub(crate) variant: VariantId,
    pub(crate) base_version: Version,
    pub(crate) sku: Option<Sku>,
    pub(crate) status: Option<SettableStatus>,
    /// The handle of a configured tax category.
    pub(crate) tax_category: Option<String>,
    /// The value of each option of the leaf, all of them: option handle to value handle.
    pub(crate) option_values: Option<BTreeMap<String, String>>,
    /// Leave out to keep the current number, set to null to stop tracking it.
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) stock: Change<i64>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) weight_g: Change<i32>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) length_mm: Change<i32>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) width_mm: Change<i32>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) height_mm: Change<i32>,
}

/// What an [`UpdateVariant`] found valid: the stored variant and the option values it gets.
struct VariantPlan {
    stored: Variant,
    values: Option<BTreeSet<Uuid>>,
}

impl UpdateVariant {
    /// Checks the variant, its version and the fields: the SKU, the tax category and the option
    /// values.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, `ValidationFailed` with the problems (`tax_category` /
    /// `commerce.variant.taxCategory.unknown` for a category the configuration does not have),
    /// then `option_values` / `commerce.variant.duplicate_combination`.
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        self.check(cx.settings).await.map(drop)
    }

    /// Writes the fields that differ from the stored ones and moves the variant to its next
    /// version. Nothing changes when every field is as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `StaleVersion` when another write changed
    /// the variant meanwhile; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<VariantView>, Error> {
        let VariantPlan { stored, values } = self.check(cx.settings).await?;
        let id = stored.id;
        let mut changes: Vec<&str> = Vec::new();
        let sku = self.sku.as_ref().filter(|sku| ***sku != stored.sku);
        if sku.is_some() {
            changes.push("sku");
        }
        let status = differs(
            self.status.map(VariantStatus::from),
            &stored.status,
            "status",
            &mut changes,
        );
        let tax_category = differs(
            self.tax_category.clone(),
            &stored.tax_category,
            "tax_category",
            &mut changes,
        );
        let stock = match self.stock {
            Change::Keep => None,
            Change::Set(value) => differs(Some(value), &stored.stock, "stock", &mut changes),
        };
        let measures = self.changed_measures(&stored);
        changes.extend(measures.iter().map(|(name, _)| *name));
        let values = match values {
            Some(values) if values != *combinations_of(&[id]).await?.entry(id).or_default() => {
                changes.push("option_values");
                Some(values)
            }
            _ => None,
        };
        if changes.is_empty() {
            return Ok(Outcome::unchanged(
                view_of(stored, cx.settings, Where::AnyMarket).await?,
            ));
        }

        next_version_of(cx, &stored, self.base_version).await?;
        let row = || db::table(VARIANTS).filter(col("id").eq(id));
        if let Some(sku) = sku {
            row()
                .update(values! { sku: sku.to_string() })
                .await
                .map_err(taken_or_failed(SKU_INDEX, "sku", messages::SKU_TAKEN))?;
        }
        if let Some(status) = status {
            row()
                .update(values! { status: status })
                .await
                .map_err(db_failed)?;
        }
        if let Some(tax_category) = tax_category {
            row()
                .update(values! { tax_category: tax_category })
                .await
                .map_err(db_failed)?;
        }
        if let Some(value) = stock {
            row()
                .update(values! { stock: value })
                .await
                .map_err(db_failed)?;
        }
        for (name, value) in measures {
            let measure = match name {
                "weight_g" => values! { weight_g: value },
                "length_mm" => values! { length_mm: value },
                "width_mm" => values! { width_mm: value },
                _ => values! { height_mm: value },
            };
            row().update(measure).await.map_err(db_failed)?;
        }
        if let Some(values) = values {
            db::table("commerce_variant_option_values")
                .filter(col("variant_id").eq(id))
                .delete()
                .await
                .map_err(db_failed)?;
            link_values(id, &values).await?;
        }

        let view = view_of(find_variant(id).await?, cx.settings, Where::AnyMarket).await?;
        let label = view.sku.clone();
        let event = VariantUpdated {
            meta: cx.event_meta(),
            variant: view.id,
            leaf: view.leaf,
        };
        Ok(changed(
            view,
            Target::Variant,
            Some(id),
            label,
            json!({ "changed": changes }),
            event,
        ))
    }

    /// Nullable measures that this edit actually changes.
    fn changed_measures(&self, stored: &Variant) -> Vec<(&'static str, Option<i32>)> {
        let measures = [
            ("weight_g", self.weight_g, stored.weight_g),
            ("length_mm", self.length_mm, stored.length_mm),
            ("width_mm", self.width_mm, stored.width_mm),
            ("height_mm", self.height_mm, stored.height_mm),
        ];
        measures
            .into_iter()
            .filter_map(|(name, input, now)| match input {
                Change::Set(value) if value != now => Some((name, value)),
                _ => None,
            })
            .collect()
    }

    async fn check(&self, settings: &CommerceSettings) -> Result<VariantPlan, Error> {
        let stored = find_variant(self.variant.0).await?;
        checked_variant(&stored, self.base_version)?;
        let mut problems = Problems::default();
        if let Some(sku) = &self.sku
            && sku_taken(sku, Some(stored.id)).await?
        {
            problems.add("sku", messages::SKU_TAKEN);
        }
        if self.status.is_some() && stored.status == VariantStatus::Archived {
            problems.add("status", messages::VARIANT_ARCHIVED);
        }
        check_tax_category(
            &mut problems,
            settings,
            self.tax_category.as_deref(),
            Some(&stored.tax_category),
        );
        let values = match &self.option_values {
            Some(input) => {
                let options = options_of(stored.leaf_id).await?;
                resolve_values(&options, input, &mut problems)
            }
            None => None,
        };
        check_stock(&mut problems, self.stock.value());
        check_measures(
            &mut problems,
            [
                ("weight_g", self.weight_g.value()),
                ("length_mm", self.length_mm.value()),
                ("width_mm", self.width_mm.value()),
                ("height_mm", self.height_mm.value()),
            ],
        );
        problems.finish()?;

        if let Some(values) = &values
            && stored.status != VariantStatus::Archived
            && combination_taken(stored.leaf_id, values, Some(stored.id)).await?
        {
            return Err(duplicate_combination("option_values"));
        }
        Ok(VariantPlan { stored, values })
    }
}

/// `input` when it differs from `stored`, after adding `name` to `changes`; `None` otherwise.
fn differs<T: PartialEq>(
    input: Option<T>,
    stored: &T,
    name: &'static str,
    changes: &mut Vec<&str>,
) -> Option<T> {
    let input = input.filter(|input| input != stored);
    if input.is_some() {
        changes.push(name);
    }
    input
}

/// The input of `commerce_variants_reorder`: every variant of `leaf`, archived ones included, in
/// their new order.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReorderVariants {
    pub(crate) leaf: LeafId,
    pub(crate) variants: Vec<VariantId>,
}

/// What `commerce_variants_reorder` returns: the leaf's variants in their new order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct ReorderedVariants {
    pub(crate) items: Vec<VariantView>,
}

impl ReorderVariants {
    /// Checks that `variants` names every variant of the leaf exactly once.
    ///
    /// # Errors
    ///
    /// `ValidationFailed` with `variants` / `commerce.variant.order_incomplete`.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Gives each variant its place in `variants` as its position; each variant that moves goes
    /// to its next version. Nothing changes when the order is as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `NotFound` or `StaleVersion` when another
    /// write deleted or changed a variant that moves after it was read; `Internal` when the
    /// database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<ReorderedVariants>, Error> {
        let stored = self.check().await?;
        let mut moved = Vec::new();
        for (position, id) in (0..).zip(&self.variants) {
            let Some(variant) = stored.iter().find(|variant| variant.id == id.0) else {
                continue;
            };
            if variant.position != position {
                let written = db::table(VARIANTS)
                    .filter(col("id").eq(variant.id) & col("version").eq(variant.version))
                    .update(values! {
                        position: position,
                        version: next_version(variant.version)?,
                        updated_at: cx.now,
                        updated_by_kind: cx.updated_by_kind(),
                        updated_by_id: cx.updated_by_id(),
                    })
                    .await
                    .map_err(db_failed)?;
                if written == 0 {
                    let read = stored_version(variant.version)?;
                    return Err(lost_race(VARIANTS, "variant", variant.id, read).await);
                }
                moved.push(variant.sku.clone());
            }
        }
        let items = views(
            variants_of(self.leaf.as_uuid()).await?,
            cx.settings,
            Where::AnyMarket,
        )
        .await?;
        if moved.is_empty() {
            return Ok(Outcome::unchanged(ReorderedVariants { items }));
        }
        let label = items
            .iter()
            .map(|variant| variant.sku.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let event = VariantsReordered {
            meta: cx.event_meta(),
            leaf: self.leaf,
        };
        Ok(changed(
            ReorderedVariants { items },
            Target::Variant,
            None,
            label,
            json!({ "moved": moved }),
            event,
        ))
    }

    async fn check(&self) -> Result<Vec<Variant>, Error> {
        let stored = variants_of(self.leaf.as_uuid()).await?;
        let listed: BTreeSet<Uuid> = self.variants.iter().map(|variant| variant.0).collect();
        let complete = listed.len() == self.variants.len()
            && listed.len() == stored.len()
            && stored.iter().all(|variant| listed.contains(&variant.id));
        if !complete {
            return Err(validation_failed(vec![problem(
                "variants",
                messages::VARIANT_ORDER_INCOMPLETE,
            )]));
        }
        Ok(stored)
    }
}

/// The input of `commerce_variant_archive`: the variant stops being sold and is kept for the
/// orders that refer to it. No-op when it is archived.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArchiveVariant {
    pub(crate) variant: VariantId,
    pub(crate) base_version: Version,
}

/// The input of `commerce_variant_unarchive`: the archived variant returns as `inactive`. No-op
/// when it is not archived.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnarchiveVariant {
    pub(crate) variant: VariantId,
    pub(crate) base_version: Version,
}

impl ArchiveVariant {
    /// Checks the variant and its version.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        let stored = find_variant(self.variant.0).await?;
        checked_variant(&stored, self.base_version).map(drop)
    }

    /// Sets the status `archived`.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<VariantView>, Error> {
        let stored = find_variant(self.variant.0).await?;
        checked_variant(&stored, self.base_version)?;
        set_status(
            cx,
            stored,
            self.base_version,
            VariantStatus::Archived,
            |meta, variant, leaf| VariantArchived {
                meta,
                variant,
                leaf,
            },
        )
        .await
    }
}

impl UnarchiveVariant {
    /// Checks the variant, its version, and that no other variant of the leaf that is not
    /// archived has its option values.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `variant` / `commerce.variant.duplicate_combination`.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Sets the status `inactive`.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<VariantView>, Error> {
        let stored = self.check().await?;
        if stored.status != VariantStatus::Archived {
            return Ok(Outcome::unchanged(
                view_of(stored, cx.settings, Where::AnyMarket).await?,
            ));
        }
        set_status(
            cx,
            stored,
            self.base_version,
            VariantStatus::Inactive,
            |meta, variant, leaf| VariantUnarchived {
                meta,
                variant,
                leaf,
            },
        )
        .await
    }

    async fn check(&self) -> Result<Variant, Error> {
        let stored = find_variant(self.variant.0).await?;
        checked_variant(&stored, self.base_version)?;
        if stored.status == VariantStatus::Archived {
            let values = combinations_of(&[stored.id])
                .await?
                .remove(&stored.id)
                .unwrap_or_default();
            if combination_taken(stored.leaf_id, &values, Some(stored.id)).await? {
                return Err(duplicate_combination("variant"));
            }
        }
        Ok(stored)
    }
}

/// Gives `stored` the status `status` at its next version, with the event `event` makes of the
/// meta, the variant and its leaf; no-op when it has it.
async fn set_status<E: ContentEvent>(
    cx: &OpCx<'_>,
    stored: Variant,
    base: Version,
    status: VariantStatus,
    event: impl FnOnce(EventMeta, VariantId, LeafId) -> E,
) -> Result<Outcome<VariantView>, Error> {
    if stored.status == status {
        return Ok(Outcome::unchanged(
            view_of(stored, cx.settings, Where::AnyMarket).await?,
        ));
    }
    let id = stored.id;
    next_version_of(cx, &stored, base).await?;
    db::table("commerce_variants")
        .filter(col("id").eq(id))
        .update(values! { status: status })
        .await
        .map_err(db_failed)?;
    let view = view_of(find_variant(id).await?, cx.settings, Where::AnyMarket).await?;
    let label = view.sku.clone();
    let event = event(cx.event_meta(), view.id, view.leaf);
    Ok(changed(
        view,
        Target::Variant,
        Some(id),
        label,
        json!({}),
        event,
    ))
}

/// Moves `stored` to its next version at the operation's now, when its stored version still is
/// `base`.
///
/// # Errors
///
/// `NotFound` when another write deleted it meanwhile; `StaleVersion` with the version another
/// write gave it.
async fn next_version_of(cx: &OpCx<'_>, stored: &Variant, base: Version) -> Result<(), Error> {
    let written = db::table(VARIANTS)
        .filter(col("id").eq(stored.id) & col("version").eq(stored.version))
        .update(values! { version: next_version(stored.version)?, updated_at: cx.now, updated_by_kind: cx.updated_by_kind(), updated_by_id: cx.updated_by_id() })
        .await
        .map_err(db_failed)?;
    if written == 0 {
        return Err(lost_race(VARIANTS, "variant", stored.id, base).await);
    }
    Ok(())
}
