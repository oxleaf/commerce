//! Read an exact decimal amount from an admin form.

use oxleaf_money::Currency;

pub(super) fn minor_units(text: &str, currency: Currency) -> Option<i64> {
    let text = text.trim();
    let (whole, fraction) = match text.split_once(['.', ',']) {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (text, ""),
    };
    let scale = usize::from(currency.exponent());
    if fraction.len() > scale {
        return None;
    }
    let mut minor = whole_number(whole)?;
    for digit in fraction.bytes() {
        minor = append_digit(minor, digit)?;
    }
    minor.checked_mul(10_i64.pow(u32::try_from(scale - fraction.len()).ok()?))
}

pub(super) fn whole_number(text: &str) -> Option<i64> {
    if text.is_empty() {
        return None;
    }
    text.bytes().try_fold(0, append_digit)
}

fn append_digit(value: i64, digit: u8) -> Option<i64> {
    if !digit.is_ascii_digit() {
        return None;
    }
    value.checked_mul(10)?.checked_add(i64::from(digit - b'0'))
}
