//! The acceptance tests of price lists and prices, on the `catalog` fixture.

use std::time::Duration;

use laravel::db::{self, col};
use oxleaf::action::ErrorKind;
use oxleaf::testing::TestApp;
use oxleaf_commerce_pricing::PriceListId;
use serde_json::{Value, json};

use super::fixture::{self, dispatch};
use crate::Market;
use crate::access::ListScope;
use crate::models::Price;
use crate::ops::decode::decode;
use crate::prices::lists::{CreatePriceList, DeletePriceList, UpdatePriceList};
use crate::prices::reads::{PriceListGet, PriceListList, PriceListPrices};
use crate::prices::set_prices::SetPrices;

fn json_of(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("serializes")
}

fn problems(error: &oxleaf::Error) -> Value {
    assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
    error.to_json()["error"]["problems"].clone()
}

fn one_problem(path: &str, key: &str) -> Value {
    json!([{ "path": path, "key": key, "args": {}, "tier": "save" }])
}

/// The input of a default list `retail` for the market `eu` in EUR, with `changes` merged in.
fn retail_with(changes: Value) -> Value {
    let mut input = json!({
        "handle": "retail",
        "name": "Retail",
        "kind": "default",
        "base_currency": "EUR",
        "prices_include_tax": true,
        "markets": ["eu"],
    });
    let Value::Object(changes) = changes else {
        panic!("the changes are an object");
    };
    for (key, value) in changes {
        input[key] = value;
    }
    input
}

#[laravel::test]
async fn a_created_list_is_stored_with_its_markets_and_currencies_at_version_1() {
    let app = fixture::catalog().await;

    let created = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({
            "currencies": {
                "USD": { "mode": "derived", "rounding": { "kind": "ending", "modulus": 100, "remainder": 99 } },
                "GBP": { "mode": "derived_margin", "margin": "0.050" },
            },
        }))
    )
    .expect("created");

    assert!(created.changed);
    let target = created.audit.target.expect("a target");
    assert_eq!(target.kind.as_str(), "commerce.price_list");
    assert_eq!(target.label, "retail");
    let got = json_of(&created.output);
    assert_eq!(got["kind"], "default");
    assert_eq!(got["customer_group"], Value::Null);
    assert_eq!(got["base_currency"], "EUR");
    assert_eq!(got["prices_include_tax"], true);
    assert_eq!(got["priority"], 0);
    assert_eq!(got["status"], "active");
    assert_eq!(got["markets"], json!(["eu"]));
    assert_eq!(
        got["currencies"],
        json!({
            "GBP": { "mode": "derived_margin", "margin": "0.05", "rounding": { "kind": "minor" } },
            "USD": { "mode": "derived", "margin": null, "rounding": { "kind": "ending", "modulus": 100, "remainder": 99 } },
        })
    );
    assert_eq!(got["version"], 1);
}

#[laravel::test]
async fn a_created_list_keeps_the_priority_and_status_it_is_given() {
    let app = fixture::catalog().await;

    let created = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({ "priority": 5, "status": "inactive" }))
    )
    .expect("created");

    let read: PriceListGet = decode(json!({ "price_list": created.output.id })).expect("decodes");
    let stored = json_of(&app.scope(async || read.run().await).await.expect("found"));
    assert_eq!(stored["priority"], 5);
    assert_eq!(stored["status"], "inactive");
}

#[laravel::test]
async fn ac_plist_04_a_company_list_needs_a_company() {
    let app = fixture::catalog().await;

    let error = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({ "handle": "acme", "name": "Acme", "kind": "company" }))
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("company", "validation.required")
    );
}

#[laravel::test]
async fn ac_plist_01_an_offered_currency_must_be_a_currency_of_the_market() {
    let app = fixture::catalog().await;

    let error = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({ "currencies": { "JPY": { "mode": "derived" } } }))
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("currencies.JPY", "commerce.currency.not_in_market")
    );
}

/// The problems of a `CreatePriceList` with `input` on `app`, which must be refused.
async fn create_refused(app: &TestApp, input: Value) -> Value {
    let error = dispatch!(app, CreatePriceList, input).expect_err("refused");
    problems(&error)
}

