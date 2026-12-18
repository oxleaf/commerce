//! Shipping: the countries a market delivers to, on the `shipping` fixture.

use oxleaf::action::Principal;
use oxleaf::auth::CreateToken;
use oxleaf::id::UserId;
use oxleaf::testing::TestApp;
use oxleaf::{Error, ErrorKind};
use serde_json::{Value, json};

use super::fixture;
use crate::CommerceBuilder;

/// One row of the boot check table: a configuration and the exact text its boot fails with.
type Row = (fn(&mut CommerceBuilder), &'static str);

const ROWS: [Row; 2] = [
    (
        |c| {
            c.purchasable::<fixture::Product>()
                .market(fixture::eu().countries(&["NL", "XX"]));
        },
        "oxleaf-commerce: market eu names the unknown country XX",
    ),
    (
        |c| {
            c.purchasable::<fixture::Product>()
                .market(fixture::eu().countries(&["NL", "NL"]));
        },
        "oxleaf-commerce: market eu names the country NL twice",
    ),
];

#[laravel::test]
async fn ac_ship_10_each_country_check_fails_the_boot_with_its_text() {
    for (configure, text) in ROWS {
        let Err(failure) = fixture::builder(configure).try_build().await else {
            panic!("the boot succeeded; expected `{text}`");
        };

        assert_eq!(failure.message, text);
    }
}

#[laravel::test]
async fn ac_ship_15_the_market_list_gives_eu_its_countries_in_order() {
    let app = fixture::builder(fixture::configure_shipping).build().await;

    let markets = app
        .as_user("ada")
        .read_json("commerce_market_list", json!({}))
        .await
        .expect("ada lists the markets");

    assert_eq!(
        [
            &markets["items"][0]["handle"],
            &markets["items"][0]["countries"]
        ],
        [&json!("eu"), &json!(["NL", "BE", "DE", "US"])]
    );
}

/// The problems of a `ValidationFailed`.
fn problems(error: &Error) -> Value {
    assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
    error.to_json()["error"]["problems"].clone()
}

/// The handles `commerce_shipping_method_list` gives ada for `filter`, in its order.
async fn method_handles(app: &TestApp, filter: Value) -> Vec<String> {
    let list = app
        .as_user("ada")
        .read_json("commerce_shipping_method_list", filter)
        .await
        .expect("ada lists the methods");
    list["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|method| method["handle"].as_str().expect("a handle").to_owned())
        .collect()
}

/// The method `handle` as `commerce_shipping_method_list` gives it to ada.
async fn method(app: &TestApp, handle: &str) -> Value {
    let list = app
        .as_user("ada")
        .read_json("commerce_shipping_method_list", json!({ "q": handle }))
        .await
        .expect("ada lists the methods");
    list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|method| method["handle"] == handle)
        .cloned()
        .unwrap_or_else(|| panic!("no method {handle}"))
}

/// A valid input of `commerce_shipping_method_create` for `eu`, with `changes` merged in.
fn method_input(handle: &str, changes: &Value) -> Value {
    let mut input = json!({
        "handle": handle,
        "market": "eu",
        "names": { "en": handle },
        "prices_include_tax": true,
        "rates": { "EUR": [{ "min_weight_g": 0, "amount": 495 }] },
    });
    let fields = input.as_object_mut().expect("an object");
    for (key, value) in changes.as_object().expect("an object") {
        fields.insert(key.clone(), value.clone());
    }
    input
}

#[laravel::test]
async fn ac_ship_11_a_country_outside_the_market_and_rates_without_a_base_are_refused() {
    let app = fixture::shipping().await;
    let ada = app.as_user("ada");

    let outside = ada
        .dispatch_json(
            "commerce_shipping_method_create",
            method_input("fr-post", &json!({ "countries": ["FR"] })),
        )
        .await
        .expect_err("FR is no country of eu");
    let no_base = ada
        .dispatch_json(
            "commerce_shipping_method_create",
            method_input(
                "bpost",
                &json!({ "rates": { "EUR": [{ "min_weight_g": 1000, "amount": 500 }] } }),
            ),
        )
        .await
        .expect_err("the rates of EUR have no tier at 0 g");

    assert_eq!(
        problems(&outside),
        json!([{
            "path": "countries.0",
            "key": "commerce.shippingMethod.country.notInMarket",
            "args": {},
            "tier": "save",
        }])
    );
    assert_eq!(
        problems(&no_base),
        json!([{
            "path": "rates.EUR",
            "key": "commerce.shippingMethod.rates.noBase",
            "args": {},
            "tier": "save",
        }])
    );
    assert_eq!(
        method_handles(&app, json!({ "q": "fr-post" })).await,
        Vec::<String>::new()
    );
    assert_eq!(
        method_handles(&app, json!({ "q": "bpost" })).await,
        Vec::<String>::new()
    );
}

#[laravel::test]
async fn ac_ship_12_an_update_of_free_from_moves_the_method_to_its_next_version() {
    let app = fixture::shipping().await;
    let postnl = method(&app, "postnl").await;
    let v = postnl["version"].as_u64().expect("a version");

    let updated = app
        .as_user("ada")
        .dispatch_json(
            "commerce_shipping_method_update",
            json!({
                "shipping_method": postnl["id"],
                "base_version": v,
                "free_from": { "EUR": 1000 },
            }),
        )
        .await
        .expect("ada updates postnl");

    assert_eq!(
        [&updated["version"], &updated["free_from"]],
        [&json!(v + 1), &json!({ "EUR": 1000 })]
    );
    assert_eq!(method(&app, "postnl").await["version"], json!(v + 1));
    let options = quote(&app, json!({})).await;
    assert_eq!(outcome(&options, "postnl"), json!([true, 0, true, null]));
}

#[laravel::test]
async fn ac_ship_13_eddie_cannot_list_methods_and_an_edit_token_deletes_one() {
    let app = fixture::shipping().await;
    let ada = UserId::from_uuid(app.id("user.ada")).expect("a user id");
    let writer = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Shipping writer".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({ "demo-en": ["view", "edit"] })).expect("scopes"),
        })
        .await
        .expect("ada creates the token")
        .token;
    let world = method(&app, "world").await;

    let denied = app
        .as_user("eddie")
        .read_json("commerce_shipping_method_list", json!({}))
        .await
        .expect_err("eddie holds no commerce capability");
    let deleted = app
        .as_principal(Principal::mcp(writer, ada))
        .dispatch_json(
            "commerce_shipping_method_delete",
            json!({ "shipping_method": world["id"], "base_version": world["version"] }),
        )
        .await
        .expect("an edit token carries commerce.shipping.manage");
    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");

    assert_eq!(denied.kind, ErrorKind::PermissionDenied, "{denied:?}");
    assert_eq!(
        denied.to_json()["error"]["permission"],
        json!("commerce.shipping.view")
    );
    assert_eq!(deleted["handle"], json!("world"));
    let newest = &audit["items"][0];
    assert_eq!(
        [
            &newest["action"],
            &newest["actor"]["kind"],
            &newest["source"],
            &newest["code"],
        ],
        [
            &json!("DeleteShippingMethod"),
            &json!("token"),
            &json!("mcp"),
            &json!("commerce.shipping_method_deleted"),
        ]
    );
    assert_eq!(
        method_handles(&app, json!({})).await,
        ["postnl", "pickup", "dhl-eu"]
    );
}

