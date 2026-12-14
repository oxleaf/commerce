//! The option writes (spec `catalog.md` 5.2 and 11): `CreateOption`, `UpdateOption` and
//! `DeleteOption`. An option's values are managed inside `CreateOption` and `UpdateOption`.

use std::collections::BTreeSet;

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::id::LeafId;
use oxleaf::storage::Version;
use serde::Deserialize;
use serde_json::json;

use super::reads::{OptionView, option_view};
use super::{
    LoadedOption, OPTION_HANDLE_INDEX, db_failed, find_option, options_of, taken_or_failed,
    variants_of,
};
use crate::messages;
use crate::models::{OptionValue, ProductOption, VariantStatus};
use crate::ops::errors::{self, Problems};
use crate::ops::input::{Handle, check_base, lost_race};

/// The table of options.
const OPTIONS: &str = "commerce_options";
use crate::events::{OptionCreated, OptionDeleted, OptionUpdated};
use crate::ops::leaves::purchasable_leaf;
use crate::ops::{OpCx, Target, changed};

/// One value of an option in an input: its handle, unique within the option, and its label.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ValueInput {
    pub(crate) handle: Handle,
    pub(crate) label: String,
}

/// The input of `commerce_option_create`: an option of the purchasable `leaf`, such as `size`,
/// with its values in order. It comes after the leaf's other options.
///
/// Every variant the leaf already has gets the option's first value, so each variant keeps one
/// value of every option and no two get the same combination (spec 5.2, rule 3).
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateOption {
    pub(crate) leaf: LeafId,
    pub(crate) handle: Handle,
    pub(crate) label: String,
    /// At least one, in order: `[{ "handle": "m", "label": "M" }, ..]`.
    pub(crate) values: Vec<ValueInput>,
}

/// The input of `commerce_option_update`: a new label, and the option's values as they should be,
/// in order. A value is kept, relabelled or moved by its handle; a value left out is removed,
/// which no variant may still have.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateOption {
    pub(crate) option: Uuid,
    pub(crate) base_version: Version,
    pub(crate) label: Option<String>,
    /// At least one, when given.
    pub(crate) values: Option<Vec<ValueInput>>,
}

/// The input of `commerce_option_delete`. Allowed only while the option's leaf has at most one
/// variant that is not archived; the variants lose their value of it (spec 5.2, rule 4).
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteOption {
    pub(crate) option: Uuid,
    pub(crate) base_version: Version,
}

impl CreateOption {
    /// Checks the leaf, the label, the values and that the handle is free on the leaf.
    ///
    /// # Errors
    ///
    /// `NotFound` for a leaf no site has; `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        let mut problems = Problems::default();
        let leaf_problem = purchasable_leaf(cx, self.leaf).await?;
        if let Some(leaf_problem) = leaf_problem {
            problems.push(leaf_problem);
        }
        check_label(&mut problems, "label", &self.label);
        check_values(&mut problems, &self.values);
        let options = options_of(self.leaf.as_uuid()).await?;
        if options
            .iter()
            .any(|option| option.option.handle == *self.handle)
        {
            problems.add("handle", messages::HANDLE_TAKEN);
        }
        problems.finish()
    }

    /// Stores the option after the leaf's others, at version 1, and gives every variant of the
    /// leaf its first value.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<OptionView>, Error> {
        self.validate(cx).await?;
        let leaf = self.leaf.as_uuid();
        let position = options_of(leaf)
            .await?
            .iter()
            .map(|option| option.option.position)
            .max()
            .map_or(0, |last| last + 1);
        let option = laravel::model::create!(ProductOption {
            leaf_id: leaf,
            handle: self.handle.to_string(),
            label: self.label,
            position,
            version: 1,
            created_at: cx.now,
            updated_at: cx.now,
            updated_by_kind: cx.updated_by_kind().to_owned(),
            updated_by_id: cx.updated_by_id(),
        })
        .await
        .map_err(taken_or_failed(
            OPTION_HANDLE_INDEX,
            "handle",
            messages::HANDLE_TAKEN,
        ))?;
        let mut first = None;
        for (position, value) in (0..).zip(self.values) {
            let value = laravel::model::create!(OptionValue {
                option_id: option.id,
                handle: value.handle.to_string(),
                label: value.label,
                position,
            })
            .await
            .map_err(db_failed)?;
            first.get_or_insert(value.id);
        }

        if let Some(first) = first {
            let variants: Vec<Uuid> = variants_of(leaf)
                .await?
                .iter()
                .map(|variant| variant.id)
                .collect();
            if !variants.is_empty() {
                let rows: Vec<_> = variants
                    .iter()
                    .map(|variant| values! { variant_id: *variant, option_value_id: first })
                    .collect();
                db::table("commerce_variant_option_values")
                    .insert(rows)
                    .await
                    .map_err(db_failed)?;
                touch_variants(cx, &variants).await?;
            }
        }

        let id = option.id;
        let view = option_view(find_option(id).await?)?;
        let label = view.handle.clone();
        let event = OptionCreated {
            meta: cx.event_meta(),
            option: id,
            leaf: self.leaf,
        };
        Ok(changed(
            view,
            Target::Option,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }
}