#[laravel::test]
async fn a_list_is_for_the_audience_its_kind_names() {
    let app = fixture::catalog().await;
    let (dealers, acme) = fixture::dealers_with_acme(&app).await;
    let missing = "0b7c0000-0000-4000-8000-0000000000ff";

    let group_without_group = create_refused(&app, retail_with(json!({ "kind": "group" }))).await;
    let default_with_both = create_refused(
        &app,
        retail_with(json!({ "customer_group": dealers.id, "company": acme.id })),
    )
    .await;
    let unknown_group = create_refused(
        &app,
        retail_with(json!({ "kind": "group", "customer_group": missing })),
    )
    .await;
    let unknown_company = create_refused(
        &app,
        retail_with(json!({ "kind": "company", "company": missing })),
    )
    .await;
    let group_with_company = create_refused(
        &app,
        retail_with(json!({ "kind": "group", "customer_group": dealers.id, "company": acme.id })),
    )
    .await;

    assert_eq!(
        group_without_group,
        one_problem("customer_group", "validation.required")
    );
    assert_eq!(
        default_with_both,
        json!([
            { "path": "customer_group", "key": "commerce.price_list.not_for_kind", "args": {}, "tier": "save" },
            { "path": "company", "key": "commerce.price_list.not_for_kind", "args": {}, "tier": "save" },
        ])
    );
    assert_eq!(
        unknown_group,
        one_problem("customer_group", "commerce.customer_group.unknown")
    );
    assert_eq!(
        unknown_company,
        one_problem("company", "commerce.company.unknown")
    );
    assert_eq!(
        group_with_company,
        one_problem("company", "commerce.price_list.not_for_kind")
    );
}

#[laravel::test]
async fn group_and_company_lists_are_stored_with_their_audience() {
    let app = fixture::catalog().await;
    let (dealers, acme) = fixture::dealers_with_acme(&app).await;

    let group = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({ "handle": "dealers", "kind": "group", "customer_group": dealers.id }))
    )
    .expect("the group list")
    .output;
    let company = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({ "handle": "acme", "kind": "company", "company": acme.id }))
    )
    .expect("the company list")
    .output;

    assert_eq!(group.customer_group, Some(dealers.id));
    assert_eq!(group.company, None);
    assert_eq!(company.company, Some(acme.id));
    assert_eq!(company.customer_group, None);
}

#[laravel::test]
async fn a_list_needs_a_handle_no_other_list_has_and_a_name() {
    let app = fixture::catalog().await;
    dispatch!(&app, CreatePriceList, retail_with(json!({}))).expect("retail");

    let refused = create_refused(&app, retail_with(json!({ "name": " " }))).await;

    assert_eq!(
        refused,
        json!([
            { "path": "name", "key": "validation.required", "args": {}, "tier": "save" },
            { "path": "handle", "key": "commerce.handle.taken", "args": {}, "tier": "save" },
        ])
    );
}

#[laravel::test]
async fn a_list_names_configured_markets_once() {
    let app = fixture::catalog().await;

    let none = create_refused(&app, retail_with(json!({ "markets": [] }))).await;
    let unknown_and_twice =
        create_refused(&app, retail_with(json!({ "markets": ["eu", "us", "eu"] }))).await;

    assert_eq!(none, one_problem("markets", "validation.required"));
    assert_eq!(
        unknown_and_twice,
        json!([
            { "path": "markets.1", "key": "commerce.market.unknown", "args": {}, "tier": "save" },
            { "path": "markets.2", "key": "validation.duplicate", "args": {}, "tier": "save" },
        ])
    );
}

#[laravel::test]
async fn the_base_currency_is_a_currency_of_the_market_without_a_mode() {
    let app = fixture::catalog().await;

    let base_outside = create_refused(&app, retail_with(json!({ "base_currency": "JPY" }))).await;
    let base_with_mode = create_refused(
        &app,
        retail_with(json!({ "currencies": { "EUR": { "mode": "derived_margin" } } })),
    )
    .await;

    assert_eq!(
        base_outside,
        one_problem("base_currency", "commerce.currency.not_in_market")
    );
    assert_eq!(
        base_with_mode,
        one_problem("currencies.EUR", "commerce.currency.base_has_mode")
    );
}