#[laravel::test]
async fn each_method_check_refuses_with_its_path_and_key() {
    let app = fixture::shipping().await;
    let ada = app.as_user("ada");
    let required = |path: &str| json!({ "path": path, "key": "validation.required", "args": {}, "tier": "save" });
    let int_min = |path: &str, min: i64| json!({ "path": path, "key": "validation.intMin", "args": { "min": min }, "tier": "save" });
    let keyed =
        |path: &str, key: &str| json!({ "path": path, "key": key, "args": {}, "tier": "save" });

    let everything = ada
        .dispatch_json(
            "commerce_shipping_method_create",
            method_input(
                "postnl",
                &json!({
                    "names": { "en": "Post", "nl": " " },
                    "carrier": "",
                    "position": -1,
                    "max_weight_g": 0,
                    "countries": ["NL", "FR", "NL"],
                    "rates": {
                        "EUR": [
                            { "min_weight_g": 0, "amount": -1 },
                            { "min_weight_g": -5, "amount": 100 },
                            { "min_weight_g": 0, "amount": 200 },
                        ],
                        "CHF": [],
                    },
                    "free_from": { "JPY": 1000, "USD": -1 },
                }),
            ),
        )
        .await
        .expect_err("every field breaks a rule");
    let unknown = ada
        .dispatch_json(
            "commerce_shipping_method_create",
            method_input(
                "mars-post",
                &json!({ "market": "mars", "names": {}, "countries": ["FR", "FR"] }),
            ),
        )
        .await
        .expect_err("mars is no market");

    assert_eq!(
        problems(&everything),
        json!([
            keyed("handle", "commerce.handle.taken"),
            required("names.nl"),
            required("carrier"),
            int_min("position", 0),
            int_min("max_weight_g", 1),
            keyed("countries.1", "commerce.shippingMethod.country.notInMarket"),
            keyed("countries.2", "validation.duplicate"),
            keyed("rates.CHF", "commerce.shippingMethod.currency.notInMarket"),
            keyed("rates.CHF", "commerce.shippingMethod.rates.noBase"),
            int_min("rates.EUR.0.amount", 0),
            int_min("rates.EUR.1.min_weight_g", 0),
            keyed("rates.EUR.2.min_weight_g", "validation.duplicate"),
            keyed(
                "free_from.JPY",
                "commerce.shippingMethod.currency.notInMarket"
            ),
            int_min("free_from.USD", 0),
        ])
    );
    assert_eq!(
        problems(&unknown),
        json!([
            keyed("market", "commerce.shippingMethod.market.unknown"),
            required("names"),
            keyed("countries.1", "validation.duplicate"),
        ])
    );
}

