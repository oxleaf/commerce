//! The tax calculation: the net, tax and gross of lines and shipping for a destination,
//! on the tax fixture's rates.

mod common;

use common::{tax_input, tax_line, tax_table, to};
use oxleaf_commerce_pricing::{
    Buyer, RatePeriod, RateRole, ShippingInput, TaxError, TaxLine, TaxResult, TaxTable, TaxZone,
    ZoneRate, calculate_tax,
};
use serde_json::{Value, json};

fn calculate(input: &oxleaf_commerce_pricing::TaxInput) -> TaxResult {
    calculate_tax(input, &tax_table()).expect("a tax result")
}

fn amounts(line: &TaxLine) -> (i64, i64, i64) {
    (line.net, line.tax, line.gross)
}

fn totals(result: &TaxResult) -> (i64, i64, i64) {
    (result.net, result.tax, result.gross)
}

fn json_of(line: &TaxLine) -> Value {
    serde_json::to_value(line).expect("a line as JSON")
}

#[test]
fn ac_tax_01_a_price_including_tax_is_kept_in_the_origin_country() {
    let result = calculate(&tax_input(to("NL"), vec![tax_line("standard", 2495, true)]));

    assert_eq!(amounts(&result.lines[0]), (2062, 433, 2495));
    assert_eq!(totals(&result), (2062, 433, 2495));
}

#[test]
fn ac_tax_02_another_country_taxes_the_net_at_its_own_rate() {
    let result = calculate(&tax_input(to("DE"), vec![tax_line("standard", 2495, true)]));

    let line = &result.lines[0];
    assert_eq!(amounts(line), (2062, 392, 2454));
    assert_eq!(json_of(line)["rate"], json!("19"));
    assert_eq!(json_of(line)["origin_rate"], json!("21"));
}

#[test]
fn ac_tax_03_a_price_excluding_tax_is_the_net() {
    let result = calculate(&tax_input(to("BE"), vec![tax_line("reduced", 1000, false)]));

    let line = &result.lines[0];
    assert_eq!(amounts(line), (1000, 60, 1060));
    assert_eq!(json_of(line).get("origin_rate"), Some(&Value::Null));
}

#[test]
fn ac_tax_04_a_verified_business_in_another_eu_state_pays_no_tax() {
    let mut input = tax_input(to("DE"), vec![tax_line("standard", 2495, true)]);
    input.buyer = Buyer::Business {
        vat_number_verified: true,
    };

    let result = calculate(&input);

    assert!(result.reverse_charge);
    assert_eq!(amounts(&result.lines[0]), (2062, 0, 2062));
}

#[test]
fn ac_tax_05_a_verified_business_in_the_origin_country_pays_tax() {
    let mut input = tax_input(to("NL"), vec![tax_line("standard", 2495, true)]);
    input.buyer = Buyer::Business {
        vat_number_verified: true,
    };

    let result = calculate(&input);

    assert!(!result.reverse_charge);
    assert_eq!((result.lines[0].tax, result.lines[0].gross), (433, 2495));
}

#[test]
fn ac_tax_06_an_unverified_vat_number_counts_as_none() {
    let mut input = tax_input(to("DE"), vec![tax_line("standard", 2495, true)]);
    input.buyer = Buyer::Business {
        vat_number_verified: false,
    };

    let result = calculate(&input);

    assert!(!result.reverse_charge);
    assert_eq!((result.lines[0].tax, result.lines[0].gross), (392, 2454));
}

#[test]
fn ac_tax_07_a_zero_rate_zone_taxes_nothing_and_no_zone_fails() {
    let lines = || vec![tax_line("standard", 2495, true)];

    let us = calculate(&tax_input(to("US"), lines()));
    let fr = calculate_tax(&tax_input(to("FR"), lines()), &tax_table());

    assert_eq!(amounts(&us.lines[0]), (2062, 0, 2062));
    assert_eq!(
        fr,
        Err(TaxError::NoTaxRate {
            country: "FR".parse().unwrap(),
            region: None,
            category: "standard".to_string(),
            role: RateRole::Destination,
        })
    );
}