#[laravel::test]
async fn a_margin_is_from_minus_0_99_to_10_and_only_for_derived_margin() {
    let app = fixture::catalog().await;
    let margin = |mode: &str, margin: Value| {
        retail_with(json!({ "currencies": { "USD": { "mode": mode, "margin": margin } } }))
    };

    let missing = create_refused(&app, margin("derived_margin", Value::Null)).await;
    let above = create_refused(&app, margin("derived_margin", json!("10.01"))).await;
    let below = create_refused(&app, margin("derived_margin", json!("-0.991"))).await;
    let on_derived = create_refused(&app, margin("derived", json!("0.05"))).await;
    let on_fixed = create_refused(&app, margin("fixed", json!("0.05"))).await;
    let highest = dispatch!(&app, CreatePriceList, margin("derived_margin", json!("10")));
    let lowest = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({
            "handle": "lowest",
            "currencies": { "USD": { "mode": "derived_margin", "margin": "-0.99" } },
        }))
    );

    assert_eq!(
        missing,
        one_problem("currencies.USD.margin", "validation.required")
    );
    assert_eq!(
        above,
        one_problem("currencies.USD.margin", "commerce.margin.range")
    );
    assert_eq!(
        below,
        one_problem("currencies.USD.margin", "commerce.margin.range")
    );
    assert_eq!(
        on_derived,
        one_problem("currencies.USD.margin", "commerce.margin.not_allowed")
    );
    assert_eq!(
        on_fixed,
        one_problem("currencies.USD.margin", "commerce.margin.not_allowed")
    );
    assert!(highest.is_ok(), "{highest:?}");
    assert!(lowest.is_ok(), "{lowest:?}");
}

#[laravel::test]
async fn a_rounding_rule_must_be_valid() {
    let app = fixture::catalog().await;

    let refused = create_refused(
        &app,
        retail_with(json!({
            "currencies": { "USD": { "mode": "derived", "rounding": { "kind": "increment", "step": 0 } } },
        })),
    )
    .await;

    assert_eq!(
        refused,
        one_problem("currencies.USD.rounding", "commerce.rounding.invalid")
    );
}

#[laravel::test]
async fn a_list_ends_after_it_starts() {
    let app = fixture::catalog().await;

    let same = create_refused(
        &app,
        retail_with(
            json!({ "starts_at": "2026-12-01T00:00:00Z", "ends_at": "2026-12-01T00:00:00Z" }),
        ),
    )
    .await;
    let after = dispatch!(
        &app,
        CreatePriceList,
        retail_with(
            json!({ "starts_at": "2026-12-01T00:00:00Z", "ends_at": "2026-12-01T00:00:01Z" })
        )
    )
    .expect("stored")
    .output;

    assert_eq!(
        same,
        one_problem("ends_at", "commerce.price_list.ends_before_start")
    );
    assert_eq!(json_of(&after)["starts_at"], "2026-12-01T00:00:00Z");
    assert_eq!(json_of(&after)["ends_at"], "2026-12-01T00:00:01Z");
}

#[laravel::test]
async fn ac_plist_02_a_variant_with_prices_in_a_currency_has_a_tier_from_1() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let error = dispatch!(
        &app,
        SetPrices,
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "EUR", "min_quantity": 10, "amount": 1750 }],
        })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("prices.0.min_quantity", "commerce.price.tier_one_missing")
    );
}

#[laravel::test]
async fn ac_plist_03_a_price_in_a_derived_currency_is_refused() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let error = dispatch!(
        &app,
        SetPrices,
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "USD", "min_quantity": 1, "amount": 2199 }],
        })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("prices.0.currency", "commerce.price.currency_derived")
    );
}

/// The stored price rows of the list `list`, as `(min_quantity, amount)` by variant and currency.
async fn stored_prices(app: &TestApp, list: PriceListId) -> Vec<(String, i64, i64)> {
    let rows: Vec<Price> = app
        .scope(async || {
            db::table("commerce_prices")
                .use_write_connection()
                .filter(col("price_list_id").eq(list.0))
                .order_by(col("currency"))
                .order_by(col("min_quantity"))
                .get()
                .await
        })
        .await
        .expect("the rows");
    rows.into_iter()
        .map(|row| (row.currency, row.min_quantity, row.amount))
        .collect()
}

#[laravel::test]
async fn ac_plist_05_more_than_500_rows_are_refused_and_nothing_is_stored() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let rows: Vec<Value> = (1..=501)
        .map(|min_quantity| {
            json!({ "variant": red, "currency": "EUR", "min_quantity": min_quantity, "amount": 1000 })
        })
        .collect();

    let error = decode::<SetPrices>(json!({ "price_list": retail.id, "prices": rows }))
        .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::InvalidInput, "{error:?}");
    let issues = &error.to_json()["error"]["issues"];
    assert_eq!(issues[0]["pointer"], "/prices");
    assert_eq!(issues[0]["code"], "range");
    assert_eq!(stored_prices(&app, retail.id).await, []);
}

#[laravel::test]
async fn five_hundred_rows_are_taken() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let rows: Vec<Value> = (1..=500)
        .map(|min_quantity| {
            json!({ "variant": red, "currency": "EUR", "min_quantity": min_quantity, "amount": 1000 })
        })
        .collect();

    let set = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": rows })
    )
    .expect("stored")
    .output;

    assert_eq!(set.set, 500);
    assert_eq!(stored_prices(&app, retail.id).await.len(), 500);
}

