//! The input types many operations share: a commerce [`Handle`], a [`Sku`], a [`BoundedVec`] of
//! rows, the paging of list reads ([`Paging`]) and the `base_version` of updates, which is core's
//! [`Version`] (spec `catalog.md` 2.1, 5.2, 7.2 and 12).
//!
//! A value of the wrong form is refused while the input decodes, as core refuses its own
//! `Handle`: `InvalidInput` with the code `format` (`range` for too many rows), and the input
//! schema publishes the same rule.

use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;

use laravel::db::{self, col};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::query::Page;
use oxleaf::storage::Version;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize};

use super::errors;

/// The rows of a page when the input names none (spec 12).
pub(crate) const PER_PAGE: u32 = 50;
/// The most rows a page has (spec 12).
pub(crate) const MAX_PER_PAGE: u32 = 200;

/// Whether `text` is a commerce handle: `^[a-z][a-z0-9-]{0,31}$`. Markets, options, option
/// values, customer groups and price lists have one.
pub(crate) fn is_handle(text: &str) -> bool {
    let mut bytes = text.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && text.len() <= 32
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// Whether `text` is a SKU: 1 to 64 characters of `[A-Za-z0-9._-]` (spec 5.2, rule 2).
pub(crate) fn is_sku(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

/// A commerce handle in an input, `^[a-z][a-z0-9-]{0,31}$`. Whether it is taken is checked when the
/// operation runs.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub(crate) struct Handle(String);

/// A SKU in an input: 1 to 64 characters of `[A-Za-z0-9._-]`, compared case sensitively.
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub(crate) struct Sku(String);

macro_rules! text_input {
    ($name:ident, $check:path, $refusal:literal, $pattern:literal, $min:literal, $max:literal) => {
        impl Deref for $name {
            type Target = str;

            fn deref(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Debug::fmt(&self.0, f)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<$name, D::Error> {
                let text = String::deserialize(deserializer)?;
                if $check(&text) {
                    Ok($name(text))
                } else {
                    Err(serde::de::Error::custom(format!(
                        concat!("{:?} is not ", $refusal),
                        text
                    )))
                }
            }
        }

        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_: &mut SchemaGenerator) -> Schema {
                schemars::json_schema!({
                    "type": "string",
                    "pattern": $pattern,
                    "minLength": $min,
                    "maxLength": $max,
                })
            }
        }
    };
}

text_input!(
    Handle,
    is_handle,
    "a handle: a lowercase letter, then at most 31 lowercase letters, digits and hyphens",
    "^[a-z][a-z0-9-]{0,31}$",
    1,
    32
);
text_input!(
    Sku,
    is_sku,
    "a SKU: 1 to 64 letters, digits, dots, underscores and hyphens",
    "^[A-Za-z0-9._-]{1,64}$",
    1,
    64
);

/// A nullable field of an update: left out ([`Change::Keep`], with `#[serde(default)]`), it keeps
/// the stored value; given, it sets it, and `null` clears it. Its schema is that of `Option<T>`.
///
/// Core's input schema takes `null` out of every optional field that does not carry
/// `#[schemars(extend("x-oxleaf-nullable" = true))]`, and its decoder then refuses `null` there, so
/// every `Change` field of an input carries that marker.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Change<T> {
    #[default]
    Keep,
    Set(Option<T>),
}

impl<T> Change<T> {
    /// The value the field is set to; `None` when it is kept or cleared.
    pub(crate) fn value(self) -> Option<T> {
        match self {
            Change::Keep => None,
            Change::Set(value) => value,
        }
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Change<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<T>::deserialize(deserializer).map(Change::Set)
    }
}

impl<T: JsonSchema> JsonSchema for Change<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Option::<T>::schema_name()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        Option::<T>::json_schema(generator)
    }
}

/// The JSON Schema of a field that must be given and may be `null`, for
/// `#[schemars(with = "crate::ops::input::Nullable<T>")]` on an `Option<T>` read with
/// `deserialize_with`: the schema of `Option<T>`, listed as required. `#[schemars(required)]`
/// would publish the schema of `T` alone, which refuses `null`.
pub(crate) struct Nullable<T>(PhantomData<T>);

impl<T: JsonSchema> JsonSchema for Nullable<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Option::<T>::schema_name()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        Option::<T>::json_schema(generator)
    }
}

/// The JSON Schema of a time, `{"type": "string", "format": "date-time"}`, for
/// `#[schemars(with = "crate::ops::input::WireTime")]`: schemars has no schema for jiff 1, and
/// core's own is crate-private.
pub(crate) struct WireTime;

impl JsonSchema for WireTime {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "DateTime".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        schemars::json_schema!({ "type": "string", "format": "date-time" })
    }
}