#[test]
fn ac_tax_08_a_line_of_several_units_rounds_its_whole_amount_once() {
    let result = calculate(&tax_input(to("DE"), vec![tax_line("standard", 7485, true)]));

    assert_eq!(amounts(&result.lines[0]), (6186, 1175, 7361));
}

/// A standard line of 2495 and a reduced line of 1000, both including tax, and shipping of
/// 495 including tax.
fn mixed_cart(destination: &str) -> oxleaf_commerce_pricing::TaxInput {
    let mut input = tax_input(
        to(destination),
        vec![
            tax_line("standard", 2495, true),
            tax_line("reduced", 1000, true),
        ],
    );
    input.shipping = Some(ShippingInput {
        amount: 495,
        includes_tax: true,
    });
    input
}

#[test]
fn ac_tax_09_shipping_is_split_over_the_categories_by_their_net() {
    let result = calculate(&mixed_cart("NL"));

    let line_amounts: Vec<(i64, i64)> = result.lines.iter().map(|l| (l.net, l.tax)).collect();
    assert_eq!(line_amounts, vec![(2062, 433), (917, 83)]);
    let parts: Vec<(&str, i64, i64, i64)> = result
        .shipping
        .parts
        .iter()
        .map(|p| (p.category.as_str(), p.amount, p.net, p.tax))
        .collect();
    assert_eq!(
        parts,
        vec![("standard", 343, 283, 60), ("reduced", 152, 139, 13)]
    );
    let shipping = &result.shipping;
    assert_eq!((shipping.net, shipping.tax, shipping.gross), (422, 73, 495));
    assert_eq!(totals(&result), (3401, 589, 3990));
}

#[test]
fn ac_tax_10_taxes_sum_per_zone_category_and_rate() {
    let result = calculate(&mixed_cart("DE"));

    let line_taxes: Vec<i64> = result.lines.iter().map(|l| l.tax).collect();
    assert_eq!(line_taxes, vec![392, 64]);
    let part_taxes: Vec<i64> = result.shipping.parts.iter().map(|p| p.tax).collect();
    assert_eq!(part_taxes, vec![54, 10]);
    assert_eq!(
        serde_json::to_value(&result.taxes).unwrap(),
        json!([
            { "zone": "de", "category": "standard", "rate": "19", "net": 2345, "tax": 446 },
            { "zone": "de", "category": "reduced", "rate": "7", "net": 1056, "tax": 74 },
        ])
    );
    assert_eq!(totals(&result), (3401, 520, 3921));
}

#[test]
fn ac_tax_11_lines_without_net_put_all_shipping_in_standard() {
    let mut input = tax_input(to("NL"), vec![tax_line("standard", 0, true)]);
    input.shipping = Some(ShippingInput {
        amount: 495,
        includes_tax: true,
    });

    let result = calculate(&input);

    let parts: Vec<(&str, i64, i64)> = result
        .shipping
        .parts
        .iter()
        .map(|p| (p.category.as_str(), p.net, p.tax))
        .collect();
    assert_eq!(parts, vec![("standard", 409, 86)]);
}

#[test]
fn ac_tax_12_a_price_including_tax_needs_an_origin() {
    let mut including = tax_input(to("NL"), vec![tax_line("standard", 2495, true)]);
    including.origin = None;
    let mut excluding = tax_input(to("NL"), vec![tax_line("standard", 2495, false)]);
    excluding.origin = None;

    assert_eq!(
        calculate_tax(&including, &tax_table()),
        Err(TaxError::NoTaxOrigin)
    );
    assert!(calculate_tax(&excluding, &tax_table()).is_ok());
}

#[test]
fn a_shipping_remainder_tied_between_categories_goes_to_the_one_declared_first() {
    // The reduced line comes first, but `standard` is declared first: of the 101 units the
    // split leaves one over with equal remainders, and it falls to `standard`.
    let mut input = tax_input(
        to("NL"),
        vec![
            tax_line("reduced", 1000, false),
            tax_line("standard", 1000, false),
        ],
    );
    input.shipping = Some(ShippingInput {
        amount: 101,
        includes_tax: false,
    });

    let result = calculate(&input);

    let parts: Vec<(&str, i64)> = result
        .shipping
        .parts
        .iter()
        .map(|p| (p.category.as_str(), p.amount))
        .collect();
    assert_eq!(parts, vec![("standard", 51), ("reduced", 50)]);
}