#[laravel::test]
async fn set_prices_stores_replaces_and_removes_rows() {
    let app = fixture::catalog().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let row = |min_quantity: i64, amount: Value| json!({ "variant": red, "currency": "EUR", "min_quantity": min_quantity, "amount": amount });

    let outcome = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [row(1, json!(1995)), row(10, Value::Null), row(5, json!(1800)), row(1, json!(1990))] })
    );

    let error = outcome.expect_err("a row twice");
    assert_eq!(
        problems(&error),
        one_problem("prices.3", "validation.duplicate")
    );

    let outcome = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [row(1, json!(1990)), row(10, Value::Null), row(5, json!(1800)), row(20, Value::Null)] })
    )
    .expect("stored");

    assert!(outcome.changed);
    assert_eq!(
        json_of(&outcome.output),
        json!({ "price_list": retail.id, "set": 2, "removed": 1 })
    );
    assert_eq!(
        outcome.audit.details,
        json!({ "set": 2, "removed": 1, "currencies": ["EUR"] })
    );
    assert_eq!(outcome.audit.target.expect("a target").label, "retail");
    assert_eq!(
        stored_prices(&app, retail.id).await,
        [("EUR".to_owned(), 1, 1990), ("EUR".to_owned(), 5, 1800)]
    );
}

#[laravel::test]
async fn set_prices_that_are_stored_change_nothing() {
    let app = fixture::catalog().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let outcome = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [
            { "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 1995 },
            { "variant": red, "currency": "EUR", "min_quantity": 7, "amount": null },
        ] })
    )
    .expect("accepted");

    assert!(!outcome.changed);
    assert_eq!(json_of(&outcome.output)["set"], 0);
    assert_eq!(json_of(&outcome.output)["removed"], 0);
}

#[laravel::test]
async fn removing_the_tier_from_1_while_others_stay_is_refused() {
    let app = fixture::catalog().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;

    let error = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [
            { "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 1995 },
            { "variant": red, "currency": "EUR", "min_quantity": 1, "amount": null },
        ] })
    )
    .expect_err("refused");
    let all_removed = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [
            { "variant": red, "currency": "EUR", "min_quantity": 10, "amount": null },
            { "variant": red, "currency": "EUR", "min_quantity": 1, "amount": null },
        ] })
    )
    .expect("every tier removed");

    assert_eq!(
        problems(&error),
        one_problem("prices.1.min_quantity", "commerce.price.tier_one_missing")
    );
    assert!(all_removed.changed);
    assert_eq!(json_of(&all_removed.output)["removed"], 2);
    assert_eq!(stored_prices(&app, retail.id).await, []);
}

#[laravel::test]
async fn each_price_row_is_checked() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let list = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({ "currencies": { "USD": { "mode": "fixed" } } }))
    )
    .expect("the list")
    .output;
    let missing = "0b7c0000-0000-4000-8000-0000000000ff";

    let error = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": list.id, "prices": [
            { "variant": missing, "currency": "EUR", "min_quantity": 5, "amount": 100 },
            { "variant": red, "currency": "GBP", "min_quantity": 5, "amount": 100 },
            { "variant": red, "currency": "EUR", "min_quantity": 1, "amount": -1 },
        ] })
    )
    .expect_err("refused");
    let fixed = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": list.id, "prices": [
            { "variant": red, "currency": "USD", "min_quantity": 1, "amount": 2500 },
            { "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 0 },
        ] })
    );

    assert_eq!(
        problems(&error),
        json!([
            { "path": "prices.0.variant", "key": "commerce.variant.unknown", "args": {}, "tier": "save" },
            { "path": "prices.1.currency", "key": "commerce.price.currency_not_offered", "args": {}, "tier": "save" },
            { "path": "prices.2.amount", "key": "validation.intMin", "args": { "min": 0 }, "tier": "save" },
        ])
    );
    assert!(fixed.is_ok(), "{fixed:?}");
}

#[laravel::test]
async fn prices_of_a_list_that_does_not_exist_are_not_found() {
    let app = fixture::catalog().await;

    let error = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": "0b7c0000-0000-4000-8000-0000000000ff", "prices": [] })
    )
    .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::NotFound);
}

