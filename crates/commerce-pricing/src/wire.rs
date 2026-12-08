//! JSON Schemas of wire forms that schemars does not know.

use std::borrow::Cow;

/// The schema of an instant, `{"type": "string", "format": "date-time"}`, for
/// `#[schemars(with = "crate::wire::WireTime")]`: schemars 1.2.3 has no schema for jiff 1.x.
/// The same schema as core's `oxleaf::time::WireTime`.
pub(crate) struct WireTime;

impl schemars::JsonSchema for WireTime {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "DateTime".into()
    }

    fn schema_id() -> Cow<'static, str> {
        "oxleaf_commerce_pricing::wire::WireTime".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "format": "date-time"
        })
    }
}

/// The schema of an exact decimal as a string (`"2160.984"`), the wire form of
/// `rust_decimal::Decimal`.
pub(crate) struct WireDecimal;

impl schemars::JsonSchema for WireDecimal {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        "Decimal".into()
    }

    fn schema_id() -> Cow<'static, str> {
        "oxleaf_commerce_pricing::wire::WireDecimal".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": "^-?[0-9]+(\\.[0-9]+)?$",
            "description": "An exact decimal, such as \"2160.984\"."
        })
    }
}

/// Writes an instant in core Oxleaf's wire form, for `#[serde(serialize_with = ...)]`: no
/// fraction for a whole second, otherwise exactly three fraction digits
/// (`2026-12-08T00:00:00.120Z`). jiff's default form drops trailing zeros (`.12Z`).
/// The same form as core's `oxleaf::time::serialize`.
pub(crate) fn serialize_time<S: serde::Serializer>(
    at: &jiff::Timestamp,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    if at.subsec_nanosecond() == 0 {
        serializer.collect_str(&format_args!("{at:.0}"))
    } else {
        serializer.collect_str(&format_args!("{at:.3}"))
    }
}
