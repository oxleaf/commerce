//! The JSON form of a time, as core writes and reads it (core `architecture.md`, Time; spec
//! `catalog.md` 9.2): an RFC 3339 string in UTC with the `Z` suffix, without a fraction for a whole
//! second and with exactly three fraction digits otherwise. Any RFC 3339 offset reads, as UTC.
//!
//! Core keeps its own helpers (`oxleaf::time`) crate-private, so these repeat them for the views
//! and inputs of commerce: `#[serde(serialize_with = "crate::ops::time::serialize")]` and the
//! like. The schema stays [`WireTime`](super::input::WireTime).

use laravel::time::Timestamp;
use serde::{Deserialize, Deserializer, Serializer};

use super::input::Change;

/// The JSON form of a time: `2026-12-01T12:00:00Z`, `2026-12-01T12:00:00.120Z`.
///
/// Jiff's own form drops trailing fraction zeros (`.12Z`), so the precision is set here.
pub(crate) fn wire(at: Timestamp) -> String {
    if at.subsec_nanosecond() == 0 {
        format!("{at:.0}")
    } else {
        format!("{at:.3}")
    }
}

/// A time read from its JSON form, with any offset, as UTC.
///
/// # Errors
///
/// The message of a value that is not such a time.
pub(crate) fn parse(text: &str) -> Result<Timestamp, String> {
    // Jiff's parser reads ISO 8601 and RFC 9557 as well (no seconds, an hour-only offset, a
    // space, a bracketed time zone, the basic format), so the shape is checked first.
    if !is_rfc_3339(text) {
        return Err(format!("not an RFC 3339 time: {text:?}"));
    }
    text.parse::<Timestamp>()
        .map_err(|_| format!("not an RFC 3339 time: {text:?}"))
}

/// `#[serde(serialize_with = "crate::ops::time::serialize")]`: a time in its JSON form.
pub(crate) fn serialize<S: Serializer>(at: &Timestamp, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&wire(*at))
}

/// `#[serde(serialize_with = "crate::ops::time::serialize_option")]`: an optional time in its JSON
/// form or `null`.
#[allow(
    clippy::ref_option,
    reason = "the signature serde's `serialize_with` attribute calls"
)]
pub(crate) fn serialize_option<S: Serializer>(
    at: &Option<Timestamp>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match at {
        Some(at) => serialize(at, serializer),
        None => serializer.serialize_none(),
    }
}

/// `#[serde(deserialize_with = "crate::ops::time::deserialize")]`: a time in its JSON form.
///
/// # Errors
///
/// A value that is no RFC 3339 time, which core's decoder reports with the code `format`.
pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Timestamp, D::Error> {
    let text = String::deserialize(deserializer)?;
    parse(&text).map_err(serde::de::Error::custom)
}

/// `#[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]`: an optional time
/// in its JSON form.
///
/// # Errors
///
/// A value that is no RFC 3339 time, which core's decoder reports with the code `format`.
pub(crate) fn deserialize_option<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Timestamp>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .map(|text| parse(&text).map_err(serde::de::Error::custom))
        .transpose()
}

/// `#[serde(default, deserialize_with = "crate::ops::time::deserialize_change")]`: a [`Change`] of
/// a time in its JSON form; `null` clears it.
///
/// # Errors
///
/// As [`deserialize_option`].
pub(crate) fn deserialize_change<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Change<Timestamp>, D::Error> {
    deserialize_option(deserializer).map(Change::Set)
}

