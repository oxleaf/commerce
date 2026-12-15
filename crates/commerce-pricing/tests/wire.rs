//! The wire forms of the explanation.

mod common;

use common::*;
use oxleaf_commerce_pricing::{NoPrice, Quantity, RateLookup, ResolvedPrice, resolve_price};
use serde_json::json;

#[test]
fn a_derived_price_serializes_with_the_members_of_the_explanation() {
    let price = resolve_price(
        &query(HO_RED, 1, "USD", ACME_CUSTOMER),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(
        serde_json::to_value(&price).unwrap(),
        json!({
            "unit_price": { "amount": 2199, "currency": "USD" },
            "prices_include_tax": true,
            "price_list": {
                "id": "00000000-0000-0000-0000-000000000030",
                "handle": "retail",
                "kind": "default"
            },
            "tier": { "min_quantity": 1 },
            "source": "derived",
            "derivation": {
                "base_amount": { "amount": 1995, "currency": "EUR" },
                "rate": "1.0832",
                "rate_source": "provider:ecb",
                "rate_observed_at": "2026-12-08T00:00:00Z",
                "stale": true,
                "margin": null,
                "exact": "2160.984",
                "rounding": { "kind": "ending", "modulus": 100, "remainder": 99 }
            },
            "sellable": true,
            "skipped": [
                { "handle": "acme", "kind": "company", "reason": "currency_not_offered" },
                { "handle": "dealers", "kind": "group", "reason": "currency_not_offered" }
            ]
        })
    );
    let back: ResolvedPrice =
        serde_json::from_value(serde_json::to_value(&price).unwrap()).unwrap();
    assert_eq!(back, price);
}

#[test]
fn a_stored_price_has_a_null_derivation() {
    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ACME_CUSTOMER),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    let value = serde_json::to_value(&price).unwrap();

    assert_eq!(value["source"], "stored");
    assert_eq!(value["derivation"], serde_json::Value::Null);
    assert_eq!(value["skipped"], json!([]));
}

#[test]
fn no_price_serializes_its_skipped_lists() {
    let no_price = NoPrice { skipped: vec![] };

    assert_eq!(
        serde_json::to_value(&no_price).unwrap(),
        json!({ "skipped": [] })
    );
}

#[test]
fn the_schema_of_the_explanation_names_times_and_ids() {
    let schema = serde_json::to_value(schemars::schema_for!(ResolvedPrice)).unwrap();
    let text = schema.to_string();

    assert!(text.contains(r#""format":"date-time""#));
    assert!(text.contains(r#""format":"uuid""#));
    assert!(text.contains("unit_price"));
    assert!(text.contains("rate_observed_at"));
}

#[test]
fn a_sub_second_observation_is_written_with_three_fraction_digits() {
    let rates = rate_set(vec![provider_rate(
        "EUR",
        "USD",
        "1.0832",
        "2026-12-14T00:00:00.12Z",
    )]);

    let effective = rates
        .effective_rate(currency("EUR"), currency("USD"), at(AT))
        .unwrap();
    let price = resolve_price(&query(HO_RED, 1, "USD", ANONYMOUS), &catalog(), &rates).unwrap();

    assert_eq!(
        serde_json::to_value(&effective).unwrap()["observed_at"],
        "2026-12-14T00:00:00.120Z"
    );
    assert_eq!(
        serde_json::to_value(&price).unwrap()["derivation"]["rate_observed_at"],
        "2026-12-14T00:00:00.120Z"
    );
    let back: ResolvedPrice =
        serde_json::from_value(serde_json::to_value(&price).unwrap()).unwrap();
    assert_eq!(back, price);
}

#[test]
fn the_exact_amount_is_read_only_from_a_string() {
    let price = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();
    let mut value = serde_json::to_value(&price).unwrap();
    value["derivation"]["exact"] = json!(2160.984);

    assert!(serde_json::from_value::<ResolvedPrice>(value).is_err());
}

#[test]
fn a_quantity_below_1_is_an_integer_out_of_range() {
    for value in [0, -3] {
        let error = serde_json::from_value::<Quantity>(json!(value)).expect_err("below 1");

        assert_eq!(
            error.to_string(),
            format!("invalid value: integer `{value}`, expected an integer of at least 1")
        );
    }
    assert_eq!(
        serde_json::from_value::<Quantity>(json!(1)).ok(),
        Some(Quantity::ONE)
    );
}
