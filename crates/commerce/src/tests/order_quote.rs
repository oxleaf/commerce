//! A checkout prices a guest cart for a real destination. A pending order keeps that price.

use std::time::Duration;

use oxleaf::ErrorKind;
use oxleaf::action::Principal;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::ac_cart::{managed, rows, set_prices};
use super::ac_orders::{
    add, input, ok, order, place, placed, publish, request, review, set_price, set_stock, shop,
    shop_configure,
};
use super::fixture;
use crate::Commerce;

const SITE: &str = "demo-en";

async fn cart(app: &TestApp, cookie: &str) -> Value {
    ok(&request(app, SITE, cookie, "GET", "", Value::Null).await)
}

async fn confirm(app: &TestApp, cookie: &str) -> String {
    let checked = ok(&review(app, SITE, cookie, input()).await);
    checked["confirmation"]
        .as_str()
        .expect("confirmation")
        .to_owned()
}

async fn nl_rate(app: &TestApp) -> Value {
    let ada = app.as_user("ada");
    let zones = ada
        .read_json("commerce_tax_zone_list", json!({"q":"nl"}))
        .await
        .expect("zones");
    let rates = ada
        .read_json(
            "commerce_tax_rate_list",
            json!({
                "zone":zones["items"][0]["id"], "category":"standard"
            }),
        )
        .await
        .expect("rates");
    rates["items"][0].clone()
}

#[laravel::test]
async fn ac_order_01_review_prices_goods_and_delivery_without_reserving_stock_or_placing() {
    let app = shop().await;
    set_stock(&app, json!(3)).await;
    let cookie = add(&app, SITE, 1).await;
    let before = cart(&app, &cookie).await;
    let checked = ok(&review(&app, SITE, &cookie, input()).await);
    let calc = &checked["cart"]["calculation"];
    assert_eq!(calc["goods"]["gross"], 1995);
    assert_eq!(calc["shipping"]["gross"], 495);
    assert_eq!(calc["estimated"], false);
    assert_eq!(checked["currency"], "EUR");
    assert_eq!(checked["net"], 2058);
    assert_eq!(checked["tax"], 432);
    assert_eq!(checked["gross"], 2490);
    assert!(checked["confirmation"].is_string());
    assert!(checked["cart"]["lines"][0].get("stock").is_none());
    assert_eq!(cart(&app, &cookie).await, before);
    assert_eq!(before["lines"][0]["quantity"], 1);
    let red = fixture::variant_id(&app, "HO-RED").await;
    let variant = app
        .as_user("ada")
        .read_json("commerce_variant_get", json!({"variant":red}))
        .await
        .expect("stock");
    assert_eq!(variant["stock"], 3);
    assert_eq!(rows(&app, "commerce_orders").await, 0);
    assert_eq!(rows(&app, "commerce_order_sequences").await, 0);
}

#[laravel::test]
async fn ac_order_04_a_guest_must_choose_an_available_method_for_an_actual_destination() {
    let app = shop().await;
    let cookie = add(&app, SITE, 1).await;
    let mut no_delivery = input();
    no_delivery["same_as_billing"] = json!(false);
    let mut no_method = input();
    no_method.as_object_mut().unwrap().remove("shipping_method");
    let mut france = input();
    france["billing"]["country"] = json!("FR");
    let mut germany = input();
    germany["billing"]["country"] = json!("DE");
    let mut inactive = input();
    inactive["billing"]["country"] = json!("US");
    inactive["shipping_method"] = json!("world");
    for details in [no_delivery, no_method, france, germany, inactive] {
        let response = review(&app, SITE, &cookie, details).await;
        assert_eq!(response.status, 422, "{}", response.text());
        assert!(response.json().get("confirmation").is_none());
    }
    assert_eq!(rows(&app, "commerce_orders").await, 0);
    assert_eq!(cart(&app, &cookie).await["lines"][0]["quantity"], 1);
}