#[laravel::test]
async fn ac_csell_09_a_price_row_without_min_quantity_is_the_tier_from_1() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    dispatch!(
        &app,
        SetPrices,
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "EUR", "amount": 2095 }],
        })
    )
    .expect("set");
    let request: PriceListPrices = decode(json!({ "price_list": retail.id })).expect("decodes");
    let page = app
        .scope(async || request.run().await)
        .await
        .expect("listed");

    assert_eq!(
        json_of(&page)["items"],
        json!([
            { "id": format!("{red}:EUR:1"), "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 2095 },
        ])
    );
}

#[laravel::test]
async fn a_removal_row_without_min_quantity_removes_the_tier_from_1() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    dispatch!(
        &app,
        SetPrices,
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 1995 }],
        })
    )
    .expect("set");

    let removed = dispatch!(
        &app,
        SetPrices,
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "EUR", "amount": null }],
        })
    )
    .expect("removed");

    assert_eq!(json_of(&removed.output)["removed"], 1);
    assert_eq!(stored_prices(&app, retail.id).await, vec![]);
}

#[test]
fn a_price_row_needs_its_amount() {
    let error = decode::<SetPrices>(json!({
        "price_list": "0b7c0000-0000-4000-8000-0000000000ff",
        "prices": [{ "variant": "0b7c0000-0000-4000-8000-0000000000ff", "currency": "EUR", "min_quantity": 1 }],
    }))
    .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::InvalidInput);
    let issues = &error.to_json()["error"]["issues"];
    assert_eq!(issues[0]["pointer"], "/prices/0/amount");
    assert_eq!(issues[0]["code"], "missing");
}

#[laravel::test]
async fn an_update_writes_what_differs_at_the_next_version() {
    let app = fixture::catalog().await;
    let [retail, ..] = fixture::price_lists(&app).await;

    let updated = dispatch!(
        &app,
        UpdatePriceList,
        json!({
            "price_list": retail.id,
            "base_version": 1,
            "name": "Retail shop",
            "priority": 3,
            "status": "inactive",
            "prices_include_tax": false,
            "ends_at": "2027-01-01T00:00:00Z",
            "currencies": {
                "USD": { "mode": "derived", "rounding": { "kind": "minor" } },
                "GBP": { "mode": "derived_margin", "margin": "0.05" },
            },
        })
    )
    .expect("updated");

    assert!(updated.changed);
    assert_eq!(
        updated.audit.details,
        json!({ "changed": ["name", "prices_include_tax", "priority", "status", "ends_at", "currencies"] })
    );
    let got = json_of(&updated.output);
    assert_eq!(got["version"], 2);
    assert_eq!(got["name"], "Retail shop");
    assert_eq!(got["priority"], 3);
    assert_eq!(got["status"], "inactive");
    assert_eq!(got["prices_include_tax"], false);
    assert_eq!(got["starts_at"], Value::Null);
    assert_eq!(got["ends_at"], "2027-01-01T00:00:00Z");
    assert_eq!(
        got["currencies"]["USD"]["rounding"],
        json!({ "kind": "minor" })
    );
    assert_eq!(got["markets"], json!(["eu"]));
    let read: PriceListGet = decode(json!({ "price_list": retail.id })).expect("decodes");
    let stored = app.scope(async || read.run().await).await.expect("found");
    assert_eq!(stored, updated.output);
}

#[laravel::test]
async fn an_update_to_what_is_stored_changes_nothing() {
    let app = fixture::catalog().await;
    let retail = fixture::retail(&app).await;

    let updated = dispatch!(
        &app,
        UpdatePriceList,
        json!({
            "price_list": retail.id,
            "base_version": 1,
            "handle": "retail",
            "markets": ["eu"],
            "starts_at": null,
            "currencies": json_of(&retail.currencies),
        })
    )
    .expect("accepted");

    assert!(!updated.changed);
    assert_eq!(updated.output, retail);
}

#[laravel::test]
async fn an_update_clears_and_replaces_dates_handle_and_markets() {
    let app = fixture::catalog().await;
    let [_, _, acme] = fixture::price_lists(&app).await;

    let updated = dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": acme.id, "base_version": 1, "handle": "acme-b2b", "starts_at": null, "markets": ["eu"] })
    )
    .expect("updated");

    let got = json_of(&updated.output);
    assert_eq!(
        updated.audit.details,
        json!({ "changed": ["handle", "starts_at"] })
    );
    assert_eq!(updated.audit.target.expect("a target").label, "acme-b2b");
    assert_eq!(got["handle"], "acme-b2b");
    assert_eq!(got["starts_at"], Value::Null);
    assert_eq!(got["ends_at"], "2027-01-01T00:00:00Z");
}