/// The rows of an input, at most `MAX` of them: `SetPrices` takes at most 500 (spec 7.2, rule 5).
/// More is `InvalidInput` with the code `range` at the field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub(crate) struct BoundedVec<T, const MAX: usize>(Vec<T>);

impl<T, const MAX: usize> BoundedVec<T, MAX> {
    /// `rows`, or `None` when there are more than `MAX`.
    pub(crate) fn new(rows: Vec<T>) -> Option<Self> {
        (rows.len() <= MAX).then_some(BoundedVec(rows))
    }

    /// The rows.
    pub(crate) fn into_inner(self) -> Vec<T> {
        self.0
    }
}

impl<T, const MAX: usize> Deref for BoundedVec<T, MAX> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<'de, T: Deserialize<'de>, const MAX: usize> Deserialize<'de> for BoundedVec<T, MAX> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let rows = Vec::<T>::deserialize(deserializer)?;
        if rows.len() > MAX {
            return Err(serde::de::Error::invalid_length(
                rows.len(),
                &format!("at most {MAX} rows").as_str(),
            ));
        }
        Ok(BoundedVec(rows))
    }
}

impl<T: JsonSchema, const MAX: usize> JsonSchema for BoundedVec<T, MAX> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        format!("BoundedVec_{}_{MAX}", T::schema_name()).into()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = Vec::<T>::json_schema(generator);
        schema.insert("maxItems".to_owned(), MAX.into());
        schema
    }
}

/// The page and page size of a list read: `page` from 1 (1 when absent), `per_page` from 1 to
/// [`MAX_PER_PAGE`] ([`PER_PAGE`] when absent). A list input declares `page: Option<u32>` and
/// `per_page: Option<u32>` itself, beside its `q`, `sort` and filters, because an input that rejects
/// unknown keys cannot flatten a shared struct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Paging {
    pub(crate) page: u32,
    pub(crate) per_page: u32,
}

impl Paging {
    /// The paging of an input's `page` and `per_page`.
    ///
    /// # Errors
    ///
    /// `InvalidInput` with the code `range` at `/page` or `/per_page`, with core's messages.
    pub(crate) fn checked(page: Option<u32>, per_page: Option<u32>) -> Result<Paging, Error> {
        let page = page.unwrap_or(1);
        if page == 0 {
            return Err(errors::invalid_input(
                "/page",
                "range",
                "The page starts at 1.",
            ));
        }
        let per_page = per_page.unwrap_or(PER_PAGE);
        if per_page == 0 || per_page > MAX_PER_PAGE {
            return Err(errors::invalid_input(
                "/per_page",
                "range",
                format!("per_page is from 1 to {MAX_PER_PAGE}."),
            ));
        }
        Ok(Paging { page, per_page })
    }

    /// The rows before this page, for the query's `offset`.
    pub(crate) fn offset(self) -> u64 {
        u64::from(self.page - 1) * u64::from(self.per_page)
    }

    /// The rows of this page, for the query's `limit`.
    pub(crate) fn limit(self) -> u64 {
        u64::from(self.per_page)
    }

    /// The page of `items` out of `total` matching rows.
    pub(crate) fn page<R>(self, items: Vec<R>, total: u64) -> Page<R> {
        Page {
            items,
            total,
            page: self.page,
            per_page: self.per_page,
        }
    }
}

/// The version of a stored `version` column.
///
/// # Errors
///
/// `Internal` when the column holds no version (0 or less): the table is corrupt.
pub(crate) fn stored_version(column: i64) -> Result<Version, Error> {
    u64::try_from(column)
        .ok()
        .and_then(Version::new)
        .ok_or_else(|| errors::internal(format!("the stored version {column} is not a version")))
}

/// The `version` column of a version.
pub(crate) fn version_column(version: Version) -> i64 {
    i64::try_from(version.get()).unwrap_or(i64::MAX)
}

/// A versioned row's version and its last change: when, and by whom (the `updated_by_kind` and
/// `updated_by_id` columns).
pub(crate) struct LastChange<'a> {
    pub(crate) version: i64,
    pub(crate) at: Timestamp,
    pub(crate) by_kind: &'a str,
    pub(crate) by_id: Option<Uuid>,
}

/// A row with a `version`, `updated_at` and `updated_by`.
pub(crate) trait Versioned {
    fn last_change(&self) -> LastChange<'_>;
}

/// Implements [`Versioned`] for rows with the columns `version`, `updated_at`, `updated_by_kind`
/// and `updated_by_id`.
macro_rules! versioned {
    ($($row:ty),* $(,)?) => {$(
        impl Versioned for $row {
            fn last_change(&self) -> LastChange<'_> {
                LastChange {
                    version: self.version,
                    at: self.updated_at,
                    by_kind: &self.updated_by_kind,
                    by_id: self.updated_by_id,
                }
            }
        }
    )*};
}