async fn remove_price(app: &TestApp) {
    let red = fixture::variant_id(app, "HO-RED").await;
    set_prices(
        app,
        json!([
            {"variant":red,"currency":"EUR","min_quantity":1,"amount":null},
            {"variant":red,"currency":"EUR","min_quantity":10,"amount":null}
        ]),
    )
    .await;
}

#[laravel::test]
async fn ac_order_05_a_cart_must_still_be_current_complete_and_buyable() {
    let app = shop_configure(|settings| {
        settings.market(fixture::uk().tax_origin("GB").countries(&["GB"]));
    })
    .await;
    let cookie = add(&app, SITE, 1).await;
    for absent in ["", "commerce_cart_eu=invalid"] {
        assert_eq!(review(&app, SITE, absent, input()).await.status, 404);
    }
    let mut uk = input();
    uk["billing"]["country"] = json!("GB");
    assert_eq!(review(&app, "brand-b-en", &cookie, uk).await.status, 404);
    app.clock().advance(Duration::from_hours(30 * 24));
    assert_eq!(review(&app, SITE, &cookie, input()).await.status, 404);
    let app = shop().await;
    let cookie = add(&app, SITE, 1).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let path = format!("/lines/{red}");
    ok(&request(&app, SITE, &cookie, "DELETE", &path, Value::Null).await);
    assert_eq!(review(&app, SITE, &cookie, input()).await.status, 422);
    ok(&request(
        &app,
        SITE,
        &cookie,
        "POST",
        "/lines",
        json!({"variant":red}),
    )
    .await);
    let confirmation = confirm(&app, &cookie).await;
    let blocked = async || {
        let response = place(&app, SITE, &cookie, &confirmation).await;
        assert!(matches!(response.status, 409 | 422), "{}", response.text());
        assert_eq!(review(&app, SITE, &cookie, input()).await.status, 422);
        assert_eq!(rows(&app, "commerce_orders").await, 0);
        assert_eq!(rows(&app, "commerce_cart_lines").await, 1);
    };
    publish(&app, "leaf_unpublish", SITE).await;
    blocked().await;
    publish(&app, "leaf_publish", SITE).await;
    set_stock(&app, json!(0)).await;
    blocked().await;
    set_stock(&app, json!(3)).await;
    remove_price(&app).await;
    blocked().await;
    set_price(&app, 1995).await;
    let rate = nl_rate(&app).await;
    app.as_user("ada")
        .dispatch_json(
            "commerce_tax_rate_delete",
            json!({
                "tax_rate":rate["id"], "base_version":rate["version"]
            }),
        )
        .await
        .expect("delete rate");
    blocked().await;
    ok(&request(&app, SITE, &cookie, "DELETE", &path, Value::Null).await);
    assert_eq!(rows(&app, "commerce_cart_lines").await, 0);
}