#[laravel::test]
async fn an_update_that_moves_a_method_checks_the_rows_it_keeps_against_the_new_market() {
    let app = fixture::builder(|c| {
        fixture::configure_shipping(c);
        c.market(fixture::uk().countries(&["GB"]));
    })
    .build()
    .await;
    fixture::create_shipping_methods(&app).await;
    let postnl = method(&app, "postnl").await;
    let ada = app.as_user("ada");
    let keyed =
        |path: &str, key: &str| json!({ "path": path, "key": key, "args": {}, "tier": "save" });

    let kept = ada
        .dispatch_json(
            "commerce_shipping_method_update",
            json!({ "shipping_method": postnl["id"], "base_version": postnl["version"], "market": "uk" }),
        )
        .await
        .expect_err("NL, EUR and USD are not of uk");
    let moved = ada
        .dispatch_json(
            "commerce_shipping_method_update",
            json!({
                "shipping_method": postnl["id"],
                "base_version": postnl["version"],
                "market": "uk",
                "countries": ["GB"],
                "rates": { "GBP": [{ "min_weight_g": 0, "amount": 450 }] },
                "free_from": {},
            }),
        )
        .await
        .expect("every row is of uk");

    assert_eq!(
        problems(&kept),
        json!([
            keyed("countries.0", "commerce.shippingMethod.country.notInMarket"),
            keyed("rates.EUR", "commerce.shippingMethod.currency.notInMarket"),
            keyed("rates.USD", "commerce.shippingMethod.currency.notInMarket"),
            keyed(
                "free_from.EUR",
                "commerce.shippingMethod.currency.notInMarket"
            ),
        ])
    );
    assert_eq!(
        [
            &moved["market"],
            &moved["countries"],
            &moved["rates"],
            &moved["free_from"],
            &moved["version"],
        ],
        [
            &json!("uk"),
            &json!(["GB"]),
            &json!({ "GBP": [{ "min_weight_g": 0, "amount": 450 }] }),
            &json!({}),
            &json!(2),
        ]
    );
    assert_eq!(
        method_handles(&app, json!({ "market": "eu" })).await,
        ["pickup", "dhl-eu", "world"]
    );
}