versioned!(
    Stamp,
    crate::models::Variant,
    crate::models::ProductOption,
    crate::models::CustomerGroup,
    crate::models::Company,
    crate::models::PriceList,
);

/// The record's version when the input's `base_version` is it (spec 5.2, rule 7).
///
/// # Errors
///
/// `StaleVersion` for `resource` with the current version, the moment it last changed and the
/// actor that changed it; `Internal` when the row holds no version.
pub(crate) fn check_base(
    resource: &str,
    base: Version,
    row: &impl Versioned,
) -> Result<Version, Error> {
    let last = row.last_change();
    let current = stored_version(last.version)?;
    if current == base {
        Ok(current)
    } else {
        Err(errors::stale_version(
            resource,
            current,
            base,
            last.at,
            errors::actor_ref(last.by_kind, last.by_id),
        ))
    }
}

/// The version of a row and its last change, as [`lost_race`] reads them again.
#[derive(db::FromRow)]
struct Stamp {
    version: i64,
    updated_at: Timestamp,
    updated_by_kind: String,
    updated_by_id: Option<Uuid>,
}

/// The error of a write guarded by `version = read` that changed no row of `table`: another
/// transaction deleted the record `id` of `resource` or wrote it since it was read at version
/// `read` (spec 5.2, rule 7, and 14, rule 2).
///
/// `NotFound` when the row is gone; `StaleVersion` with its version now when that moved;
/// `Internal` when neither, or when the database fails.
pub(crate) async fn lost_race(
    table: &'static str,
    resource: &str,
    id: Uuid,
    read: Version,
) -> Error {
    let stamp = db::table(table)
        .use_write_connection()
        .select(["version", "updated_at", "updated_by_kind", "updated_by_id"])
        .filter(col("id").eq(id))
        .first::<Stamp>()
        .await;
    match stamp {
        Err(error) => errors::internal(error),
        Ok(None) => errors::not_found(resource, id),
        Ok(Some(now)) => check_base(resource, read, &now).err().unwrap_or_else(|| {
            errors::internal(format!("the {resource} {id} changed while it was written"))
        }),
    }
}

#[cfg(test)]
mod tests {
    use oxleaf::action::{ErrorData, ErrorKind};
    use serde::Deserialize;
    use serde_json::{Value, json};

    use super::*;
    use crate::ops::decode::decode;

    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Input {
        handle: Option<Handle>,
        sku: Option<Sku>,
        prices: Option<BoundedVec<u32, 3>>,
    }

    fn refusal(input: Value) -> (String, String) {
        let error = decode::<Input>(input).expect_err("refused");
        match error.data {
            ErrorData::InvalidInput { issues } => {
                (issues[0].pointer.clone(), issues[0].code.clone())
            }
            other => panic!("not invalid_input: {other:?}"),
        }
    }

    fn pair(pointer: &str, code: &str) -> (String, String) {
        (pointer.to_owned(), code.to_owned())
    }

    #[test]
    fn a_handle_is_a_lowercase_letter_then_up_to_31_of_letters_digits_and_hyphens() {
        let longest = format!("a{}", "b-9".repeat(10) + "c");
        assert_eq!(longest.len(), 32);

        for handle in ["a", "eu", "b2b-dealers", "x-", longest.as_str()] {
            let input: Input = decode(json!({ "handle": handle })).expect(handle);
            assert_eq!(input.handle.as_deref(), Some(handle));
        }
        for handle in ["", "Eu", "1eu", "-eu", "e_u", "e u", &format!("{longest}d")] {
            assert_eq!(
                refusal(json!({ "handle": handle })),
                pair("/handle", "format"),
                "{handle:?}"
            );
        }
    }

    #[test]
    fn a_sku_is_1_to_64_of_letters_digits_dots_underscores_and_hyphens() {
        let longest = "A".repeat(64);

        for sku in ["HO-RED", "x", "a.b_c-D9", longest.as_str()] {
            let input: Input = decode(json!({ "sku": sku })).expect(sku);
            assert_eq!(input.sku.as_deref(), Some(sku));
        }
        for sku in ["", "HO RED", "HO/RED", "hé", &format!("{longest}A")] {
            assert_eq!(
                refusal(json!({ "sku": sku })),
                pair("/sku", "format"),
                "{sku:?}"
            );
        }
    }

    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    struct Update {
        #[serde(default)]
        #[schemars(extend("x-oxleaf-nullable" = true))]
        weight_g: Change<i32>,
    }

    #[test]
    fn a_change_left_out_keeps_and_null_clears() {
        let weight = |input: Value| decode::<Update>(input).expect("decodes").weight_g;

        assert_eq!(weight(json!({})), Change::Keep);
        assert_eq!(weight(json!({ "weight_g": null })), Change::Set(None));
        assert_eq!(weight(json!({ "weight_g": 450 })), Change::Set(Some(450)));
        assert_eq!(weight(json!({ "weight_g": 450 })).value(), Some(450));
        assert_eq!(weight(json!({})).value(), None);
    }