/// Whether `text` has the shape of RFC 3339's `date-time` that core and the framework's `datetime`
/// validation rule accept: `YYYY-MM-DD`, `T`, `HH:MM:SS` without a leap second, an optional
/// fraction of one to nine digits, then `Z` or `+HH:MM`/`-HH:MM`, with `T` and `Z` in either case.
/// Jiff checks the calendar date and the range of a `Timestamp`.
fn is_rfc_3339(text: &str) -> bool {
    let bytes = text.as_bytes();
    let is = |at: usize, allowed: &[u8]| bytes.get(at).is_some_and(|byte| allowed.contains(byte));
    let below = |at: usize, limit: u8| match (bytes.get(at), bytes.get(at + 1)) {
        (Some(tens @ b'0'..=b'9'), Some(ones @ b'0'..=b'9')) => {
            (tens - b'0') * 10 + (ones - b'0') < limit
        }
        _ => false,
    };

    let date_and_time = [0, 2, 5, 8].into_iter().all(|at| below(at, 100))
        && is(4, b"-")
        && is(7, b"-")
        && is(10, b"Tt")
        && below(11, 24)
        && is(13, b":")
        && below(14, 60)
        && is(16, b":")
        && below(17, 60);
    if !date_and_time {
        return false;
    }
    let mut at = 19;
    if is(at, b".") {
        let fraction = bytes[at + 1..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if !(1..=9).contains(&fraction) {
            return false;
        }
        at += 1 + fraction;
    }
    match bytes.get(at) {
        Some(b'Z' | b'z') => at + 1 == bytes.len(),
        Some(b'+' | b'-') => {
            at + 6 == bytes.len() && below(at + 1, 24) && is(at + 3, b":") && below(at + 4, 60)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    use super::*;

    fn at(text: &str) -> Timestamp {
        text.parse().expect("a time")
    }

    #[derive(Debug, Serialize, Deserialize)]
    struct Times {
        #[serde(serialize_with = "serialize")]
        at: Timestamp,
        #[serde(
            default,
            serialize_with = "serialize_option",
            deserialize_with = "deserialize_option"
        )]
        until: Option<Timestamp>,
    }

    #[test]
    fn a_time_has_no_fraction_or_exactly_three_digits() {
        assert_eq!(wire(at("2026-12-01T12:00:00Z")), "2026-12-01T12:00:00Z");
        assert_eq!(
            wire(at("2026-12-01T12:00:00.12Z")),
            "2026-12-01T12:00:00.120Z"
        );
        assert_eq!(
            wire(at("2026-12-01T12:00:00.123Z")),
            "2026-12-01T12:00:00.123Z"
        );
    }

    #[test]
    fn a_view_writes_a_tenth_of_a_second_with_three_digits() {
        let times = Times {
            at: at("2026-12-08T09:30:00.12Z"),
            until: Some(at("2026-12-08T10:00:00Z")),
        };

        assert_eq!(
            serde_json::to_value(&times).expect("serializes"),
            json!({ "at": "2026-12-08T09:30:00.120Z", "until": "2026-12-08T10:00:00Z" })
        );
    }

    #[test]
    fn any_offset_reads_as_utc() {
        assert_eq!(
            parse("2026-12-01T13:00:00+01:00"),
            Ok(at("2026-12-01T12:00:00Z"))
        );
        assert_eq!(
            parse("2026-12-01T12:00:00.5z"),
            Ok(at("2026-12-01T12:00:00.500Z"))
        );
    }

    #[test]
    fn a_time_outside_rfc_3339_is_refused() {
        for text in [
            "",
            "2026-12-01",
            "2026-12-01T12:00:00",
            "2026-12-01T12:00Z",
            "2026-12-01T12:00:00+01",
            "2026-12-01T12:00:00+01:00[Europe/Amsterdam]",
            "2026-12-01 12:00:00Z",
            "2026-12-31T23:59:60Z",
            "2026-12-01T12:00:00.1234567891Z",
            "2026-13-01T12:00:00Z",
        ] {
            assert!(parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn an_input_reads_only_rfc_3339() {
        let until = |value| {
            serde_json::from_value::<Times>(json!({ "at": "2026-12-08T09:30:00Z", "until": value }))
                .map(|times| times.until)
        };

        assert_eq!(
            until(json!("2026-12-08T10:00:00.120Z")).ok(),
            Some(Some(at("2026-12-08T10:00:00.12Z")))
        );
        assert_eq!(until(json!(null)).ok(), Some(None));
        assert!(until(json!("2026-12-08 10:00:00Z")).is_err());
    }
}
