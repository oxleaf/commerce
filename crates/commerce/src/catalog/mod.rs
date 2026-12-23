//! Options and variants: the writes `CreateOption`, `UpdateOption`, `DeleteOption` ([`options`]),
//! `CreateVariant`, `UpdateVariant`, `ReorderVariants`, `ArchiveVariant`, `UnarchiveVariant`
//! ([`variants`]) and the reads `commerce_option_list`, `commerce_variant_list` and
//! `commerce_variant_get` ([`reads`]); `SyncLeafVariants` ([`lifecycle`]), with which variants
//! follow their leaf through the trash; and [`sellable`], the rule for where a variant is
//! sellable, which every read and write that tells it goes through.
//!
//! Each write checks its input in `validate` and checks it again in `execute`, inside the same
//! transaction, before it writes: `validate` writes nothing, and `execute` never trusts that it
//! ran. An update writes only when the stored `version` still is the input's `base_version`, so of
//! two concurrent writers the second gets `StaleVersion`.

pub(crate) mod lifecycle;
pub(crate) mod lock;
pub(crate) mod options;
pub(crate) mod reads;
pub(crate) mod sellable;
pub(crate) mod variants;

use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, Condition, col};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::id::LeafId;
use oxleaf::storage::Version;

use crate::models::{LeafState, OptionValue, ProductOption, Variant, VariantStatus};
use crate::ops::errors;
use crate::ops::input::{check_base, stored_version};

/// An option of a leaf with its values, both by position.
#[derive(Clone, Debug)]
pub(crate) struct LoadedOption {
    pub(crate) option: ProductOption,
    pub(crate) values: Vec<OptionValue>,
}

/// The `Internal` error of a failed database call.
pub(crate) fn db_failed(error: laravel::Error) -> Error {
    errors::internal(error)
}

/// A unique index of commerce whose violation means that a value of the input is taken, by the
/// names the databases report it under: the index on PostgreSQL, `table.column` on SQLite.
#[derive(Clone, Copy, Debug)]
pub(crate) struct UniqueIndex {
    pub(crate) postgres: &'static str,
    pub(crate) sqlite: &'static str,
}

/// The SKUs of variants.
pub(crate) const SKU_INDEX: UniqueIndex = UniqueIndex {
    postgres: "commerce_variants_sku_unique",
    sqlite: "commerce_variants.sku",
};

/// The handles of options, per leaf.
pub(crate) const OPTION_HANDLE_INDEX: UniqueIndex = UniqueIndex {
    postgres: "commerce_options_leaf_id_handle_unique",
    sqlite: "commerce_options.handle",
};

/// The error of a write that failed with `error`: `ValidationFailed` with `key` at `path` when it
/// broke `index`, as a concurrent write that passed the same check before it can make it do;
/// [`db_failed`] otherwise.
pub(crate) fn taken_or_failed(
    index: UniqueIndex,
    path: &'static str,
    key: &'static str,
) -> impl FnOnce(laravel::Error) -> Error {
    move |error| {
        let message = format!("{error:#}");
        if db::is_unique_violation(&error)
            && (message.contains(index.postgres) || message.contains(index.sqlite))
        {
            errors::validation_failed(vec![errors::problem(path, key)])
        } else {
            db_failed(error)
        }
    }
}

/// The leaf id of a stored `leaf_id`.
///
/// # Errors
///
/// `Internal` for the nil UUID, which no leaf has.
pub(crate) fn leaf_id(stored: Uuid) -> Result<LeafId, Error> {
    LeafId::from_uuid(stored).map_err(errors::internal)
}

/// The variant `id`.
///
/// # Errors
///
/// `NotFound` for a variant that does not exist.
pub(crate) async fn find_variant(id: Uuid) -> Result<Variant, Error> {
    Variant::query()
        .use_write_connection()
        .filter(Variant::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("variant", id))
}

/// The option `id` with its values.
///
/// # Errors
///
/// `NotFound` for an option that does not exist.
pub(crate) async fn find_option(id: Uuid) -> Result<LoadedOption, Error> {
    let option = ProductOption::query()
        .use_write_connection()
        .filter(ProductOption::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("option", id))?;
    let values = values_of(&[option.id]).await?.remove(&option.id);
    Ok(LoadedOption {
        option,
        values: values.unwrap_or_default(),
    })
}

/// The options of `leaf` with their values, by position.
pub(crate) async fn options_of(leaf: Uuid) -> Result<Vec<LoadedOption>, Error> {
    let options = ProductOption::query()
        .use_write_connection()
        .filter(ProductOption::leaf_id.eq(leaf))
        .order_by(ProductOption::position.asc())
        .order_by(ProductOption::handle.asc())
        .get()
        .await
        .map_err(db_failed)?;
    let ids: Vec<Uuid> = options.iter().map(|option| option.id).collect();
    let mut values = values_of(&ids).await?;
    Ok(options
        .into_iter()
        .map(|option| LoadedOption {
            values: values.remove(&option.id).unwrap_or_default(),
            option,
        })
        .collect())
}