impl UpdateOption {
    /// Checks the option, its version, the label and the values, and that no variant has a value
    /// the input leaves out.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, `ValidationFailed`, then `InUse` with the variants that have a
    /// removed value.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Writes the label and the values. Nothing changes when both are as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `StaleVersion` when another write changed
    /// the option meanwhile; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<OptionView>, Error> {
        let stored = self.check().await?;
        let id = stored.option.id;
        let label = self
            .label
            .clone()
            .filter(|label| *label != stored.option.label);
        let values_changed = self.values.as_ref().is_some_and(|values| {
            values.len() != stored.values.len()
                || values.iter().zip(&stored.values).any(|(input, value)| {
                    *input.handle != value.handle || input.label != value.label
                })
        });
        if label.is_none() && !values_changed {
            return Ok(Outcome::unchanged(option_view(stored)?));
        }

        let mut changes = Vec::new();
        if let Some(label) = &label {
            changes.push("label");
            let written = db::table("commerce_options")
                .filter(col("id").eq(id) & col("version").eq(stored.option.version))
                .update(values! { label: label.as_str() })
                .await
                .map_err(db_failed)?;
            if written == 0 {
                return Err(lost_race(OPTIONS, "option", id, self.base_version).await);
            }
        }
        if let Some(values) = self.values.as_ref().filter(|_| values_changed) {
            changes.push("values");
            write_values(id, &stored.values, values).await?;
        }
        let written = db::table("commerce_options")
            .filter(col("id").eq(id) & col("version").eq(stored.option.version))
            .update(values! {
                version: super::next_version(stored.option.version)?,
                updated_at: cx.now,
                updated_by_kind: cx.updated_by_kind(),
                updated_by_id: cx.updated_by_id(),
            })
            .await
            .map_err(db_failed)?;
        if written == 0 {
            return Err(lost_race(OPTIONS, "option", id, self.base_version).await);
        }

        let view = option_view(find_option(id).await?)?;
        let target = view.handle.clone();
        let event = OptionUpdated {
            meta: cx.event_meta(),
            option: id,
            leaf: view.leaf,
        };
        Ok(changed(
            view,
            Target::Option,
            Some(id),
            target,
            json!({ "changed": changes }),
            event,
        ))
    }

    async fn check(&self) -> Result<LoadedOption, Error> {
        let stored = find_option(self.option).await?;
        check_base("option", self.base_version, &stored.option)?;
        let mut problems = Problems::default();
        if let Some(label) = &self.label {
            check_label(&mut problems, "label", label);
        }
        if let Some(values) = &self.values {
            check_values(&mut problems, values);
        }
        problems.finish()?;

        if let Some(values) = &self.values {
            let removed: Vec<Uuid> = stored
                .values
                .iter()
                .filter(|value| !values.iter().any(|input| *input.handle == value.handle))
                .map(|value| value.id)
                .collect();
            let users = variants_with_values(&removed).await?;
            if !users.is_empty() {
                let total = u32::try_from(users.len()).unwrap_or(u32::MAX);
                return Err(errors::in_use("option", stored.option.handle, users, total));
            }
        }
        Ok(stored)
    }
}

impl DeleteOption {
    /// Checks the option, its version and rule 4 of spec 5.2.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `InUse` with the leaf's variants that are not archived
    /// when there are two or more.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Deletes the option and its values; each variant that had one of them loses it and moves to
    /// its next version.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<OptionView>, Error> {
        let stored = self.check().await?;
        let id = stored.option.id;
        let values: Vec<Uuid> = stored.values.iter().map(|value| value.id).collect();
        let variants: Vec<Uuid> = db::table("commerce_variant_option_values")
            .use_write_connection()
            .filter(col("option_value_id").is_in(&values))
            .pluck("variant_id")
            .await
            .map_err(db_failed)?;
        db::table("commerce_variant_option_values")
            .filter(col("option_value_id").is_in(&values))
            .delete()
            .await
            .map_err(db_failed)?;
        db::table("commerce_option_values")
            .filter(col("option_id").eq(id))
            .delete()
            .await
            .map_err(db_failed)?;
        let deleted = db::table("commerce_options")
            .filter(col("id").eq(id) & col("version").eq(stored.option.version))
            .delete()
            .await
            .map_err(db_failed)?;
        if deleted == 0 {
            return Err(lost_race(OPTIONS, "option", id, self.base_version).await);
        }
        touch_variants(cx, &variants).await?;