#[laravel::test]
async fn an_update_checks_the_list_it_leaves() {
    let app = fixture::catalog().await;
    let [retail, dealers, _] = fixture::price_lists(&app).await;

    let stale = dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": retail.id, "base_version": 2, "priority": 1 })
    )
    .expect_err("stale");
    let refused = dispatch!(
        &app,
        UpdatePriceList,
        json!({
            "price_list": retail.id,
            "base_version": 1,
            "handle": "dealers",
            "name": "",
            "markets": [],
            "starts_at": "2027-01-01T00:00:00Z",
            "ends_at": "2026-01-01T00:00:00Z",
            "currencies": { "JPY": { "mode": "derived" } },
        })
    )
    .expect_err("refused");
    let ends_before_stored_start = dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": dealers.id, "base_version": 1, "starts_at": "2027-01-01T00:00:00Z", "ends_at": "2026-12-31T00:00:00Z" })
    )
    .expect_err("refused");

    assert_eq!(stale.kind, ErrorKind::StaleVersion);
    assert_eq!(
        problems(&refused),
        json!([
            { "path": "name", "key": "validation.required", "args": {}, "tier": "save" },
            { "path": "handle", "key": "commerce.handle.taken", "args": {}, "tier": "save" },
            { "path": "markets", "key": "validation.required", "args": {}, "tier": "save" },
            { "path": "ends_at", "key": "commerce.price_list.ends_before_start", "args": {}, "tier": "save" },
        ])
    );
    assert_eq!(
        problems(&ends_before_stored_start),
        one_problem("ends_at", "commerce.price_list.ends_before_start")
    );
}

#[laravel::test]
async fn an_update_checks_new_currencies_against_the_stored_markets() {
    let app = fixture::catalog().await;
    let retail = fixture::retail(&app).await;

    let refused = dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": retail.id, "base_version": 1, "currencies": { "JPY": { "mode": "derived" } } })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&refused),
        one_problem("currencies.JPY", "commerce.currency.not_in_market")
    );
}

#[laravel::test]
async fn a_currency_with_prices_cannot_stop_being_stored() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let list = dispatch!(
        &app,
        CreatePriceList,
        retail_with(
            json!({ "currencies": { "USD": { "mode": "fixed" }, "GBP": { "mode": "fixed" } } })
        )
    )
    .expect("the list")
    .output;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": list.id, "prices": [
            { "variant": red, "currency": "USD", "min_quantity": 1, "amount": 2500 },
            { "variant": red, "currency": "GBP", "min_quantity": 1, "amount": 1800 },
        ] })
    )
    .expect("the prices");

    let error = dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": list.id, "base_version": 1, "currencies": { "USD": { "mode": "derived" } } })
    )
    .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::Conflict, "{error:?}");
    let data = &error.to_json()["error"];
    assert_eq!(data["reason"], "currency_has_prices");
    assert_eq!(data["details"], json!({ "currencies": ["GBP", "USD"] }));
}

#[laravel::test]
async fn a_deleted_list_takes_its_markets_currencies_and_prices_along() {
    let app = fixture::catalog().await;
    let [retail, dealers, _] = fixture::price_lists(&app).await;

    let stale = dispatch!(
        &app,
        DeletePriceList,
        json!({ "price_list": retail.id, "base_version": 2 })
    )
    .expect_err("stale");
    let deleted = dispatch!(
        &app,
        DeletePriceList,
        json!({ "price_list": retail.id, "base_version": 1 })
    )
    .expect("deleted");
    let again = dispatch!(
        &app,
        DeletePriceList,
        json!({ "price_list": retail.id, "base_version": 1 })
    )
    .expect_err("gone");

    assert_eq!(stale.kind, ErrorKind::StaleVersion);
    assert!(deleted.changed);
    assert_eq!(deleted.output, retail);
    assert_eq!(deleted.audit.target.expect("a target").label, "retail");
    assert_eq!(again.kind, ErrorKind::NotFound);
    let left = app
        .scope(async || -> laravel::Result<_> {
            let mut counts = Vec::new();
            for table in [
                "commerce_price_list_markets",
                "commerce_price_list_currencies",
                "commerce_prices",
            ] {
                counts.push(
                    db::table(table)
                        .use_write_connection()
                        .filter(col("price_list_id").eq(retail.id.0))
                        .count()
                        .await?,
                );
            }
            Ok(counts)
        })
        .await
        .expect("counted");
    assert_eq!(left, [0, 0, 0]);
    assert_eq!(stored_prices(&app, dealers.id).await.len(), 1);
}