/// The values of the options `ids`, by option, each by position.
pub(crate) async fn values_of(ids: &[Uuid]) -> Result<BTreeMap<Uuid, Vec<OptionValue>>, Error> {
    let values = OptionValue::query()
        .use_write_connection()
        .filter(OptionValue::option_id.is_in(ids))
        .order_by(OptionValue::position.asc())
        .order_by(OptionValue::handle.asc())
        .get()
        .await
        .map_err(db_failed)?;
    let mut by_option: BTreeMap<Uuid, Vec<OptionValue>> = BTreeMap::new();
    for value in values {
        by_option.entry(value.option_id).or_default().push(value);
    }
    Ok(by_option)
}

/// The variants of `leaf`, by position.
pub(crate) async fn variants_of(leaf: Uuid) -> Result<Vec<Variant>, Error> {
    Variant::query()
        .use_write_connection()
        .filter(Variant::leaf_id.eq(leaf))
        .order_by(Variant::position.asc())
        .order_by(Variant::sku.asc())
        .get()
        .await
        .map_err(db_failed)
}

/// The `active` variants of the leaves `leaves`, in one query, by position and then SKU.
pub(crate) async fn active_variants_of(leaves: &[Uuid]) -> Result<Vec<Variant>, Error> {
    Variant::query()
        .use_write_connection()
        .filter(Variant::leaf_id.is_in(leaves) & Variant::status.eq(VariantStatus::Active))
        .order_by(Variant::position.asc())
        .order_by(Variant::sku.asc())
        .get()
        .await
        .map_err(db_failed)
}

/// Which variants a query reads.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Variants<'a> {
    /// The variants with these ids.
    Ids(&'a [Uuid]),
    /// The active variants of these leaves, selected by the database: the query binds one
    /// parameter per leaf, never one per variant.
    ActiveOf(&'a [Uuid]),
}

impl Variants<'_> {
    /// The condition that holds for a row whose column `column` names one of these variants.
    pub(crate) fn condition(self, column: &str) -> Condition {
        match self {
            Variants::Ids(ids) => col(column).is_in(ids),
            Variants::ActiveOf(leaves) => col(column).is_in(
                Variant::query()
                    .filter(
                        Variant::leaf_id.is_in(leaves) & Variant::status.eq(VariantStatus::Active),
                    )
                    .select_column(Variant::id),
            ),
        }
    }
}

/// The leaves that have a variant whose stored `leaf_state` is `state`.
pub(crate) async fn leaves_with(state: LeafState) -> Result<BTreeSet<Uuid>, Error> {
    let leaves: Vec<Uuid> = Variant::query()
        .use_write_connection()
        .filter(Variant::leaf_state.eq(state))
        .pluck(Variant::leaf_id)
        .await
        .map_err(db_failed)?;
    Ok(leaves.into_iter().collect())
}

/// The option values of each of the variants `ids`.
pub(crate) async fn combinations_of(ids: &[Uuid]) -> Result<BTreeMap<Uuid, BTreeSet<Uuid>>, Error> {
    let rows: Vec<(Uuid, Uuid)> = db::table("commerce_variant_option_values")
        .use_write_connection()
        .select(["variant_id", "option_value_id"])
        .filter(col("variant_id").is_in(ids))
        .get()
        .await
        .map_err(db_failed)?;
    let mut combinations: BTreeMap<Uuid, BTreeSet<Uuid>> =
        ids.iter().map(|id| (*id, BTreeSet::new())).collect();
    for (variant, value) in rows {
        combinations.entry(variant).or_default().insert(value);
    }
    Ok(combinations)
}

/// Whether a non-archived variant of `leaf` other than `except` has exactly the option values
/// `combination`.
pub(crate) async fn combination_taken(
    leaf: Uuid,
    combination: &BTreeSet<Uuid>,
    except: Option<Uuid>,
) -> Result<bool, Error> {
    let others: Vec<Uuid> = variants_of(leaf)
        .await?
        .into_iter()
        .filter(|variant| variant.status != VariantStatus::Archived && Some(variant.id) != except)
        .map(|variant| variant.id)
        .collect();
    Ok(combinations_of(&others)
        .await?
        .values()
        .any(|other| other == combination))
}

/// Whether another variant than `except` has the SKU `sku` (case sensitive).
pub(crate) async fn sku_taken(sku: &str, except: Option<Uuid>) -> Result<bool, Error> {
    let holder: Option<Variant> = Variant::query()
        .use_write_connection()
        .filter(Variant::sku.eq(sku))
        .first()
        .await
        .map_err(db_failed)?;
    Ok(holder.is_some_and(|holder| Some(holder.id) != except))
}

/// The variant's version when `base` is it.
///
/// # Errors
///
/// `StaleVersion` with the current version.
pub(crate) fn checked_variant(variant: &Variant, base: Version) -> Result<Version, Error> {
    check_base("variant", base, variant)
}

/// The version after `current`.
///
/// # Errors
///
/// `Internal` when the stored version is not a version.
pub(crate) fn next_version(current: i64) -> Result<i64, Error> {
    stored_version(current)?;
    current
        .checked_add(1)
        .ok_or_else(|| errors::internal("the version cannot grow"))
}
