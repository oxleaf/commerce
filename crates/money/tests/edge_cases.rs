//! Overflow boundaries of `docs/commerce/spec/catalog.md` section 3 rule 1: an error,
//! never a wrap, a saturation or a panic.

use std::str::FromStr;

use oxleaf_money::{Currency, Decimal, Exact, Money, MoneyError, Rate, RoundingRule};

fn currency(code: &str) -> Currency {
    Currency::from_code(code).unwrap()
}

#[test]
fn a_conversion_beyond_the_range_of_a_decimal_is_overflow() {
    let huge = Money::new(i64::MAX, currency("EUR"));

    let result = huge.convert(
        Rate::new(Decimal::from_str("100000000000000000000").unwrap()),
        currency("USD"),
    );

    assert_eq!(result, Err(MoneyError::Overflow));
}

#[test]
fn scaling_beyond_the_range_of_a_decimal_is_overflow() {
    let exact = Exact::new(Decimal::MAX, currency("EUR"));

    let result = exact.scaled(Rate::new(Decimal::from(2)));

    assert_eq!(result, Err(MoneyError::Overflow));
}

#[test]
fn rounding_beyond_the_range_of_money_is_overflow_for_every_rule() {
    let exact = Exact::new(Decimal::MAX, currency("EUR"));

    for rule in [
        RoundingRule::Minor,
        RoundingRule::Increment { step: 2 },
        RoundingRule::Ending {
            modulus: 100,
            remainder: 99,
        },
    ] {
        assert_eq!(exact.round(rule), Err(MoneyError::Overflow), "{rule:?}");
    }
}

#[test]
fn rounding_just_past_the_largest_amount_is_overflow() {
    // i64::MAX ends in 07, so rounding up to an ending of 99 leaves the range.
    let exact = Exact::new(Decimal::from(i64::MAX), currency("EUR"));

    assert_eq!(
        exact.round(RoundingRule::Minor),
        Ok(Money::new(i64::MAX, currency("EUR")))
    );
    assert_eq!(
        exact.round(RoundingRule::Ending {
            modulus: 100,
            remainder: 99
        }),
        Err(MoneyError::Overflow)
    );
}

#[test]
fn increment_rounding_decides_on_the_exact_remainder_not_a_rounded_quotient() {
    // 2.4999999999999999999999999999 / 5 rounds to 0.5 in 28 digits; the amount itself
    // lies below the midpoint 2.5 and rounds to 0.
    let just_below = Decimal::from_str("2.4999999999999999999999999999").unwrap();

    for (minor, expected) in [
        (just_below, 0),
        (-just_below, 0),
        (Decimal::from_str("2.5").unwrap(), 5),
        (Decimal::from_str("-2.5").unwrap(), -5),
        (Decimal::from_str("7.4").unwrap(), 5),
        (Decimal::from_str("-7.6").unwrap(), -10),
    ] {
        assert_eq!(
            Exact::new(minor, currency("CHF")).round(RoundingRule::Increment { step: 5 }),
            Ok(Money::new(expected, currency("CHF"))),
            "{minor}"
        );
    }
}

#[test]
fn a_rate_reads_its_decimal_string_exactly() {
    let rate: Rate = serde_json::from_value(serde_json::json!("-1.0832")).unwrap();

    assert_eq!(rate, Rate::from_str("-1.0832").unwrap());
    assert_eq!(serde_json::to_value(rate).unwrap(), "-1.0832");
}

#[test]
fn a_rate_with_more_digits_than_a_decimal_holds_is_refused_not_rounded() {
    let over_precise = "1.00000000000000000000000000001";

    let read = serde_json::from_value::<Rate>(serde_json::json!(over_precise));

    assert!(read.is_err(), "{read:?}");
}

#[test]
fn a_rate_outside_the_plain_decimal_form_is_refused() {
    for text in [
        "1e-2", "1E2", "+1.5", "1_000", ".5", "5.", "", "-", "1.2.3", " 1",
    ] {
        let read = serde_json::from_value::<Rate>(serde_json::json!(text));

        assert!(read.is_err(), "{text:?}: {read:?}");
    }
}
