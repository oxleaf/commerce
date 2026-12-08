//! AC-MONEY-01 to AC-MONEY-13 of `docs/commerce/spec/catalog.md` section 3.

use std::str::FromStr;

use oxleaf_money::{Currency, Decimal, Exact, Money, MoneyError, Rate, RoundingRule};

fn currency(code: &str) -> Currency {
    Currency::from_code(code).unwrap()
}

fn exact(minor: &str, code: &str) -> Exact {
    Exact::new(Decimal::from_str(minor).unwrap(), currency(code))
}

#[test]
fn ac_money_01_currencies_carry_their_iso_exponent() {
    assert_eq!(currency("EUR").exponent(), 2);
    assert_eq!(currency("JPY").exponent(), 0);
    assert_eq!(currency("KWD").exponent(), 3);
}

#[test]
fn ac_money_02_lower_case_unknown_and_empty_codes_are_rejected() {
    for code in ["eur", "XYZ", ""] {
        assert_eq!(
            Currency::from_code(code),
            Err(MoneyError::UnknownCurrency(code.to_owned()))
        );
    }
}

#[test]
fn ac_money_03_amounts_of_one_currency_add_up() {
    let sum = Money::new(1995, currency("EUR")).checked_add(Money::new(500, currency("EUR")));
    assert_eq!(sum, Ok(Money::new(2495, currency("EUR"))));
}

#[test]
fn ac_money_04_amounts_of_two_currencies_do_not_add_up() {
    let sum = Money::new(1995, currency("EUR")).checked_add(Money::new(1995, currency("USD")));
    assert_eq!(sum, Err(MoneyError::CurrencyMismatch));
}

#[test]
fn ac_money_05_overflow_is_an_error() {
    assert_eq!(
        Money::new(i64::MAX, currency("EUR")).checked_mul(2),
        Err(MoneyError::Overflow)
    );
}

#[test]
fn ac_money_06_minor_rounds_half_away_from_zero() {
    let round = |minor| {
        exact(minor, "EUR")
            .round(RoundingRule::Minor)
            .unwrap()
            .minor
    };
    assert_eq!(round("1762.5"), 1763);
    assert_eq!(round("1762.4999"), 1762);
    assert_eq!(round("-0.5"), -1);
}

#[test]
fn ac_money_07_increment_rounds_to_the_nearest_step() {
    let rounded = exact("1866.123", "CHF").round(RoundingRule::Increment { step: 5 });
    assert_eq!(rounded, Ok(Money::new(1865, currency("CHF"))));
}

#[test]
fn ac_money_08_ending_rounds_up_to_the_next_ending() {
    let rule = RoundingRule::Ending {
        modulus: 100,
        remainder: 99,
    };
    let round = |minor| exact(minor, "USD").round(rule).unwrap().minor;
    assert_eq!(round("1895.6"), 1899);
    assert_eq!(round("2160.984"), 2199);
    assert_eq!(round("2199"), 2199);
}

#[test]
fn ac_money_09_invalid_rules_are_rejected() {
    for rule in [
        RoundingRule::Increment { step: 0 },
        RoundingRule::Ending {
            modulus: 100,
            remainder: 100,
        },
    ] {
        assert_eq!(
            exact("1995", "EUR").round(rule),
            Err(MoneyError::InvalidRule)
        );
    }
}

#[test]
fn ac_money_10_money_has_its_wire_form() {
    let money = Money::new(1995, currency("EUR"));
    let json = serde_json::to_string(&money).unwrap();
    assert_eq!(json, r#"{"amount":1995,"currency":"EUR"}"#);
    assert_eq!(serde_json::from_str::<Money>(&json).unwrap(), money);
}

fn rate(value: &str) -> Rate {
    Rate::from_str(value).unwrap()
}

#[test]
fn ac_money_11_conversion_keeps_every_digit_until_rounding() {
    let usd = Money::new(1995, currency("EUR")).convert(rate("1.0832"), currency("USD"));
    assert_eq!(usd, Ok(exact("2160.984", "USD")));
}

#[test]
fn ac_money_12_conversion_shifts_between_exponents() {
    let jpy = Money::new(1995, currency("EUR")).convert(rate("161.25"), currency("JPY"));
    assert_eq!(jpy, Ok(exact("3216.9375", "JPY")));
    let eur = Money::new(1000, currency("JPY")).convert(rate("0.0062"), currency("EUR"));
    assert_eq!(eur, Ok(exact("620", "EUR")));
}

#[test]
fn ac_money_13_a_rate_of_zero_or_below_is_rejected() {
    for value in ["0", "-1.08"] {
        let converted = Money::new(1995, currency("EUR")).convert(rate(value), currency("USD"));
        assert_eq!(converted, Err(MoneyError::InvalidRate));
    }
}