#[laravel::test]
async fn an_update_writes_only_what_differs_and_clears_the_nullable_fields() {
    let app = fixture::shipping().await;
    let postnl = method(&app, "postnl").await;
    let ada = app.as_user("ada");

    // The same rows in another order are no change.
    let same = ada
        .dispatch_json(
            "commerce_shipping_method_update",
            json!({
                "shipping_method": postnl["id"],
                "base_version": postnl["version"],
                "carrier": "PostNL",
                "rates": {
                    "USD": [{ "min_weight_g": 0, "amount": 595 }],
                    "EUR": [
                        { "min_weight_g": 2000, "amount": 695 },
                        { "min_weight_g": 0, "amount": 495 },
                    ],
                },
            }),
        )
        .await
        .expect("nothing differs");
    let cleared = ada
        .dispatch_json(
            "commerce_shipping_method_update",
            json!({
                "shipping_method": postnl["id"],
                "base_version": postnl["version"],
                "carrier": null,
                "max_weight_g": null,
                "countries": [],
            }),
        )
        .await
        .expect("ada clears the carrier and maximum weight");
    let stale = ada
        .dispatch_json(
            "commerce_shipping_method_update",
            json!({ "shipping_method": postnl["id"], "base_version": postnl["version"], "position": 9 }),
        )
        .await
        .expect_err("the version moved on");

    assert_eq!(same, postnl);
    assert_eq!(
        [
            &cleared["carrier"],
            &cleared["max_weight_g"],
            &cleared["countries"],
            &cleared["version"],
        ],
        [&json!(null), &json!(null), &json!([]), &json!(2)]
    );
    assert_eq!(stale.kind, ErrorKind::StaleVersion, "{stale:?}");
}

#[laravel::test]
async fn the_reads_show_a_method_whole_and_find_methods_by_market_prefix_and_sort() {
    let app = fixture::shipping().await;
    let pickup = method(&app, "pickup").await;

    let got = app
        .as_user("ada")
        .read_json(
            "commerce_shipping_method_get",
            json!({ "shipping_method": pickup["id"] }),
        )
        .await
        .expect("ada gets pickup");

    let mut shown = got.clone();
    let fields = shown.as_object_mut().expect("an object");
    for volatile in ["id", "created_at", "updated_at"] {
        fields.remove(volatile);
    }
    assert_eq!(
        shown,
        json!({
            "handle": "pickup",
            "market": "eu",
            "names": { "en": "Pick up in store", "nl": "Afhalen in de winkel" },
            "carrier": null,
            "status": "active",
            "position": 1,
            "prices_include_tax": true,
            "max_weight_g": null,
            "countries": ["NL"],
            "rates": { "EUR": [{ "min_weight_g": 0, "amount": 0 }] },
            "free_from": {},
            "version": 1,
        })
    );
    assert_eq!(got["id"], pickup["id"]);
    assert_eq!(
        method_handles(&app, json!({})).await,
        ["postnl", "pickup", "dhl-eu", "world"]
    );
    assert_eq!(
        method_handles(&app, json!({ "sort": "position" })).await,
        ["postnl", "pickup", "dhl-eu", "world"]
    );
    assert_eq!(
        method_handles(&app, json!({ "sort": "handle" })).await,
        ["dhl-eu", "pickup", "postnl", "world"]
    );
    assert_eq!(
        method_handles(&app, json!({ "market": "uk" })).await,
        Vec::<String>::new()
    );
    assert_eq!(
        method_handles(&app, json!({ "q": "Afhalen" })).await,
        ["pickup"]
    );
    assert_eq!(
        method_handles(&app, json!({ "q": "afhalen" })).await,
        Vec::<String>::new()
    );
    assert_eq!(method_handles(&app, json!({ "q": "d" })).await, ["dhl-eu"]);
    let second = app
        .as_user("ada")
        .read_json(
            "commerce_shipping_method_list",
            json!({ "page": 2, "per_page": 3 }),
        )
        .await
        .expect("the second page");
    assert_eq!(
        [&second["total"], &second["items"][0]["handle"]],
        [&json!(4), &json!("world")]
    );
}

#[laravel::test]
async fn the_names_keep_the_order_they_were_given_in() {
    let app = fixture::shipping().await;

    let created = app
        .as_user("ada")
        .dispatch_json(
            "commerce_shipping_method_create",
            method_input(
                "collect",
                &json!({ "names": { "nl": "Ophalen", "en": "Collect" } }),
            ),
        )
        .await
        .expect("ada creates collect");
    let read = method(&app, "collect").await;

    for view in [&created, &read] {
        let locales: Vec<&str> = view["names"]
            .as_object()
            .expect("names")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(locales, ["nl", "en"], "{view}");
    }
}