/// The handles of the page of `commerce_price_list_list` with `input`.
async fn list_handles(app: &TestApp, input: Value) -> Vec<String> {
    let read: PriceListList = decode(input).expect("decodes");
    let eu = ListScope::Markets {
        viewable: vec!["eu".to_owned()],
        configured: vec!["eu".to_owned()],
    };
    let page = app
        .scope(async || read.run(&eu).await)
        .await
        .expect("listed");
    page.items.into_iter().map(|list| list.handle).collect()
}

#[laravel::test]
async fn the_price_list_list_filters_by_kind_market_status_and_q() {
    let app = fixture::catalog().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    app.clock().advance(Duration::from_secs(1));
    dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": retail.id, "base_version": 1, "status": "inactive", "priority": 5 })
    )
    .expect("retail switched off");

    assert_eq!(
        list_handles(&app, json!({})).await,
        ["acme", "dealers", "retail"]
    );
    assert_eq!(
        list_handles(&app, json!({ "kind": "group" })).await,
        ["dealers"]
    );
    assert_eq!(list_handles(&app, json!({ "market": "eu" })).await.len(), 3);
    assert_eq!(
        list_handles(&app, json!({ "market": "us" })).await,
        Vec::<String>::new()
    );
    assert_eq!(
        list_handles(&app, json!({ "status": "inactive" })).await,
        ["retail"]
    );
    assert_eq!(
        list_handles(&app, json!({ "status": "active" })).await,
        ["acme", "dealers"]
    );
    assert_eq!(list_handles(&app, json!({ "q": "de" })).await, ["dealers"]);
    assert_eq!(
        list_handles(&app, json!({ "q": "De" })).await,
        Vec::<String>::new()
    );
    assert_eq!(list_handles(&app, json!({ "q": "Ret" })).await, ["retail"]);
    assert_eq!(
        list_handles(&app, json!({ "sort": "name" })).await,
        ["retail", "acme", "dealers"]
    );
    assert_eq!(
        list_handles(&app, json!({ "sort": "-priority" })).await,
        ["retail", "acme", "dealers"]
    );
    assert_eq!(
        list_handles(&app, json!({ "sort": "-updated_at" })).await[0],
        "retail"
    );
}

#[laravel::test]
async fn the_price_list_list_finds_the_lists_in_effect_at_a_moment() {
    let app = fixture::catalog().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    let at = |moment: &str| json!({ "in_effect_at": moment });

    assert_eq!(
        list_handles(&app, at("2026-12-15T12:00:00Z")).await,
        ["acme", "dealers", "retail"]
    );
    assert_eq!(
        list_handles(&app, at("2026-12-01T00:00:00Z")).await,
        ["acme", "dealers", "retail"]
    );
    assert_eq!(
        list_handles(&app, at("2026-11-30T23:59:59.999999Z")).await,
        ["dealers", "retail"]
    );
    assert_eq!(
        list_handles(&app, at("2027-01-01T00:00:00Z")).await,
        ["dealers", "retail"]
    );
    dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": retail.id, "base_version": 1, "status": "inactive" })
    )
    .expect("retail switched off");
    assert_eq!(
        list_handles(&app, at("2026-12-15T12:00:00Z")).await,
        ["acme", "dealers"]
    );
}

#[laravel::test]
async fn the_price_list_list_pages() {
    let app = fixture::catalog().await;
    fixture::price_lists(&app).await;

    let read: PriceListList = decode(json!({ "page": 2, "per_page": 2 })).expect("decodes");
    let eu = ListScope::Markets {
        viewable: vec!["eu".to_owned()],
        configured: vec!["eu".to_owned()],
    };
    let page = app
        .scope(async || read.run(&eu).await)
        .await
        .expect("listed");

    assert_eq!(page.total, 3);
    assert_eq!(page.page, 2);
    assert_eq!(page.per_page, 2);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].handle, "retail");
    assert_eq!(page.items[0].markets, ["eu"]);
}

