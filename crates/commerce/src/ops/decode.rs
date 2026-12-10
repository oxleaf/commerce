//! Decoding a JSON input into an operation's input struct, with the `InvalidInput` issues of core's
//! decoder (core `actions.md` 5.2): the first problem in document order, a JSON Pointer to it and
//! one of the codes `missing`, `unknown_field`, `type`, `format`, `enum` and `range`. As core's,
//! it first refuses `null` in an optional field whose input schema does not take it.
//!
//! Core's decoder and input schema are crate-private. From C-05 on, the dispatcher decodes every
//! input and this module serves only the tests that call an operation directly.

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use serde_path_to_error::Segment;

use super::errors;
use oxleaf::Error;

/// The marker of a field that accepts `null` (core `action/schema.rs`).
const NULLABLE: &str = "x-oxleaf-nullable";

/// Decodes `input` into `T`.
///
/// # Errors
///
/// `InvalidInput` with one issue: the input is not an object (`type`, pointer `""`), a field that
/// is never `null` holds `null` (`type`), or `serde` refuses it.
pub(crate) fn decode<T: DeserializeOwned + JsonSchema>(input: Value) -> Result<T, Error> {
    let Value::Object(object) = &input else {
        return Err(issue(
            "",
            "type",
            "The input must be a JSON object.".to_owned(),
        ));
    };
    let never_null = non_nullable::<T>();
    if let Some((key, _)) = object
        .iter()
        .find(|(key, value)| value.is_null() && never_null.contains(key))
    {
        return Err(issue(
            &pointer(std::slice::from_ref(key)),
            "type",
            format!("The input field `{key}` may be left out but is never null."),
        ));
    }
    serde_path_to_error::deserialize(input).map_err(|error| refused(&error))
}

/// The optional fields of `T` that never take `null`, by core's rule (`action/schema.rs`,
/// `input_schema`): every top-level property that is not required, does not carry the
/// [`NULLABLE`] marker and whose schema takes `null`, which core's published schema then removes.
pub(crate) fn non_nullable<T: JsonSchema>() -> Vec<String> {
    let root = Value::from(
        SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<T>(),
    );
    let required: Vec<&str> = root
        .get("required")
        .and_then(Value::as_array)
        .map(|keys| keys.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let Some(Value::Object(properties)) = root.get("properties") else {
        return Vec::new();
    };
    properties
        .iter()
        .filter(|(key, property)| {
            property.get(NULLABLE) != Some(&Value::Bool(true))
                && !required.contains(&key.as_str())
                && takes_null(property)
        })
        .map(|(key, _)| key.clone())
        .collect()
}

/// Whether a schema takes `null` the ways core's `strip_null` removes it: in a `type` list, in an
/// `enum`, or as the `{ "type": "null" }` branch of an `anyOf`.
fn takes_null(schema: &Value) -> bool {
    let has = |key: &str, test: &dyn Fn(&Value) -> bool| {
        schema
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|items| items.iter().any(test))
    };
    has("type", &|kind| kind == "null")
        || has("enum", &Value::is_null)
        || has("anyOf", &|branch| branch == &json!({ "type": "null" }))
}

/// The issue of a refusal by `serde`, at the path where it happened.
fn refused(error: &serde_path_to_error::Error<serde_json::Error>) -> Error {
    let mut segments: Vec<String> = error
        .path()
        .iter()
        .filter_map(|segment| match segment {
            Segment::Map { key } => Some(key.clone()),
            Segment::Seq { index } => Some(index.to_string()),
            Segment::Enum { .. } | Segment::Unknown => None,
        })
        .collect();
    let text = error.inner().to_string();
    let (code, field) = classify(&text);
    if let Some(field) = field
        && segments.last() != Some(&field)
    {
        segments.push(field);
    }
    let at = pointer(&segments);
    let message = match (code, segments.last()) {
        ("missing", Some(field)) => format!("The input needs the field `{field}`."),
        ("unknown_field", Some(field)) => format!("The input has no field `{field}`."),
        _ => format!("{}.", capitalized(&text)),
    };
    issue(&at, code, message)
}

/// The code of a `serde` message, and the field it names for `missing` and `unknown_field`.
fn classify(text: &str) -> (&'static str, Option<String>) {
    if let Some(rest) = text.strip_prefix("missing field `") {
        return ("missing", quoted(rest));
    }
    if let Some(rest) = text.strip_prefix("unknown field `") {
        return ("unknown_field", quoted(rest));
    }
    let code = if text.starts_with("invalid type") {
        "type"
    } else if text.starts_with("unknown variant") {
        "enum"
    } else if text.starts_with("invalid length")
        || text.starts_with("invalid value: integer")
        || text.contains("is not a version")
        || text.contains("out of range")
    {
        "range"
    } else {
        "format"
    };
    (code, None)
}