#[test]
fn no_shipping_gives_zero_shipping_without_parts() {
    let result = calculate(&tax_input(to("NL"), vec![tax_line("standard", 2495, true)]));

    assert_eq!(
        serde_json::to_value(&result.shipping).unwrap(),
        json!({ "net": 0, "tax": 0, "gross": 0, "parts": [] })
    );
}

#[test]
fn a_category_that_is_not_configured_has_no_rate() {
    let input = tax_input(to("DE"), vec![tax_line("luxury", 1000, false)]);

    assert_eq!(
        calculate_tax(&input, &tax_table()),
        Err(TaxError::NoTaxRate {
            country: "DE".parse().unwrap(),
            region: None,
            category: "luxury".to_string(),
            role: RateRole::Destination,
        })
    );
}

#[test]
fn a_missing_origin_rate_names_the_origin() {
    // DE has a `zero` rate, the origin NL has none.
    let table = TaxTable::new([TaxZone {
        handle: "de".to_string(),
        members: vec![to("DE")],
        rates: vec![ZoneRate {
            category: "zero".to_string(),
            rate: "0".parse().unwrap(),
            period: RatePeriod::OPEN,
        }],
    }]);
    let input = tax_input(to("DE"), vec![tax_line("zero", 1000, true)]);

    assert_eq!(
        calculate_tax(&input, &table),
        Err(TaxError::NoTaxRate {
            country: "NL".parse().unwrap(),
            region: None,
            category: "zero".to_string(),
            role: RateRole::Origin,
        })
    );
}

#[test]
fn a_shipping_split_whose_shares_leave_the_range_of_i128_overflows() {
    // Six categories with nets that total 1: each share of the shipping is the shipping times
    // a net, so three of them together leave the range of i128.
    let categories = ["a", "b", "c", "d", "e", "f"];
    let table = TaxTable::new([TaxZone {
        handle: "export".to_string(),
        members: vec![to("US")],
        rates: categories
            .iter()
            .map(|category| ZoneRate {
                category: (*category).to_string(),
                rate: "0".parse().unwrap(),
                period: RatePeriod::OPEN,
            })
            .collect(),
    }]);
    let nets = [
        i64::MAX,
        i64::MAX,
        i64::MAX,
        -i64::MAX,
        -i64::MAX,
        1 - i64::MAX,
    ];
    let mut input = tax_input(
        to("US"),
        categories
            .iter()
            .zip(nets)
            .map(|(category, net)| tax_line(category, net, false))
            .collect(),
    );
    input.categories = categories
        .iter()
        .map(|category| (*category).to_string())
        .collect();
    input.shipping = Some(ShippingInput {
        amount: i64::MAX,
        includes_tax: false,
    });

    assert_eq!(calculate_tax(&input, &table), Err(TaxError::Overflow));
}

#[test]
fn an_amount_that_leaves_the_range_of_i64_overflows() {
    let input = tax_input(
        to("DE"),
        vec![
            tax_line("standard", i64::MAX, false),
            tax_line("standard", 1, false),
        ],
    );

    assert_eq!(calculate_tax(&input, &tax_table()), Err(TaxError::Overflow));
}

#[test]
fn the_result_serializes_to_its_wire_form() {
    let result = calculate(&tax_input(to("DE"), vec![tax_line("standard", 2495, true)]));

    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        json!({
            "currency": "EUR",
            "reverse_charge": false,
            "lines": [
                { "key": "standard", "category": "standard", "zone": "de", "rate": "19",
                  "origin_rate": "21", "net": 2062, "tax": 392, "gross": 2454 }
            ],
            "shipping": { "net": 0, "tax": 0, "gross": 0, "parts": [] },
            "taxes": [ { "zone": "de", "category": "standard", "rate": "19", "net": 2062, "tax": 392 } ],
            "net": 2062, "tax": 392, "gross": 2454
        })
    );
}