    #[test]
    fn rows_up_to_the_bound_decode() {
        let input: Input = decode(json!({ "prices": [1, 2, 3] })).expect("three rows");

        assert_eq!(
            input.prices.map(BoundedVec::into_inner),
            Some(vec![1, 2, 3])
        );
    }

    #[test]
    fn one_row_over_the_bound_is_out_of_range_at_the_field() {
        let error = decode::<Input>(json!({ "prices": [1, 2, 3, 4] })).expect_err("four rows");

        assert_eq!(error.kind, ErrorKind::InvalidInput);
        assert_eq!(
            error.to_json()["error"]["issues"],
            json!([{
                "pointer": "/prices",
                "code": "range",
                "message": "Invalid length 4, expected at most 3 rows.",
            }])
        );
    }

    #[test]
    fn the_schemas_publish_the_rules() {
        let schema = |value: Schema| Value::from(value);
        let mut generator = SchemaGenerator::default();

        assert_eq!(
            schema(Handle::json_schema(&mut generator)),
            json!({ "type": "string", "pattern": "^[a-z][a-z0-9-]{0,31}$", "minLength": 1, "maxLength": 32 })
        );
        assert_eq!(
            schema(Sku::json_schema(&mut generator)),
            json!({ "type": "string", "pattern": "^[A-Za-z0-9._-]{1,64}$", "minLength": 1, "maxLength": 64 })
        );
        assert_eq!(
            schema(BoundedVec::<u32, 500>::json_schema(&mut generator))["maxItems"],
            json!(500)
        );
        assert_eq!(
            schema(WireTime::json_schema(&mut generator)),
            json!({ "type": "string", "format": "date-time" })
        );
    }

    #[test]
    fn paging_defaults_to_the_first_page_of_fifty() {
        let paging = Paging::checked(None, None).expect("the defaults");

        assert_eq!(
            paging,
            Paging {
                page: 1,
                per_page: 50
            }
        );
        assert_eq!((paging.offset(), paging.limit()), (0, 50));
    }

    #[test]
    fn paging_skips_the_rows_of_the_pages_before() {
        let paging = Paging::checked(Some(3), Some(200)).expect("the largest page");

        assert_eq!((paging.offset(), paging.limit()), (400, 200));
        assert_eq!(
            serde_json::to_value(paging.page(vec!["a"], 401)).expect("serializes"),
            json!({ "items": ["a"], "total": 401, "page": 3, "per_page": 200 })
        );
    }

    #[test]
    fn paging_refuses_page_zero_and_page_sizes_outside_1_to_200() {
        let issue = |page, per_page| {
            Paging::checked(page, per_page)
                .expect_err("refused")
                .to_json()["error"]
                .clone()
        };

        assert_eq!(
            issue(Some(0), None),
            json!({
                "kind": "invalid_input",
                "message": "The page starts at 1.",
                "issues": [{ "pointer": "/page", "code": "range", "message": "The page starts at 1." }],
            })
        );
        for per_page in [0, 201] {
            assert_eq!(
                issue(None, Some(per_page))["issues"],
                json!([{ "pointer": "/per_page", "code": "range", "message": "per_page is from 1 to 200." }]),
                "{per_page}"
            );
        }
    }

    #[test]
    fn a_stored_version_is_a_positive_number() {
        assert_eq!(stored_version(7).map(Version::get).ok(), Some(7));
        assert_eq!(version_column(Version::new(7).expect("a version")), 7);
        for column in [0, -1] {
            assert_eq!(
                stored_version(column).expect_err("no version").kind,
                ErrorKind::Internal,
                "{column}"
            );
        }
    }

    #[test]
    fn the_current_base_version_passes_and_an_older_one_is_stale() {
        let user = Uuid::new_v4();
        let row = Stamp {
            version: 3,
            updated_at: "2026-12-08T12:00:00Z".parse().expect("a time"),
            updated_by_kind: "user".to_owned(),
            updated_by_id: Some(user),
        };
        let version = |n| Version::new(n).expect("a version");

        assert_eq!(
            check_base("variant", version(3), &row).ok(),
            Some(version(3))
        );

        let stale = check_base("variant", version(2), &row).expect_err("stale");
        assert_eq!(stale.kind, ErrorKind::StaleVersion);
        let json = stale.to_json();
        assert_eq!(json["error"]["current_version"], 3);
        assert_eq!(json["error"]["at"], "2026-12-08T12:00:00Z");
        assert_eq!(
            json["error"]["actor"],
            json!({ "kind": "user", "user": user.to_string() })
        );
    }
}