/// The input of `commerce_shipping_quote` for market `eu`, NL, EUR and one `HO-RED`, with
/// `changes` merged in; a change to `null` leaves the field out.
async fn quote_input(app: &TestApp, changes: &Value) -> Value {
    let red = fixture::variant_id(app, "HO-RED").await;
    let mut input = json!({
        "market": "eu",
        "destination": { "country": "NL" },
        "currency": "EUR",
        "lines": [{ "variant": red, "quantity": 1 }],
    });
    let fields = input.as_object_mut().expect("an object");
    for (key, value) in changes.as_object().expect("an object") {
        if value.is_null() {
            fields.remove(key);
        } else {
            fields.insert(key.clone(), value.clone());
        }
    }
    input
}

/// The options ada gets from `commerce_shipping_quote` for [`quote_input`] with `changes`.
async fn quote(app: &TestApp, changes: Value) -> Vec<Value> {
    let input = quote_input(app, &changes).await;
    let quoted = app
        .as_user("ada")
        .read_json("commerce_shipping_quote", input)
        .await
        .expect("ada quotes the shipping");
    quoted["items"].as_array().expect("items").clone()
}

/// The option of the method `handle` in `options`.
fn option<'a>(options: &'a [Value], handle: &str) -> &'a Value {
    options
        .iter()
        .find(|option| option["method"] == handle)
        .unwrap_or_else(|| panic!("no option {handle}"))
}

/// The availability, amount, `free` and reason of the option of `handle` in `options`.
fn outcome(options: &[Value], handle: &str) -> Value {
    let option = option(options, handle);
    json!([
        option["available"],
        option["amount"],
        option["free"],
        option["reason"]
    ])
}

#[laravel::test]
async fn ac_ship_01_the_quote_lists_every_method_of_the_market_in_order() {
    let app = fixture::shipping().await;

    let options = quote(&app, json!({})).await;

    assert_eq!(
        options,
        [
            json!({ "method": "postnl", "name": "PostNL", "carrier": "PostNL",
                "available": true, "amount": 495, "currency": "EUR",
                "prices_include_tax": true, "free": false, "reason": null }),
            json!({ "method": "pickup", "name": "Pick up in store", "carrier": null,
                "available": true, "amount": 0, "currency": "EUR",
                "prices_include_tax": true, "free": false, "reason": null }),
            json!({ "method": "dhl-eu", "name": "DHL Europe", "carrier": "DHL",
                "available": false, "amount": null, "currency": "EUR",
                "prices_include_tax": true, "free": false, "reason": "country_not_served" }),
            json!({ "method": "world", "name": "Worldwide", "carrier": null,
                "available": false, "amount": null, "currency": "EUR",
                "prices_include_tax": true, "free": false, "reason": "inactive" }),
        ]
    );
}

#[laravel::test]
async fn ac_ship_02_five_hoodies_weigh_into_postnl_s_second_tier() {
    let app = fixture::shipping().await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let options = quote(
        &app,
        json!({ "lines": [{ "variant": red, "quantity": 5 }] }),
    )
    .await;

    assert_eq!(outcome(&options, "postnl"), json!([true, 695, false, null]));
}

#[laravel::test]
async fn ac_ship_03_six_hoodies_reach_postnl_s_free_from_amount() {
    let app = fixture::shipping().await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let options = quote(
        &app,
        json!({ "lines": [{ "variant": red, "quantity": 6 }] }),
    )
    .await;

    assert_eq!(outcome(&options, "postnl"), json!([true, 0, true, null]));
}

#[laravel::test]
async fn ac_ship_04_in_usd_postnl_has_its_own_price_and_pickup_has_none() {
    let app = fixture::shipping().await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let options = quote(
        &app,
        json!({ "currency": "USD", "lines": [{ "variant": red, "quantity": 5 }] }),
    )
    .await;

    assert_eq!(outcome(&options, "postnl"), json!([true, 595, false, null]));
    assert_eq!(option(&options, "postnl")["currency"], json!("USD"));
    assert_eq!(
        outcome(&options, "pickup"),
        json!([false, null, false, "no_price_in_currency"])
    );
}

