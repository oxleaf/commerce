//! The loaders that feed `resolve_price` and the read `commerce_price_resolve` (spec `catalog.md`
//! 7, 8.1, 9 and 12), on the complete `catalog` fixture of spec 15.

use laravel::db::{self, col};
use laravel::time::Timestamp;
use oxleaf::action::ErrorKind;
use oxleaf::testing::TestApp;
use oxleaf_commerce_pricing::{
    CurrencyMode, CurrencyOffer, CustomerContext, ExchangeRate, MarketHandle, PriceListAudience,
    PriceListSnapshot, PriceListStatus, PriceRow, Quantity, RateSet, RateSource, VariantId,
};
use oxleaf_money::{Currency, Money, RoundingRule};
use serde_json::{Value, json};

use super::fixture::{self, dispatch, run_op};
use crate::ops::decode::decode;
use crate::prices::PriceListView;
use crate::prices::loader::{load_price_lists, load_rates};
use crate::prices::resolve::PriceResolve;
use crate::prices::set_prices::SetPrices;
use crate::rates::actions::SetExchangeRate;

fn at(text: &str) -> Timestamp {
    text.parse().expect("a time")
}

fn currency(code: &str) -> Currency {
    Currency::from_code(code).expect("a currency")
}

fn eur(minor: i64) -> Money {
    Money {
        minor,
        currency: currency("EUR"),
    }
}

/// Acme of the fixture: the company of the list `acme`, in the group of the list `dealers`, so
/// every list of the fixture is for it.
fn acme_customer(dealers: &PriceListView, acme: &PriceListView) -> CustomerContext {
    CustomerContext::Company {
        id: acme.company.expect("a company list"),
        group: dealers.customer_group,
    }
}

fn quantity(value: i64) -> Quantity {
    Quantity::new(value).expect("a quantity")
}

/// The snapshot `load_price_lists` must give for a list of the fixture, without prices.
fn snapshot_of(view: &PriceListView, audience: PriceListAudience) -> PriceListSnapshot {
    PriceListSnapshot {
        id: view.id,
        handle: view.handle.clone(),
        audience,
        base_currency: currency("EUR"),
        prices_include_tax: view.handle == "retail",
        priority: 0,
        status: PriceListStatus::Active,
        starts_at: None,
        ends_at: None,
        markets: vec![MarketHandle::new("eu")],
        currencies: Vec::new(),
        prices: Vec::new(),
    }
}

#[laravel::test]
async fn the_price_lists_load_as_snapshots_with_only_the_variant_s_prices() {
    let app = fixture::catalog().await;
    let [retail, dealers, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [
            { "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 2095 },
        ]})
    )
    .expect("a HO-BLUE price");
    let group = dealers.customer_group.expect("a group list");
    let company = acme.company.expect("a company list");
    let row = |min_quantity: i64, amount: i64| PriceRow {
        variant: VariantId(red),
        min_quantity: quantity(min_quantity),
        amount: eur(amount),
    };

    let lists = app
        .scope(async || load_price_lists(red, acme_customer(&dealers, &acme)).await)
        .await
        .expect("loaded");

    assert_eq!(
        lists,
        [
            PriceListSnapshot {
                starts_at: Some(at("2026-12-01T00:00:00Z")),
                ends_at: Some(at("2027-01-01T00:00:00Z")),
                prices: vec![row(1, 1100)],
                ..snapshot_of(&acme, PriceListAudience::Company(company))
            },
            PriceListSnapshot {
                prices: vec![row(1, 1200)],
                ..snapshot_of(&dealers, PriceListAudience::Group(group))
            },
            PriceListSnapshot {
                currencies: vec![
                    CurrencyOffer {
                        currency: currency("GBP"),
                        mode: CurrencyMode::DerivedMargin {
                            margin: "0.05".parse().expect("a margin"),
                            rounding: RoundingRule::Minor,
                        },
                    },
                    CurrencyOffer {
                        currency: currency("USD"),
                        mode: CurrencyMode::Derived {
                            rounding: RoundingRule::Ending {
                                modulus: 100,
                                remainder: 99,
                            },
                        },
                    },
                ],
                prices: vec![row(1, 1995), row(10, 1750)],
                ..snapshot_of(&retail, PriceListAudience::Default)
            },
        ]
    );
}