/// The text up to the closing backtick.
fn quoted(rest: &str) -> Option<String> {
    rest.split_once('`').map(|(field, _)| field.to_owned())
}

/// A JSON Pointer of segments: `""` for none, else `/` before each, with `~` and `/` escaped.
fn pointer(segments: &[String]) -> String {
    segments.iter().fold(String::new(), |mut pointer, segment| {
        pointer.push('/');
        pointer.push_str(&segment.replace('~', "~0").replace('/', "~1"));
        pointer
    })
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The `InvalidInput` error of one issue; its message names the kind of problem and where.
fn issue(at: &str, code: &str, detail: String) -> Error {
    let what = match code {
        "missing" => "Missing field",
        "unknown_field" => "Unknown field",
        "type" => "Wrong type",
        "enum" => "Unknown value",
        "range" => "Out of range",
        _ => "Invalid format",
    };
    let place = if at.is_empty() {
        "in the input".to_owned()
    } else {
        format!("at {at}")
    };
    let mut error = errors::invalid_input(at, code, detail);
    error.message = format!("{what} {place}.");
    error
}

#[cfg(test)]
mod tests {
    use oxleaf::action::{ErrorData, ErrorKind};
    use serde::Deserialize;
    use serde_json::json;

    use super::*;

    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code, reason = "only decoding is tested")]
    struct Input {
        name: String,
        count: u8,
        #[serde(default)]
        mode: Mode,
        rows: Option<Vec<Row>>,
        #[schemars(extend("x-oxleaf-nullable" = true))]
        note: Option<String>,
    }

    #[derive(Debug, Default, Deserialize, JsonSchema)]
    #[serde(rename_all = "snake_case")]
    enum Mode {
        #[default]
        Fixed,
        Derived,
    }

    #[derive(Debug, Deserialize, JsonSchema)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code, reason = "only decoding is tested")]
    struct Row {
        amount: u32,
    }

    fn first_issue(input: Value) -> (String, String) {
        let error = decode::<Input>(input).expect_err("refused");
        assert_eq!(error.kind, ErrorKind::InvalidInput);
        match error.data {
            ErrorData::InvalidInput { issues } => {
                let issue = issues.into_iter().next().expect("one issue");
                (issue.pointer, issue.code)
            }
            other => panic!("not invalid_input: {other:?}"),
        }
    }

    fn pair(pointer: &str, code: &str) -> (String, String) {
        (pointer.to_owned(), code.to_owned())
    }

    #[test]
    fn each_refusal_has_the_code_and_pointer_of_core() {
        let cases = [
            (json!({ "count": 1 }), pair("/name", "missing")),
            (
                json!({ "name": "a", "count": 1, "foo": 1 }),
                pair("/foo", "unknown_field"),
            ),
            (json!({ "name": "a", "count": "1" }), pair("/count", "type")),
            (
                json!({ "name": "a", "count": 1, "mode": "loud" }),
                pair("/mode", "enum"),
            ),
            (
                json!({ "name": "a", "count": 300 }),
                pair("/count", "range"),
            ),
            (json!({ "name": "a", "count": -1 }), pair("/count", "range")),
            (
                json!({ "name": "a", "count": 1, "rows": [{ "amount": 1 }, { "amount": "x" }] }),
                pair("/rows/1/amount", "type"),
            ),
            (
                json!({ "name": "a", "count": 1, "rows": [{ "a/b": 1 }] }),
                pair("/rows/0/a~1b", "unknown_field"),
            ),
            (json!([1, 2]), pair("", "type")),
            (
                json!({ "name": "a", "count": 1, "rows": null }),
                pair("/rows", "type"),
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(first_issue(input.clone()), expected, "{input}");
        }
    }

    #[test]
    fn the_message_names_the_kind_of_problem_and_where() {
        let error =
            decode::<Input>(json!({ "name": "a", "count": 1, "foo": 1 })).expect_err("refused");

        assert_eq!(error.message, "Unknown field at /foo.");
        assert_eq!(
            error.to_json()["error"]["issues"][0]["message"],
            "The input has no field `foo`."
        );
    }

    #[test]
    fn only_the_optional_fields_without_the_marker_never_take_null() {
        assert_eq!(non_nullable::<Input>(), ["rows"]);

        let input: Input =
            decode(json!({ "name": "a", "count": 1, "note": null })).expect("decodes");
        assert!(input.note.is_none());
        let error =
            decode::<Input>(json!({ "name": "a", "count": 1, "rows": null })).expect_err("refused");
        assert_eq!(
            error.to_json()["error"]["issues"][0]["message"],
            "The input field `rows` may be left out but is never null."
        );
    }

    #[test]
    fn a_valid_input_decodes() {
        let input: Input =
            decode(json!({ "name": "a", "count": 3, "mode": "derived" })).expect("decodes");

        assert_eq!(input.count, 3);
        assert!(matches!(input.mode, Mode::Derived));
    }
}