        let view = option_view(stored)?;
        let label = view.handle.clone();
        let event = OptionDeleted {
            meta: cx.event_meta(),
            option: id,
            leaf: view.leaf,
        };
        Ok(changed(
            view,
            Target::Option,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }

    async fn check(&self) -> Result<LoadedOption, Error> {
        let stored = find_option(self.option).await?;
        check_base("option", self.base_version, &stored.option)?;
        let live: Vec<_> = variants_of(stored.option.leaf_id)
            .await?
            .into_iter()
            .filter(|variant| variant.status != VariantStatus::Archived)
            .collect();
        if live.len() > 1 {
            let usages = live
                .iter()
                .map(|variant| json!({ "variant": variant.id, "sku": variant.sku }))
                .collect();
            let total = u32::try_from(live.len()).unwrap_or(u32::MAX);
            return Err(errors::in_use(
                "option",
                &stored.option.handle,
                usages,
                total,
            ));
        }
        Ok(stored)
    }
}

/// `validation.required` at `path` for a label that is blank.
fn check_label(problems: &mut Problems, path: &str, label: &str) {
    if label.trim().is_empty() {
        problems.add(path, "validation.required");
    }
}

/// `validation.required` at `values` when there is none; at each value, a blank label and a
/// handle an earlier value has (`validation.duplicate`).
fn check_values(problems: &mut Problems, values: &[ValueInput]) {
    if values.is_empty() {
        problems.add("values", "validation.required");
    }
    let mut seen = BTreeSet::new();
    for (index, value) in values.iter().enumerate() {
        if !seen.insert(&value.handle) {
            problems.add(format!("values.{index}.handle"), "validation.duplicate");
        }
        check_label(problems, &format!("values.{index}.label"), &value.label);
    }
}

/// The variants that have one of the option values `values`, as `InUse` usages.
async fn variants_with_values(values: &[Uuid]) -> Result<Vec<serde_json::Value>, Error> {
    let rows: Vec<(Uuid, String)> = db::table("commerce_variant_option_values as vov")
        .use_write_connection()
        .join(
            "commerce_variants as v",
            col("v.id").eq(col("vov.variant_id")),
        )
        .select(["v.id", "v.sku"])
        .filter(col("vov.option_value_id").is_in(values))
        .order_by(col("v.sku"))
        .get()
        .await
        .map_err(db_failed)?;
    Ok(rows
        .into_iter()
        .map(|(variant, sku)| json!({ "variant": variant, "sku": sku }))
        .collect())
}

/// Makes the option's values those of `input`, in its order: relabels and moves the kept ones,
/// adds the new ones and removes the rest.
async fn write_values(
    option: Uuid,
    stored: &[OptionValue],
    input: &[ValueInput],
) -> Result<(), Error> {
    let removed: Vec<Uuid> = stored
        .iter()
        .filter(|value| !input.iter().any(|kept| *kept.handle == value.handle))
        .map(|value| value.id)
        .collect();
    db::table("commerce_option_values")
        .filter(col("id").is_in(&removed))
        .delete()
        .await
        .map_err(db_failed)?;
    for (position, value) in (0..).zip(input) {
        match stored.iter().find(|stored| stored.handle == *value.handle) {
            Some(existing) => {
                if existing.label != value.label || existing.position != position {
                    db::table("commerce_option_values")
                        .filter(col("id").eq(existing.id))
                        .update(values! { label: value.label.as_str(), position: position })
                        .await
                        .map_err(db_failed)?;
                }
            }
            None => {
                laravel::model::create!(OptionValue {
                    option_id: option,
                    handle: value.handle.to_string(),
                    label: value.label.as_str(),
                    position,
                })
                .await
                .map_err(db_failed)?;
            }
        }
    }
    Ok(())
}

/// Moves the variants `ids` to their next version, changed at the operation's now.
pub(crate) async fn touch_variants(cx: &OpCx<'_>, ids: &[Uuid]) -> Result<(), Error> {
    if ids.is_empty() {
        return Ok(());
    }
    db::table("commerce_variants")
        .filter(col("id").is_in(ids))
        .update(values! { version: col("version") + 1, updated_at: cx.now, updated_by_kind: cx.updated_by_kind(), updated_by_id: cx.updated_by_id() })
        .await
        .map_err(db_failed)?;
    Ok(())
}