#[laravel::test]
async fn a_list_s_status_priority_and_fixed_currencies_load_as_stored() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let list = dispatch!(
        &app,
        crate::prices::lists::CreatePriceList,
        json!({
            "handle": "outlet",
            "name": "Outlet",
            "kind": "default",
            "base_currency": "EUR",
            "prices_include_tax": true,
            "priority": -3,
            "status": "inactive",
            "markets": ["eu"],
            "currencies": { "USD": { "mode": "fixed" } },
        })
    )
    .expect("the list outlet")
    .output;
    let red = fixture::variant_id(&app, "HO-RED").await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": list.id, "prices": [
            { "variant": red, "currency": "USD", "min_quantity": 1, "amount": 2500 },
        ]})
    )
    .expect("a USD price");

    let lists = app
        .scope(async || load_price_lists(red, CustomerContext::Anonymous).await)
        .await
        .expect("loaded");

    assert_eq!(
        lists,
        [PriceListSnapshot {
            prices_include_tax: true,
            priority: -3,
            status: PriceListStatus::Inactive,
            currencies: vec![CurrencyOffer {
                currency: currency("USD"),
                mode: CurrencyMode::Fixed,
            }],
            prices: vec![PriceRow {
                variant: VariantId(red),
                min_quantity: Quantity::ONE,
                amount: Money {
                    minor: 2500,
                    currency: currency("USD"),
                },
            }],
            ..snapshot_of(&list, PriceListAudience::Default)
        }]
    );
}

#[laravel::test]
async fn the_rates_load_in_insertion_order_for_the_provider_given() {
    let app = fixture::catalog().await;
    for rate in ["1.20", "1.10"] {
        dispatch!(
            &app,
            SetExchangeRate,
            json!({ "base": "EUR", "quote": "USD", "rate": rate, "pinned": true, "observed_at": "2026-12-08T09:00:00Z" })
        )
        .expect("a manual rate");
    }
    fixture::ecb_rates(&app).await;
    let rate = |quote: &str, rate: &str, source: RateSource, pinned: bool, observed_at: &str| {
        ExchangeRate {
            base: currency("EUR"),
            quote: currency(quote),
            rate: rate.parse().expect("a rate"),
            source,
            pinned,
            observed_at: at(observed_at),
        }
    };
    let ecb = || RateSource::Provider("ecb".to_owned());

    let rates = app
        .scope(async || load_rates("ecb", currency("EUR")).await)
        .await
        .expect("loaded");

    assert_eq!(
        rates,
        RateSet::new(
            "ecb",
            currency("EUR"),
            [
                rate(
                    "USD",
                    "1.2",
                    RateSource::Manual,
                    true,
                    "2026-12-08T09:00:00Z"
                ),
                rate(
                    "USD",
                    "1.1",
                    RateSource::Manual,
                    true,
                    "2026-12-08T09:00:00Z"
                ),
                rate("USD", "1.0832", ecb(), false, "2026-12-08T00:00:00Z"),
                rate("GBP", "0.8412", ecb(), false, "2026-12-08T00:00:00Z"),
            ]
        )
    );
}

/// Runs `commerce_price_resolve` with `input`, at 2026-12-15T12:00Z and in the market `eu` unless
/// the input says otherwise.
async fn resolve(app: &TestApp, input: Value) -> Result<Value, oxleaf::Error> {
    let mut input = input;
    let object = input.as_object_mut().expect("an object");
    object
        .entry("at")
        .or_insert_with(|| json!("2026-12-15T12:00:00Z"));
    if !object.contains_key("site") {
        object.entry("market").or_insert_with(|| json!("eu"));
    }
    let read: PriceResolve = decode(input).expect("the input decodes");
    run_op(app, async move |cx| read.run(&cx).await)
        .await
        .map(|price| serde_json::to_value(price).expect("serializes"))
}

/// The amount, currency and list of a resolved price.
fn price_of(resolved: &Value) -> Value {
    json!([
        resolved["unit_price"]["amount"],
        resolved["unit_price"]["currency"],
        resolved["price_list"]["handle"],
    ])
}

#[laravel::test]
async fn the_resolve_read_gives_ac_price_01_s_price_on_the_fixture() {
    let app = fixture::catalog().await;
    let [retail, _, _] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(
        &app,
        json!({ "variant": red, "quantity": 1, "currency": "EUR" }),
    )
    .await
    .expect("a price");

    assert_eq!(
        resolved,
        json!({
            "unit_price": { "amount": 1995, "currency": "EUR" },
            "prices_include_tax": true,
            "price_list": { "id": retail.id, "handle": "retail", "kind": "default" },
            "tier": { "min_quantity": 1 },
            "source": "stored",
            "derivation": null,
            "skipped": [],
        })
    );
}

#[laravel::test]
async fn only_the_lists_for_the_customer_load() {
    let app = fixture::catalog().await;
    let [_, dealers, _] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let handles = async |customer| {
        app.scope(async || load_price_lists(red, customer).await)
            .await
            .expect("loaded")
            .into_iter()
            .map(|list| list.handle)
            .collect::<Vec<_>>()
    };
    let group = dealers.customer_group.expect("a group list");

    assert_eq!(handles(CustomerContext::Anonymous).await, ["retail"]);
    assert_eq!(
        handles(CustomerContext::Group(group)).await,
        ["dealers", "retail"]
    );
}