#[laravel::test]
async fn ac_order_14_pricing_sku_delivery_and_tax_are_frozen_at_placement() {
    let app = shop().await;
    let original = placed(&app, 1).await;
    let ada = app.as_user("ada");
    set_price(&app, 2100).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let variant = ada
        .read_json("commerce_variant_get", json!({"variant":red}))
        .await
        .expect("variant");
    ada.dispatch_json(
        "commerce_variant_update",
        json!({
            "variant":red,"base_version":variant["version"],"sku":"CHANGED"
        }),
    )
    .await
    .expect("rename SKU");
    let methods = ada
        .read_json("commerce_shipping_method_list", json!({"q":"postnl"}))
        .await
        .expect("methods");
    let postnl = &methods["items"][0];
    ada.dispatch_json(
        "commerce_shipping_method_update",
        json!({
            "shipping_method":postnl["id"], "base_version":postnl["version"],
            "rates":{"EUR":[{"min_weight_g":0,"amount":999}]},
            "free_from":{},"names":{"en":"Changed delivery"}
        }),
    )
    .await
    .expect("change shipping");
    let rate = nl_rate(&app).await;
    ada.dispatch_json(
        "commerce_tax_rate_update",
        json!({
            "tax_rate":rate["id"],"base_version":rate["version"],"rate":"22"
        }),
    )
    .await
    .expect("change VAT");
    let frozen = order(&app, original["number"].as_str().unwrap()).await;
    assert_eq!(frozen, original);
    let line = &frozen["lines"][0];
    assert_eq!(line["sku"], "HO-RED");
    assert_eq!(line["unit_price"], 1995);
    assert_eq!(line.get("derivation"), Some(&Value::Null));
    assert_eq!(frozen["net"], 2058);
    assert_eq!(frozen["tax"], 432);
    assert_eq!(frozen["gross"], 2490);
    assert_eq!(frozen["shipping_method"]["name"], "PostNL");
    assert_eq!(frozen["taxes"]["shipping"]["gross"], 495);
    assert_eq!(frozen["taxes"]["shipping"]["tax"], 86);
    assert_eq!(frozen["taxes"]["lines"][0]["tax"], 346);
    assert_eq!(frozen["taxes"]["lines"][0]["rate"], "21");
}

#[laravel::test]
async fn ac_order_15_derived_lines_keep_the_original_exchange_rate_and_currency() {
    let app = shop().await;
    let cookie = add(&app, SITE, 1).await;
    ok(&request(&app, SITE, &cookie, "PATCH", "", json!({"currency":"USD"})).await);
    let confirmation = confirm(&app, &cookie).await;
    let receipt = ok(&place(&app, SITE, &cookie, &confirmation).await);
    app.as_user("ada")
        .dispatch_json(
            "commerce_exchange_rate_set",
            json!({
                "base":"EUR","quote":"USD","rate":"1.20","pinned":true
            }),
        )
        .await
        .expect("replace the current rate");
    let frozen = order(&app, receipt["number"].as_str().unwrap()).await;
    assert_eq!(frozen["currency"], "USD");
    assert_eq!(frozen["gross"], 2794);
    assert_eq!(frozen["taxes"]["shipping"]["gross"], 595);
    let line = &frozen["lines"][0];
    assert_eq!(line["unit_price"], 2199);
    let derived = &line["derivation"];
    assert_eq!(
        derived["base_amount"],
        json!({"amount":1995,"currency":"EUR"})
    );
    assert_eq!(derived["rate"], "1.0832");
    assert_eq!(derived["rate_source"], "provider:ecb");
    assert_eq!(derived["rate_observed_at"], "2026-12-08T00:00:00Z");
}