#[laravel::test]
async fn the_prices_of_a_list_are_keyed_by_variant_currency_and_quantity() {
    let app = fixture::catalog().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [{ "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 2095 }] })
    )
    .expect("blue");
    let prices = async |input: Value| {
        let request: PriceListPrices = decode(input).expect("decodes");
        app.scope(async || request.run().await).await
    };

    let all = prices(json!({ "price_list": retail.id }))
        .await
        .expect("all");
    let red_only =
        prices(json!({ "price_list": retail.id, "variant": red, "per_page": 1, "page": 2 }))
            .await
            .expect("red");
    let usd = prices(json!({ "price_list": retail.id, "currency": "USD" }))
        .await
        .expect("usd");
    let missing = prices(json!({ "price_list": "0b7c0000-0000-4000-8000-0000000000ff" }))
        .await
        .expect_err("no list");

    assert_eq!(
        json_of(&all),
        json!({
            "items": [
                { "id": format!("{blue}:EUR:1"), "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 2095 },
                { "id": format!("{red}:EUR:1"), "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 1995 },
                { "id": format!("{red}:EUR:10"), "variant": red, "currency": "EUR", "min_quantity": 10, "amount": 1750 },
            ],
            "total": 3,
            "page": 1,
            "per_page": 50,
        })
    );
    assert_eq!(red_only.total, 2);
    assert_eq!(red_only.items.len(), 1);
    assert_eq!(red_only.items[0].min_quantity.get(), 10);
    assert_eq!(usd.total, 0);
    assert_eq!(missing.kind, ErrorKind::NotFound);
}

#[laravel::test]
async fn the_prices_of_a_list_filter_by_sku_prefix_and_sort_by_amount() {
    let app = fixture::catalog().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [{ "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 2095 }] })
    )
    .expect("blue");
    let ids = async |input: Value| {
        let request: PriceListPrices = decode(input).expect("decodes");
        let page = app
            .scope(async || request.run().await)
            .await
            .expect("listed");
        (
            page.total,
            page.items
                .into_iter()
                .map(|price| price.id)
                .collect::<Vec<_>>(),
        )
    };

    assert_eq!(
        ids(json!({ "price_list": retail.id, "q": "HO-R" })).await,
        (2, vec![format!("{red}:EUR:1"), format!("{red}:EUR:10")])
    );
    assert_eq!(
        ids(json!({ "price_list": retail.id, "q": "ho-r" })).await,
        (0, vec![])
    );
    assert_eq!(
        ids(json!({ "price_list": retail.id, "sort": "amount" })).await,
        (
            3,
            vec![
                format!("{red}:EUR:10"),
                format!("{red}:EUR:1"),
                format!("{blue}:EUR:1"),
            ]
        )
    );
}

#[laravel::test]
async fn tier_problems_come_in_the_order_of_the_rows() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;

    let error = dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [
            { "variant": blue, "currency": "EUR", "min_quantity": 10, "amount": 1750 },
            { "variant": red, "currency": "EUR", "min_quantity": 10, "amount": 1750 },
            { "variant": blue, "currency": "EUR", "min_quantity": 20, "amount": 1700 },
        ] })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        json!([
            { "path": "prices.0.min_quantity", "key": "commerce.price.tier_one_missing", "args": {}, "tier": "save" },
            { "path": "prices.1.min_quantity", "key": "commerce.price.tier_one_missing", "args": {}, "tier": "save" },
        ])
    );
}

/// The catalog fixture with two markets: `en` for `demo-en` in EUR, USD and GBP, and `nl` for
/// `demo-nl` in EUR and GBP.
async fn two_markets() -> TestApp {
    fixture::builder(|c| {
        c.purchasable::<fixture::Product>()
            .market(
                Market::new("en")
                    .sites(&["demo-en"])
                    .currencies(&["EUR", "USD", "GBP"]),
            )
            .market(
                Market::new("nl")
                    .sites(&["demo-nl"])
                    .currencies(&["EUR", "GBP"]),
            );
    })
    .build()
    .await
}

#[laravel::test]
async fn an_offered_currency_must_be_a_currency_of_every_market() {
    let app = two_markets().await;

    let refused = create_refused(
        &app,
        retail_with(json!({
            "markets": ["en", "nl"],
            "currencies": { "USD": { "mode": "derived" }, "GBP": { "mode": "derived" } },
        })),
    )
    .await;

    assert_eq!(
        refused,
        one_problem("currencies.USD", "commerce.currency.not_in_market")
    );
}

#[laravel::test]
async fn an_update_replaces_the_markets() {
    let app = two_markets().await;
    let created = dispatch!(
        &app,
        CreatePriceList,
        retail_with(json!({ "markets": ["nl", "en"] }))
    )
    .expect("created")
    .output;

    let same = dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": created.id, "base_version": 1, "markets": ["nl", "en"] })
    )
    .expect("accepted");
    let narrowed = dispatch!(
        &app,
        UpdatePriceList,
        json!({ "price_list": created.id, "base_version": 1, "markets": ["nl"] })
    )
    .expect("updated");

    assert_eq!(created.markets, ["en", "nl"]);
    assert!(!same.changed);
    assert_eq!(narrowed.audit.details, json!({ "changed": ["markets"] }));
    assert_eq!(narrowed.output.markets, ["nl"]);
}