#[laravel::test]
async fn the_resolve_read_derives_a_price_from_the_loaded_rates() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(&app, json!({ "variant": red, "currency": "USD" }))
        .await
        .expect("a price");

    assert_eq!(price_of(&resolved), json!([2199, "USD", "retail"]));
    assert_eq!(resolved["tier"], json!({ "min_quantity": 1 }));
    assert_eq!(
        resolved["derivation"],
        json!({
            "base_amount": { "amount": 1995, "currency": "EUR" },
            "rate": "1.0832",
            "rate_source": "provider:ecb",
            "rate_observed_at": "2026-12-08T00:00:00Z",
            "stale": true,
            "margin": null,
            "exact": "2160.984",
            "rounding": { "kind": "ending", "modulus": 100, "remainder": 99 },
        })
    );
}

#[laravel::test]
async fn the_resolve_read_derives_through_the_configured_provider() {
    let app = fixture::with_test_provider().await;
    fixture::complete(&app).await;
    fixture::test_rates(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(&app, json!({ "variant": red, "currency": "GBP" }))
        .await
        .expect("a price");

    assert_eq!(
        (
            &resolved["derivation"]["rate"],
            &resolved["derivation"]["rate_source"]
        ),
        (
            &json!("0.8412045060658578856152512998"),
            &json!("provider:test")
        )
    );
}

#[laravel::test]
async fn the_resolve_read_takes_the_quantity_s_tier() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(
        &app,
        json!({ "variant": red, "quantity": 12, "currency": "EUR" }),
    )
    .await
    .expect("a price");

    assert_eq!(price_of(&resolved), json!([1750, "EUR", "retail"]));
}

#[laravel::test]
async fn the_resolve_read_prices_for_a_customer_group() {
    let app = fixture::catalog().await;
    let [_, dealers, _] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(
        &app,
        json!({ "variant": red, "currency": "EUR", "customer_group": dealers.customer_group }),
    )
    .await
    .expect("a price");

    assert_eq!(price_of(&resolved), json!([1200, "EUR", "dealers"]));
    assert_eq!(resolved["prices_include_tax"], false);
}

#[laravel::test]
async fn the_resolve_read_prices_for_a_company_and_falls_back_to_its_group() {
    let app = fixture::catalog().await;
    let [_, _, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let input =
        |at: &str| json!({ "variant": red, "currency": "EUR", "company": acme.company, "at": at });

    let within = resolve(&app, input("2026-12-15T12:00:00Z"))
        .await
        .expect("a price");
    let after = resolve(&app, input("2027-01-02T00:00:00Z"))
        .await
        .expect("a price");

    assert_eq!(price_of(&within), json!([1100, "EUR", "acme"]));
    assert_eq!(price_of(&after), json!([1200, "EUR", "dealers"]));
    assert_eq!(
        after["skipped"][0],
        json!({ "handle": "acme", "kind": "company", "reason": "not_in_effect" })
    );
}

#[laravel::test]
async fn the_resolve_read_finds_the_market_of_a_site() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(
        &app,
        json!({ "variant": red, "currency": "EUR", "site": "demo-nl" }),
    )
    .await
    .expect("a price");

    assert_eq!(price_of(&resolved), json!([1995, "EUR", "retail"]));
}

#[laravel::test]
async fn the_resolve_read_resolves_at_now_when_no_moment_is_given() {
    let app = fixture::catalog().await;
    let [_, _, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    app.clock().set(at("2027-01-02T00:00:00Z"));
    let input: PriceResolve = decode(
        json!({ "variant": red, "currency": "EUR", "market": "eu", "company": acme.company }),
    )
    .expect("the input decodes");

    let resolved = run_op(&app, async move |cx| input.run(&cx).await)
        .await
        .expect("a price");

    assert_eq!(resolved.price_list.handle, "dealers");
}

#[laravel::test]
async fn no_price_is_not_found_with_the_lists_passed_over_in_its_message() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;

    let error = resolve(&app, json!({ "variant": blue, "currency": "EUR" }))
        .await
        .expect_err("no price");

    assert_eq!(
        error.to_json(),
        json!({ "error": {
            "kind": "not_found",
            "message": "There is no price. The lists passed over: retail (default): no_price.",
            "resource": "price",
        }})
    );
}

#[laravel::test]
async fn a_derived_price_that_cannot_be_calculated_is_internal() {
    let app = fixture::catalog().await;
    let [retail, _, _] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    app.scope(async || {
        db::table("commerce_price_list_currencies")
            .filter(col("price_list_id").eq(retail.id.0) & col("currency").eq("USD"))
            .update(db::values! { rounding: db::Value::json(json!({ "kind": "increment", "step": 0 })) })
            .await
    })
    .await
    .expect("the rule is broken");

    let error = resolve(&app, json!({ "variant": red, "currency": "USD" }))
        .await
        .expect_err("no calculation");

    assert_eq!(error.kind, ErrorKind::Internal);
    assert!(error.message.contains("retail"), "{}", error.message);
}