#[laravel::test]
async fn ac_ship_05_twenty_three_hoodies_are_too_heavy_for_postnl() {
    let app = fixture::shipping().await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let options = quote(
        &app,
        json!({ "lines": [{ "variant": red, "quantity": 23 }] }),
    )
    .await;

    assert_eq!(
        outcome(&options, "postnl"),
        json!([false, null, false, "too_heavy"])
    );
    assert_eq!(outcome(&options, "pickup"), json!([true, 0, false, null]));
}

#[laravel::test]
async fn ac_ship_06_to_germany_only_dhl_serves_the_shipment() {
    let app = fixture::shipping().await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let options = quote(
        &app,
        json!({ "destination": { "country": "DE" }, "lines": [{ "variant": red, "quantity": 12 }] }),
    )
    .await;

    assert_eq!(
        outcome(&options, "dhl-eu"),
        json!([true, 1295, false, null])
    );
    for handle in ["postnl", "pickup"] {
        assert_eq!(
            outcome(&options, handle),
            json!([false, null, false, "country_not_served"]),
            "{handle}"
        );
    }
}

#[laravel::test]
async fn ac_ship_07_a_variant_without_weight_leaves_only_the_flat_method() {
    let app = fixture::shipping().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let ada = app.as_user("ada");
    let variant = ada
        .read_json("commerce_variant_get", json!({ "variant": red }))
        .await
        .expect("ada reads HO-RED");
    ada.dispatch_json(
        "commerce_variant_update",
        json!({ "variant": red, "base_version": variant["version"], "weight_g": null }),
    )
    .await
    .expect("ada clears HO-RED's weight");

    let options = quote(&app, json!({})).await;

    assert_eq!(
        outcome(&options, "postnl"),
        json!([false, null, false, "weight_unknown"])
    );
    assert_eq!(outcome(&options, "pickup"), json!([true, 0, false, null]));
}

#[laravel::test]
async fn ac_ship_08_in_gbp_neither_dutch_method_has_a_price() {
    let app = fixture::shipping().await;

    let options = quote(&app, json!({ "currency": "GBP" })).await;

    for handle in ["postnl", "pickup"] {
        assert_eq!(
            outcome(&options, handle),
            json!([false, null, false, "no_price_in_currency"]),
            "{handle}"
        );
    }
}

#[laravel::test]
async fn ac_ship_09_a_country_outside_the_market_is_refused() {
    let app = fixture::shipping().await;
    let input = quote_input(&app, &json!({ "destination": { "country": "FR" } })).await;

    let refused = app
        .as_user("ada")
        .read_json("commerce_shipping_quote", input)
        .await
        .expect_err("FR is no country of eu");

    assert_eq!(
        problems(&refused),
        json!([{ "path": "destination.country", "key": "commerce.shipping.countryNotInMarket",
            "args": {}, "tier": "save" }])
    );
}

#[laravel::test]
async fn ac_ship_14_a_token_without_prices_view_on_the_market_cannot_quote() {
    let app = fixture::shipping().await;
    let ada = UserId::from_uuid(app.id("user.ada")).expect("a user id");
    let reader = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Brand B reader".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({ "brand-b-en": ["view"] })).expect("scopes"),
        })
        .await
        .expect("ada creates the token")
        .token;
    let token = app.as_principal(Principal::mcp(reader, ada));
    let input = quote_input(&app, &json!({})).await;

    let methods = token
        .read_json("commerce_shipping_method_list", json!({}))
        .await
        .expect("a view token carries commerce.shipping.view");
    let denied = token
        .read_json("commerce_shipping_quote", input)
        .await
        .expect_err("brand-b-en is not a site of eu");

    assert_eq!(methods["total"], json!(4));
    assert_eq!(denied.kind, ErrorKind::PermissionDenied, "{denied:?}");
    assert_eq!(
        denied.to_json()["error"]["permission"],
        json!("commerce.prices.view")
    );
}

#[laravel::test]
async fn a_quote_for_a_site_names_each_method_in_the_site_s_locale() {
    let app = fixture::shipping().await;

    let dutch = quote(&app, json!({ "market": null, "site": "demo-nl" })).await;
    let english = quote(&app, json!({ "market": null, "site": "demo-en" })).await;

    assert_eq!(
        [
            &option(&dutch, "pickup")["name"],
            &option(&dutch, "postnl")["name"]
        ],
        [&json!("Afhalen in de winkel"), &json!("PostNL")]
    );
    assert_eq!(
        option(&english, "pickup")["name"],
        json!("Pick up in store")
    );
}