#[laravel::test]
async fn ac_order_23_an_awaiting_order_locks_the_cart_until_payment() {
    let app = shop().await;
    let cookie = add(&app, SITE, 1).await;
    let first = confirm(&app, &cookie).await;
    let other = confirm(&app, &cookie).await;
    let receipt = ok(&place(&app, SITE, &cookie, &first).await);
    assert_eq!(place(&app, SITE, &cookie, &other).await.status, 409);
    let ada = app.as_user("ada");
    let active = managed(&app).await;
    let id = &active["id"];
    let detail = ada
        .read_json("commerce_cart_get", json!({"cart":id}))
        .await
        .expect("the pending cart");
    let original = cart(&app, &cookie).await;
    assert_eq!(original["locked"], true);
    assert_eq!(original["calculation"]["total"]["gross"], 2490);
    assert_eq!(detail["cart"], original);
    set_price(&app, 2100).await;
    set_stock(&app, json!(0)).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let path = format!("/lines/{red}");
    for (method, suffix, body) in [
        ("POST", "/lines", json!({"variant":red})),
        ("PATCH", &path[..], json!({"quantity":3})),
        ("DELETE", &path[..], Value::Null),
        ("PATCH", "", json!({"currency":"USD"})),
        ("POST", "/refresh", Value::Null),
        ("DELETE", "", Value::Null),
    ] {
        let response = request(&app, SITE, &cookie, method, suffix, body).await;
        assert_eq!(response.status, 409, "{}", response.text());
    }
    let staff = ada
        .dispatch_json(
            "commerce_cart_update",
            json!({
                "cart":id,"base_version":detail["version"],"change":{"type":"remove","variant":red}
            }),
        )
        .await
        .expect_err("the pending order locks the cart for staff too");
    assert_eq!(staff.kind, ErrorKind::Conflict);
    assert_eq!(cart(&app, &cookie).await, original);
    let number = receipt["number"].as_str().expect("number");
    let pending = order(&app, number).await;
    app.as_principal(Principal::extension::<Commerce>())
        .dispatch_json(
            "commerce_order_payment_confirm",
            json!({"order":pending["id"]}),
        )
        .await
        .expect("payment confirmation");
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    assert_eq!(rows(&app, "commerce_cart_lines").await, 0);
    assert_eq!(cart(&app, &cookie).await["lines"], json!([]));
    let paid = order(&app, number).await;
    assert_eq!(paid["status"], "paid");
    assert_eq!(paid["gross"], 2490);
    assert_eq!(paid["lines"], pending["lines"]);
}

#[laravel::test]
async fn pruning_waits_for_the_order_transition_even_if_the_cart_deadline_has_passed() {
    let app = shop().await;
    let cookie = add(&app, SITE, 1).await;
    let reviewed = confirm(&app, &cookie).await;
    ok(&place(&app, SITE, &cookie, &reviewed).await);
    // An unattended payment scheduler may leave an awaiting order past the visitor deadline.
    app.clock().advance(Duration::from_hours(30 * 24));
    let prune = app.command(&["commerce:carts-prune"]).await;
    assert_eq!(prune.exit_code, 0, "{prune:?}");
    assert_eq!(rows(&app, "commerce_carts").await, 1);
    assert_eq!(rows(&app, "commerce_cart_lines").await, 1);
    assert_eq!(cart(&app, &cookie).await["locked"], true);
    assert_eq!(managed(&app).await["site"], SITE);
}

#[laravel::test]
async fn pruning_locks_expired_carts_in_order_then_rechecks_pending_orders() {
    let app = shop().await;
    let pending = add(&app, SITE, 1).await;
    let reviewed = confirm(&app, &pending).await;
    ok(&place(&app, SITE, &pending, &reviewed).await);
    let expired = add(&app, SITE, 2).await;
    app.clock().advance(Duration::from_hours(30 * 24));

    let queries = fixture::Queries::listen(&app).await;
    let (result, sql) = queries
        .during(async || app.command(&["commerce:carts-prune"]).await)
        .await;
    assert_eq!(result.exit_code, 0, "{result:?}");
    let statements: Vec<_> = sql
        .iter()
        .filter(|query| query.contains("commerce_carts"))
        .map(|query| query.to_ascii_lowercase())
        .collect();
    let [lock, delete] = statements.as_slice() else {
        panic!("one lock query before the delete: {statements:?}");
    };
    assert!(
        lock.contains("select")
            && lock.contains("visitor_changed_at")
            && lock.contains("order by")
            && lock.contains("id"),
        "{lock}"
    );
    if app.db() == oxleaf::testing::Db::Postgres {
        assert!(lock.contains("for update"), "{lock}");
    }
    assert!(
        delete.contains("delete")
            && delete.contains("visitor_changed_at")
            && delete.contains("commerce_orders"),
        "{delete}"
    );
    assert_eq!(rows(&app, "commerce_carts").await, 1);
    assert_eq!(rows(&app, "commerce_cart_lines").await, 1);
    assert_eq!(cart(&app, &pending).await["locked"], true);
    assert_eq!(cart(&app, &expired).await["lines"], json!([]));
}