#[laravel::test]
async fn the_resolve_read_refuses_a_market_and_a_customer_it_cannot_tell() {
    let app = fixture::catalog().await;
    let [_, dealers, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let issue = |error: oxleaf::Error| {
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{error:?}");
        let issue = &error.to_json()["error"]["issues"][0];
        json!([issue["pointer"], issue["code"]])
    };
    let neither: PriceResolve =
        decode(json!({ "variant": red, "currency": "EUR" })).expect("decodes");

    let without_market = run_op(&app, async move |cx| neither.run(&cx).await)
        .await
        .expect_err("no market");
    let both_markets = resolve(
        &app,
        json!({ "variant": red, "currency": "EUR", "site": "demo-en", "market": "eu" }),
    )
    .await
    .expect_err("two markets");
    let both_customers = resolve(
        &app,
        json!({ "variant": red, "currency": "EUR", "customer_group": dealers.customer_group, "company": acme.company }),
    )
    .await
    .expect_err("two customers");

    assert_eq!(issue(without_market), json!(["/market", "missing"]));
    assert_eq!(issue(both_markets), json!(["/site", "format"]));
    assert_eq!(issue(both_customers), json!(["/company", "format"]));
}

#[laravel::test]
async fn the_resolve_read_does_not_find_what_does_not_exist() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let nobody = "0b7c0000-0000-4000-8000-0000000000ff";
    let not_found = |error: oxleaf::Error| {
        let json = error.to_json();
        json!([
            json["error"]["kind"],
            json["error"]["resource"],
            json["error"]["id"]
        ])
    };

    for (input, expected) in [
        (
            json!({ "variant": red, "currency": "EUR", "market": "us" }),
            json!(["not_found", "market", "us"]),
        ),
        (
            json!({ "variant": red, "currency": "EUR", "site": "lab-en" }),
            json!(["not_found", "site", "lab-en"]),
        ),
        (
            json!({ "variant": nobody, "currency": "EUR" }),
            json!(["not_found", "variant", nobody]),
        ),
        (
            json!({ "variant": red, "currency": "EUR", "company": nobody }),
            json!(["not_found", "company", nobody]),
        ),
        (
            json!({ "variant": red, "currency": "EUR", "customer_group": nobody }),
            json!(["not_found", "customer_group", nobody]),
        ),
    ] {
        let error = resolve(&app, input.clone()).await.expect_err("not found");

        assert_eq!(not_found(error), expected, "{input}");
    }
}

#[laravel::test]
async fn a_stored_list_that_breaks_its_rules_does_not_load() {
    let app = fixture::catalog().await;
    let [retail, dealers, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let customer = acme_customer(&dealers, &acme);
    let load = async || {
        app.scope(async || load_price_lists(red, customer).await)
            .await
    };
    let corrupt = async |table: &str, filter: db::Condition, values: db::Values| {
        app.scope(async || db::table(table).filter(filter).update(values).await)
            .await
    };

    // The database itself refuses a group list without a group (spec 7.1).
    let no_group = corrupt(
        "commerce_price_lists",
        col("id").eq(dealers.id.0),
        db::values! { customer_group_id: None::<laravel::str::Uuid> },
    )
    .await
    .expect_err("a group list without a group");
    corrupt(
        "commerce_price_list_currencies",
        col("price_list_id").eq(retail.id.0) & col("currency").eq("GBP"),
        db::values! { margin: None::<String> },
    )
    .await
    .expect("corrupted");
    let no_margin = load().await.expect_err("a derived_margin without a margin");

    assert!(db::is_check_violation(&no_group), "{no_group}");
    assert_eq!(no_margin.kind, ErrorKind::Internal);
}

#[laravel::test]
async fn no_price_without_any_list_is_not_found_without_lists_passed_over() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let error = resolve(&app, json!({ "variant": red, "currency": "EUR" }))
        .await
        .expect_err("no price");

    assert_eq!(error.message, "There is no price.");
}

#[test]
fn the_resolve_read_refuses_quantity_0_as_out_of_range() {
    let error = decode::<PriceResolve>(json!({
        "variant": "0b7c0000-0000-4000-8000-000000000001",
        "currency": "EUR",
        "quantity": 0,
    }))
    .expect_err("quantity 0");

    let issue = &error.to_json()["error"]["issues"][0];
    assert_eq!(
        json!([issue["pointer"], issue["code"]]),
        json!(["/quantity", "range"])
    );
}