#[laravel::test]
async fn a_market_without_countries_quotes_no_country() {
    let app = fixture::taxes().await;
    let input = quote_input(&app, &json!({})).await;

    let refused = app
        .as_user("ada")
        .read_json("commerce_shipping_quote", input)
        .await
        .expect_err("eu delivers to no country");

    assert_eq!(
        problems(&refused)[0]["key"],
        json!("commerce.shipping.countryNotInMarket")
    );
}

#[laravel::test]
async fn a_goods_total_too_large_to_add_up_is_invalid_input() {
    let app = fixture::shipping().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    // Each line's amount fits in i64 minor units; their sum does not.
    let line = json!({ "variant": red, "quantity": i64::MAX / 1995 });
    let input = quote_input(&app, &json!({ "lines": [line, line] })).await;

    let refused = app
        .as_user("ada")
        .read_json("commerce_shipping_quote", input)
        .await
        .expect_err("the goods total leaves the range of i64");

    assert_eq!(refused.kind, ErrorKind::InvalidInput, "{refused:?}");
    let issue = &refused.to_json()["error"]["issues"][0];
    assert_eq!(
        json!([issue["pointer"], issue["code"]]),
        json!(["/lines/1/quantity", "range"])
    );
}

#[laravel::test]
async fn a_quote_without_a_price_names_only_the_lists_the_caller_may_view() {
    let app = fixture::storefront_booted(fixture::builder(|c| {
        fixture::configure_shipping(c);
        c.market(fixture::uk());
    }))
    .await;
    fixture::complete(&app).await;
    app.as_user("ada")
        .dispatch_json(
            "commerce_price_list_create",
            json!({
                "handle": "uk-retail",
                "name": "UK retail",
                "kind": "default",
                "base_currency": "GBP",
                "prices_include_tax": true,
                "markets": ["uk"],
            }),
        )
        .await
        .expect("ada creates uk-retail");
    let ada = UserId::from_uuid(app.id("user.ada")).expect("a user id");
    let reader = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Demo EN reader".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({ "demo-en": ["view"] })).expect("scopes"),
        })
        .await
        .expect("ada creates the token")
        .token;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    let input = quote_input(
        &app,
        &json!({ "lines": [{ "variant": blue, "quantity": 1 }] }),
    )
    .await;

    let everywhere = app
        .as_user("ada")
        .read_json("commerce_shipping_quote", input.clone())
        .await
        .expect_err("HO-BLUE has no price");
    let on_demo_en = app
        .as_principal(Principal::mcp(reader, ada))
        .read_json("commerce_shipping_quote", input)
        .await
        .expect_err("HO-BLUE has no price");

    assert_eq!(
        everywhere.to_json()["error"]["message"],
        json!(
            "There is no price. The lists passed over: retail (default): no_price, \
             uk-retail (default): not_in_market."
        )
    );
    assert_eq!(on_demo_en.kind, ErrorKind::NotFound, "{on_demo_en:?}");
    assert_eq!(
        on_demo_en.to_json()["error"]["message"],
        json!("There is no price. The lists passed over: retail (default): no_price.")
    );
}

#[laravel::test]
async fn a_weight_tier_with_an_unknown_field_is_invalid_input() {
    let app = fixture::shipping().await;
    let tier = json!({ "min_weight_g": 0, "amount": 495, "max_weight_g": 2000 });

    let refused = app
        .as_user("ada")
        .dispatch_json(
            "commerce_shipping_method_create",
            method_input("bpost", &json!({ "rates": { "EUR": [tier] } })),
        )
        .await
        .expect_err("a tier has no max_weight_g");

    assert_eq!(refused.kind, ErrorKind::InvalidInput, "{refused:?}");
    let issue = &refused.to_json()["error"]["issues"][0];
    assert_eq!(
        json!([issue["pointer"], issue["code"]]),
        json!(["/rates/EUR/0/max_weight_g", "unknown_field"])
    );
}
