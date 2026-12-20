//! Guest cart acceptance tests through the shop's JSON routes and Oxleaf's dispatcher.

use std::time::Duration;

use laravel::db;
use laravel::str::Uuid;
use oxleaf::ErrorKind;
use oxleaf::action::Principal;
use oxleaf::auth::CreateToken;
use oxleaf::id::{LeafId, UserId};
use oxleaf::site::SiteRegistry;
use oxleaf::testing::seed::By;
use oxleaf::testing::{TestApp, TestResponse};
use serde_json::{Value, json};

use super::fixture;
use crate::{Commerce, Market};

const EN: &str = "demo-en";
const NL: &str = "demo-nl";
const COOKIE: &str = "commerce_cart_eu";

fn market() -> Market {
    fixture::eu()
        .tax_origin("NL")
        .countries(&["NL", "BE", "DE", "US"])
}

fn estimates() -> Market {
    market()
        .default_country("NL")
        .preferred_shipping_method("NL", "postnl")
}

pub(crate) async fn publish(app: &TestApp, action: &str, site: &str) {
    let leaf = LeafId::from_uuid(app.id("product.hoodie")).expect("hoodie");
    let head = app
        .storage()
        .head(leaf, site)
        .await
        .expect("read head")
        .expect("on site");
    app.as_user("ada")
        .dispatch_json(
            action,
            json!({
                "leaf": leaf, "site": site, "base_version": head.version
            }),
        )
        .await
        .expect("change publication");
}

async fn shop_with(eu: Market) -> TestApp {
    let app = fixture::storefront_booted(fixture::builder(move |c| {
        fixture::configure_taxes_with(c, eu);
    }))
    .await;
    fixture::complete(&app).await;
    fixture::tax_zones(&app).await;
    fixture::create_shipping_methods(&app).await;
    publish(&app, "leaf_publish", EN).await;
    app
}

async fn shop() -> TestApp {
    shop_with(estimates()).await
}

pub(crate) fn host(app: &TestApp, site: &str) -> String {
    app.resolve::<SiteRegistry>()
        .site(site)
        .expect("a site")
        .host_key()
        .to_owned()
}

fn cookie(response: &TestResponse) -> Option<&str> {
    response
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, value)| value.as_str())
        .find(|value| value.starts_with("commerce_cart_eu="))
}

pub(crate) fn pair(response: &TestResponse) -> &str {
    cookie(response)
        .expect("the response sets the cart cookie")
        .split(';')
        .next()
        .expect("cookie pair")
}

/// Send only the cart cookie. A new Laravel session must not lose the visitor's cart.
pub(crate) async fn request(
    app: &TestApp,
    site: &str,
    cookie: &str,
    method: &str,
    suffix: &str,
    body: Value,
) -> TestResponse {
    let mut request = app
        .request(method, &format!("/commerce/{site}/cart{suffix}"))
        .host(&host(app, site))
        .header("accept", "application/json")
        .header("sec-fetch-site", "same-origin");
    if !cookie.is_empty() {
        request = request.header("cookie", cookie);
    }
    if !body.is_null() {
        request = request.json(body);
    }
    request.send().await
}

pub(crate) fn ok(response: &TestResponse) -> Value {
    assert_eq!(response.status, 200, "{}", response.text());
    response.json()
}

async fn get(app: &TestApp, cookie: &str) -> Value {
    ok(&request(app, EN, cookie, "GET", "", Value::Null).await)
}

async fn change(app: &TestApp, cookie: &str, choices: Value) -> Value {
    ok(&request(app, EN, cookie, "PATCH", "", choices).await)
}

async fn add(app: &TestApp, quantity: i64) -> TestResponse {
    let id = fixture::variant_id(app, "HO-RED").await;
    let response = request(
        app,
        EN,
        "",
        "POST",
        "/lines",
        json!({
            "variant": id, "quantity": quantity
        }),
    )
    .await;
    ok(&response);
    response
}

pub(crate) async fn rows(app: &TestApp, table: &'static str) -> u64 {
    app.scope(async || db::table(table).count().await)
        .await
        .expect("count rows")
}

pub(crate) async fn set_stock(app: &TestApp, stock: Value) {
    set_stock_for(app, "HO-RED", stock).await;
}

pub(crate) async fn set_stock_for(app: &TestApp, sku: &str, stock: Value) {
    let id = fixture::variant_id(app, sku).await;
    let ada = app.as_user("ada");
    let current = ada
        .read_json("commerce_variant_get", json!({"variant": id}))
        .await
        .expect("variant");
    ada.dispatch_json(
        "commerce_variant_update",
        json!({
            "variant": id, "base_version": current["version"], "stock": stock
        }),
    )
    .await
    .expect("set stock");
}

pub(crate) async fn set_prices(app: &TestApp, prices: Value) {
    let ada = app.as_user("ada");
    let lists = ada
        .read_json("commerce_price_list_list", json!({"q": "retail"}))
        .await
        .expect("lists");
    ada.dispatch_json(
        "commerce_prices_set",
        json!({
            "price_list": lists["items"][0]["id"], "prices": prices
        }),
    )
    .await
    .expect("prices set");
}

#[laravel::test]
async fn ac_cart_01_get_is_empty_without_persistence_or_cookies_on_a_product_page() {
    let (app, _) = fixture::storefront().await;
    let view = get(&app, "").await;
    assert_eq!(view["currency"], "EUR");
    assert_eq!(view["lines"], json!([]));
    assert_eq!(view.get("destination"), Some(&Value::Null));
    assert_eq!(view.get("calculation"), Some(&Value::Null));
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    let red = fixture::variant_id(&app, "TEE-RED").await;
    let first = request(&app, EN, "", "POST", "/lines", json!({"variant":red})).await;
    ok(&first);
    let page = app
        .request("GET", "/tee")
        .site(EN)
        .header("cookie", pair(&first))
        .send()
        .await;
    assert_eq!(page.status, 200);
    assert_eq!(page.header("set-cookie"), None);
    assert!(page.json()["data"]["commerce"].get("cart").is_none());
}

#[laravel::test]
async fn ac_cart_02_add_combines_lines_and_set_reprices_the_quantity_tier() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let first = request(&app, EN, "", "POST", "/lines", json!({"variant": red})).await;
    assert_eq!(ok(&first)["lines"][0]["quantity"], 1);
    let cookie = pair(&first);
    let more = request(
        &app,
        EN,
        cookie,
        "POST",
        "/lines",
        json!({"variant":red, "quantity":9}),
    )
    .await;
    let view = ok(&more);
    assert_eq!(
        view["lines"],
        json!([{
            "variant": red, "quantity":10, "unit_price":1750, "amount":17500, "prices_include_tax":true
        }])
    );
    assert_eq!(rows(&app, "commerce_cart_lines").await, 1);
    ok(&request(
        &app,
        EN,
        cookie,
        "PATCH",
        &format!("/lines/{red}"),
        json!({"quantity":2}),
    )
    .await);
    let line = &get(&app, cookie).await["lines"][0];
    assert_eq!(
        json!([line["quantity"], line["unit_price"], line["amount"]]),
        json!([2, 1995, 3990])
    );
}

#[laravel::test]
async fn ac_cart_03_removing_a_line_and_deleting_the_cart_forgets_its_choices() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let added = add(&app, 1).await;
    let cookie = pair(&added);
    let path = format!("/lines/{red}");
    let removed = request(&app, EN, cookie, "DELETE", &path, Value::Null).await;
    assert_eq!(ok(&removed)["lines"], json!([]));
    let missing = request(&app, EN, cookie, "PATCH", &path, json!({"quantity":2})).await;
    assert_eq!(missing.status, 404);
    ok(&request(&app, EN, cookie, "POST", "/lines", json!({"variant":red})).await);
    change(&app, cookie, json!({"currency":"USD"})).await;
    let cleared = request(&app, EN, cookie, "DELETE", "", Value::Null).await;
    assert_eq!(ok(&cleared)["currency"], "EUR");
    assert!(
        self::cookie(&cleared)
            .expect("expired cookie")
            .contains("Max-Age=0")
    );
    assert_eq!(rows(&app, "commerce_cart_lines").await, 0);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    assert_eq!(get(&app, cookie).await["lines"], json!([]));
}

#[laravel::test]
async fn ac_cart_04_the_currency_is_a_market_choice_even_before_the_first_line() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let first = request(&app, EN, "", "PATCH", "", json!({"currency":"USD"})).await;
    assert_eq!(ok(&first)["currency"], "USD");
    let cookie = pair(&first);
    let line = request(&app, EN, cookie, "POST", "/lines", json!({"variant":red})).await;
    assert_eq!(ok(&line)["lines"][0]["unit_price"], 2199);
    assert_eq!(
        change(&app, cookie, json!({"currency":"EUR"})).await["lines"][0]["amount"],
        1995
    );
    let foreign = request(&app, EN, cookie, "PATCH", "", json!({"currency":"CHF"})).await;
    assert_eq!(foreign.status, 422);
    let view = get(&app, cookie).await;
    assert_eq!(view["currency"], "EUR");
    assert_eq!(view["lines"][0]["amount"], 1995);
}

#[laravel::test]
async fn ac_cart_05_get_uses_the_current_price_without_writing_or_explaining_it() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let first = add(&app, 1).await;
    assert_eq!(first.json()["lines"][0]["amount"], 1995);
    let before = managed(&app).await;
    set_prices(
        &app,
        json!([{"variant":red,"currency":"EUR","amount":2100}]),
    )
    .await;
    let view = get(&app, pair(&first)).await;
    assert_eq!(view["lines"][0]["amount"], 2100);
    assert_eq!(managed(&app).await["version"], before["version"]);
    for private in [
        "retail",
        "dealers",
        "1.0832",
        "skipped",
        "token",
        "digest",
        "price_list",
    ] {
        assert!(!view.to_string().contains(private), "{view}");
    }
}

pub(crate) async fn managed(app: &TestApp) -> Value {
    let carts = app
        .as_user("ada")
        .read_json("commerce_cart_list", json!({}))
        .await
        .expect("active carts");
    carts["items"][0].clone()
}

#[laravel::test]
async fn ac_cart_07_a_cart_checks_combined_stock_without_reserving_it() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    set_stock(&app, json!(3)).await;
    let first = add(&app, 2).await;
    let cookie = pair(&first);
    for failure in [
        request(
            &app,
            EN,
            cookie,
            "POST",
            "/lines",
            json!({"variant":red,"quantity":2}),
        )
        .await,
        request(
            &app,
            EN,
            cookie,
            "PATCH",
            &format!("/lines/{red}"),
            json!({"quantity":4}),
        )
        .await,
    ] {
        assert_eq!(failure.status, 422, "{}", failure.text());
        assert_eq!(
            failure.json()["error"]["problems"][0]["key"],
            "commerce.cart.insufficientStock"
        );
    }
    assert_eq!(get(&app, cookie).await["lines"][0]["quantity"], 2);
    assert_eq!(add(&app, 3).await.json()["lines"][0]["quantity"], 3);
    let stored = app
        .as_user("ada")
        .read_json("commerce_variant_get", json!({"variant":red}))
        .await
        .expect("variant");
    assert_eq!(stored["stock"], 3);
    set_stock(&app, Value::Null).await;
    assert_eq!(add(&app, 10).await.json()["lines"][0]["quantity"], 10);
}

#[laravel::test]
async fn ac_cart_08_bad_quantities_and_client_prices_never_write() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    for body in [
        json!({"variant":red,"quantity":0}),
        json!({"variant":red,"quantity":-1}),
        json!({"variant":red,"quantity":"2"}),
        json!({"variant":red,"quantity":i64::MAX}),
        json!({"variant":red,"price":1}),
    ] {
        let response = request(&app, EN, "", "POST", "/lines", body).await;
        assert!(matches!(response.status, 400 | 422), "{}", response.text());
        assert!(cookie(&response).is_none());
    }
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    let first = add(&app, 1).await;
    let failed = request(
        &app,
        EN,
        pair(&first),
        "POST",
        "/lines",
        json!({"variant":red,"quantity":i64::MAX}),
    )
    .await;
    assert_eq!(failed.status, 400);
    assert_eq!(get(&app, pair(&first)).await["lines"][0]["quantity"], 1);
}

#[laravel::test]
async fn ac_cart_09_only_sellable_variants_with_a_price_can_be_added() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    let add_line =
        async |variant| request(&app, EN, "", "POST", "/lines", json!({"variant":variant})).await;
    let unknown = add_line(Uuid::nil()).await;
    assert_eq!(unknown.status, 422);
    assert_eq!(
        unknown.json()["error"]["problems"][0]["key"],
        "commerce.cart.unavailable"
    );
    let missing = add_line(blue).await;
    assert_eq!(missing.status, 422);
    assert_eq!(
        missing.json()["error"]["problems"][0]["key"],
        "commerce.cart.noPrice"
    );
    app.as_user("ada")
        .dispatch_json(
            "commerce_variant_update",
            json!({
                "variant":blue,"base_version":1,"status":"inactive"
            }),
        )
        .await
        .expect("deactivate blue");
    publish(&app, "leaf_unpublish", EN).await;
    assert_eq!(add_line(red).await.json(), unknown.json());
    publish(&app, "leaf_publish", EN).await;
    assert_eq!(add_line(blue).await.json(), unknown.json());
    assert_eq!(rows(&app, "commerce_cart_lines").await, 0);
}

#[laravel::test]
async fn ac_cart_10_refresh_removes_invalid_lines_and_reprices_after_reducing_stock() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let first = add(&app, 10).await;
    let refresh =
        async |cookie: &str| ok(&request(&app, EN, cookie, "POST", "/refresh", Value::Null).await);
    set_stock(&app, json!(3)).await;
    let adjusted = refresh(pair(&first)).await;
    assert_eq!(
        adjusted["changes"],
        json!([{"variant":red,"from":10,"to":3,"reason":"stock"}])
    );
    let line = &adjusted["lines"][0];
    assert_eq!(
        json!([line["quantity"], line["unit_price"], line["amount"]]),
        json!([3, 1995, 5985])
    );
    set_stock(&app, json!(0)).await;
    let removed = refresh(pair(&first)).await;
    assert_eq!(removed["lines"], json!([]));
    assert_eq!(
        removed["changes"],
        json!([{"variant":red,"from":3,"to":0,"reason":"stock"}])
    );
    set_stock(&app, Value::Null).await;
    let second = add(&app, 1).await;
    publish(&app, "leaf_unpublish", EN).await;
    let gone = refresh(pair(&second)).await;
    assert_eq!(gone["lines"], json!([]));
    assert_eq!(
        gone["changes"],
        json!([{"variant":red,"from":1,"to":0,"reason":"unavailable"}])
    );
    publish(&app, "leaf_publish", EN).await;
    let third = add(&app, 1).await;
    set_prices(
        &app,
        json!([
            {"variant":red,"currency":"EUR","min_quantity":1,"amount":null},
            {"variant":red,"currency":"EUR","min_quantity":10,"amount":null}
        ]),
    )
    .await;
    let unpriced = refresh(pair(&third)).await;
    assert_eq!(unpriced["lines"], json!([]));
    assert_eq!(
        unpriced["changes"],
        json!([{"variant":red,"from":1,"to":0,"reason":"no_price"}])
    );
}

fn options(calculation: &Value) -> Vec<Value> {
    calculation["options"]
        .as_array()
        .expect("shipping options")
        .iter()
        .map(|option| json!([option["method"], option["amount"]]))
        .collect()
}

#[laravel::test]
async fn ac_cart_11_estimates_leave_the_actual_choices_unset() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let view = get(&app, pair(&first)).await;
    let calc = &view["calculation"];
    assert_eq!(view.get("destination"), Some(&Value::Null));
    assert_eq!(view.get("shipping_method"), Some(&Value::Null));
    assert_eq!(calc["goods"], json!({"net":1649,"tax":346,"gross":1995}));
    assert_eq!(
        options(calc),
        [json!(["postnl", 495]), json!(["pickup", 0])]
    );
    assert_eq!(
        json!([
            calc["country"],
            calc["method"],
            calc["estimated"],
            calc["total"]["gross"]
        ]),
        json!(["NL", "postnl", true, 2490])
    );
}

#[laravel::test]
async fn ac_cart_12_selected_shipping_is_taxed_and_a_threshold_can_make_it_free() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let cookie = pair(&first);
    let view = change(
        &app,
        cookie,
        json!({"destination":{"country":"NL"},"shipping_method":"postnl"}),
    )
    .await;
    let calc = &view["calculation"];
    assert_eq!(calc["estimated"], false);
    assert_eq!(calc["total"], json!({"net":2058,"tax":432,"gross":2490}));
    let path = format!("/lines/{}", fixture::variant_id(&app, "HO-RED").await);
    let ten = ok(&request(&app, EN, cookie, "PATCH", &path, json!({"quantity":10})).await);
    assert_eq!(ten["calculation"]["shipping"]["gross"], 0);
    assert_eq!(ten["calculation"]["total"]["gross"], 17500);
    ok(&request(&app, EN, cookie, "PATCH", &path, json!({"quantity":1})).await);
    let pickup = change(&app, cookie, json!({"shipping_method":"pickup"})).await;
    assert_eq!(pickup["calculation"]["total"]["gross"], 1995);
}

#[laravel::test]
async fn ac_cart_13_moving_country_invalidates_an_inapplicable_choice() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let cookie = pair(&first);
    change(
        &app,
        cookie,
        json!({"destination":{"country":"NL"},"shipping_method":"postnl"}),
    )
    .await;
    let view = change(&app, cookie, json!({"destination":{"country":"DE"}})).await;
    let calc = &view["calculation"];
    assert_eq!(calc["goods"], json!({"net":1649,"tax":313,"gross":1962}));
    assert_eq!(options(calc), [json!(["dhl-eu", 895])]);
    assert_eq!(view["shipping_method"], Value::Null);
    assert_eq!(view["changes"][0]["reason"], "shipping_method_unavailable");
    assert_eq!(calc["total"], Value::Null);
    for body in [
        json!({"shipping_method":"postnl"}),
        json!({"destination":{"country":"FR"}}),
    ] {
        let failure = request(&app, EN, cookie, "PATCH", "", body).await;
        assert_eq!(failure.status, 422);
        assert_eq!(get(&app, cookie).await["destination"]["country"], "DE");
    }
}

#[laravel::test]
async fn ac_cart_14_missing_shipping_or_tax_keeps_the_grand_total_unknown() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let cookie = pair(&first);
    let us = change(&app, cookie, json!({"destination":{"country":"US"}})).await;
    assert_eq!(us["calculation"]["options"], json!([]));
    assert_eq!(us["calculation"]["total"], Value::Null);
    let ada = app.as_user("ada");
    let zones = ada
        .read_json("commerce_tax_zone_list", json!({"q":"nl"}))
        .await
        .expect("zones");
    let rates = ada
        .read_json(
            "commerce_tax_rate_list",
            json!({"zone":zones["items"][0]["id"],"category":"standard"}),
        )
        .await
        .expect("rates");
    let rate = &rates["items"][0];
    ada.dispatch_json(
        "commerce_tax_rate_delete",
        json!({"tax_rate":rate["id"],"base_version":rate["version"]}),
    )
    .await
    .expect("remove NL rate");
    let nl = change(&app, cookie, json!({"destination":{"country":"NL"}})).await;
    let problem = &nl["calculation"]["problem"];
    assert_eq!(problem["key"], "commerce.tax.noRate");
    assert_eq!(problem["args"]["country"], "NL");
    assert_eq!(problem["args"]["category"], "standard");
    assert_eq!(nl["calculation"]["total"], Value::Null);
}

#[laravel::test]
async fn ac_cart_15_only_the_encrypted_cookie_restores_a_cart_on_its_market() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let cookie = pair(&first);
    assert_eq!(get(&app, cookie).await["lines"][0]["quantity"], 1);
    for none in ["", &format!("{COOKIE}=tampered")] {
        assert_eq!(get(&app, none).await["lines"], json!([]));
    }
    let foreign = app
        .request("GET", "/commerce/demo-en/cart")
        .host(&host(&app, "brand-b-en"))
        .header("cookie", cookie)
        .send()
        .await;
    assert_eq!(foreign.status, 404);
    assert_eq!(
        request(&app, "brand-b-en", cookie, "GET", "", Value::Null)
            .await
            .status,
        404
    );
    let second = fixture::access_builder().build().await;
    fixture::complete(&second).await;
    publish(&second, "leaf_publish", EN).await;
    let own = add(&second, 1).await;
    let wrong = pair(&own).replace("commerce_cart_eu=", "commerce_cart_uk=");
    let uk = ok(&request(&second, "brand-b-en", &wrong, "GET", "", Value::Null).await);
    assert_eq!(uk["currency"], "GBP");
    assert_eq!(uk["lines"], json!([]));
}

#[laravel::test]
async fn ac_cart_16_only_changes_extend_the_thirty_day_lifetime_and_pruning_removes_lines() {
    let app = shop().await;
    let old = add(&app, 1).await;
    let active = add(&app, 1).await;
    app.clock().advance(Duration::from_hours(29 * 24));
    assert_eq!(get(&app, pair(&old)).await["lines"][0]["quantity"], 1);
    let renewed = request(
        &app,
        EN,
        pair(&active),
        "PATCH",
        "",
        json!({"currency":"USD"}),
    )
    .await;
    assert_eq!(ok(&renewed)["currency"], "USD");
    assert!(
        cookie(&renewed)
            .expect("renewed cart cookie")
            .contains("Max-Age=2592000")
    );
    app.clock().advance(Duration::from_hours(24));
    assert_eq!(get(&app, pair(&old)).await["lines"], json!([]));
    assert_eq!(rows(&app, "commerce_carts").await, 2);
    let prune = app
        .assert_writes_in_actions::<Commerce, _>(app.command(&["commerce:carts-prune"]))
        .await;
    assert_eq!(prune.exit_code, 0, "{prune:?}");
    assert_eq!(rows(&app, "commerce_carts").await, 1);
    assert_eq!(rows(&app, "commerce_cart_lines").await, 1);
    let view = get(&app, pair(&renewed)).await;
    assert_eq!(view["currency"], "USD");
    assert_eq!(view["lines"][0]["amount"], 2199);
}

#[laravel::test]
async fn ac_cart_17_cart_routes_protect_guest_writes_and_keep_credentials_private() {
    let (builder, received) = fixture::listen(fixture::builder(fixture::configure));
    let app = fixture::storefront_booted(builder).await;
    fixture::complete(&app).await;
    publish(&app, "leaf_publish", EN).await;
    let first = app
        .assert_writes_in_actions::<Commerce, _>(Box::pin(add(&app, 1)))
        .await;
    let cookie = cookie(&first).expect("cart cookie");
    assert!(
        cookie.contains("HttpOnly")
            && cookie.contains("Path=/commerce")
            && cookie.contains("Max-Age=2592000"),
        "{cookie}"
    );
    assert_eq!(first.header("cache-control"), Some("private, no-store"));
    let refused = app
        .request("DELETE", "/commerce/demo-en/cart")
        .host(&host(&app, EN))
        .header("cookie", pair(&first))
        .header("accept", "application/json")
        .header("sec-fetch-site", "cross-site")
        .send()
        .await;
    assert_eq!(refused.status, 403, "{}", refused.text());
    assert_eq!(refused.header("cache-control"), Some("private, no-store"));
    assert_eq!(get(&app, pair(&first)).await["lines"][0]["quantity"], 1);
    let log = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("audit");
    let entry = &log["items"][0];
    assert_eq!(
        entry["actor"],
        json!({"kind":"extension","namespace":"commerce"})
    );
    assert_eq!(entry["source"], "extension");
    let events = received.all();
    let (name, event) = events.last().expect("a cart event");
    assert_eq!(name, "CartUpdated");
    let digest: String = app
        .scope(async || db::table("commerce_carts").value("token_digest").await)
        .await
        .expect("digest")
        .expect("a cart");
    assert_eq!(digest.len(), 64);
    for item in [entry, event, &first.json()] {
        let wire = item.to_string();
        assert!(
            !wire.contains(&digest)
                && !wire.contains("token_digest")
                && !wire.contains(pair(&first))
        );
    }
}

#[laravel::test]
async fn ac_cart_19_language_switch_rechecks_the_shared_cart_on_the_new_site() {
    let app = shop().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    app.seed()
        .localize(
            "product.hoodie",
            NL,
            "hoodie",
            json!({"title":"Trui"}),
            By::User("user.ada"),
        )
        .await;
    publish(&app, "leaf_publish", NL).await;
    let first = add(&app, 2).await;
    let cookie = pair(&first);
    let refresh = async || ok(&request(&app, NL, cookie, "POST", "/refresh", Value::Null).await);
    let dutch = refresh().await;
    assert_eq!(dutch["lines"][0]["quantity"], 2);
    assert_eq!(dutch["currency"], "EUR");
    assert_eq!(
        dutch["calculation"]["options"][1]["name"],
        "Afhalen in de winkel"
    );
    publish(&app, "leaf_unpublish", NL).await;
    assert_eq!(get(&app, cookie).await["lines"][0]["quantity"], 2);
    let corrected = refresh().await;
    assert_eq!(
        corrected["changes"],
        json!([{"variant":red,"from":2,"to":0,"reason":"unavailable"}])
    );
    assert_eq!(get(&app, cookie).await["lines"], json!([]));
}

#[laravel::test]
async fn ac_cart_20_get_previews_and_refresh_applies_the_same_correction_once() {
    let app = shop().await;
    let first = add(&app, 4).await;
    let cookie = pair(&first);
    let version = managed(&app).await["version"].as_i64().expect("version");
    set_stock(&app, json!(2)).await;
    let preview = get(&app, cookie).await;
    assert_eq!(preview["lines"][0]["quantity"], 2);
    let stored: i64 = app
        .scope(async || db::table("commerce_cart_lines").value("quantity").await)
        .await
        .expect("quantity")
        .expect("a line");
    assert_eq!(stored, 4);
    let refresh = async || ok(&request(&app, EN, cookie, "POST", "/refresh", Value::Null).await);
    let actual = refresh().await;
    assert_eq!(actual["changes"], preview["changes"]);
    assert_eq!(actual["changes"][0]["from"], 4);
    assert_eq!(actual["changes"][0]["to"], 2);
    let updated = managed(&app).await;
    assert_eq!(updated["version"], version + 1);
    app.clock().advance(Duration::from_hours(24));
    assert_eq!(refresh().await["changes"], json!([]));
    let again = managed(&app).await;
    assert_eq!(again["version"], updated["version"]);
    assert_eq!(again["updated_at"], updated["updated_at"]);
}

#[laravel::test]
async fn ac_cart_21_no_implicit_destination_or_shipping_when_preferences_do_not_apply() {
    let app = shop_with(market()).await;
    let first = add(&app, 1).await;
    assert_eq!(first.json().get("calculation"), Some(&Value::Null));
    let app = shop_with(
        market()
            .default_country("NL")
            .preferred_shipping_method("NL", "world"),
    )
    .await;
    let first = add(&app, 1).await;
    let calc = &first.json()["calculation"];
    assert_eq!(calc["goods"]["gross"], 1995);
    assert_eq!(
        options(calc),
        [json!(["postnl", 495]), json!(["pickup", 0])]
    );
    assert_eq!(calc.get("shipping"), Some(&Value::Null));
    assert_eq!(calc.get("total"), Some(&Value::Null));
}

fn set_two(cart: &Value, id: Uuid) -> Value {
    json!({"cart":cart["id"],"base_version":cart["version"],
        "change":{"type":"set","variant":id,"quantity":2}})
}

#[laravel::test]
async fn ac_cart_22_management_requires_permissions_on_every_site_and_an_active_cart() {
    let app = fixture::access_builder().build().await;
    fixture::complete(&app).await;
    publish(&app, "leaf_publish", EN).await;
    add(&app, 1).await;
    let cart = managed(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let input = json!({"cart":cart["id"]});
    let max = app.as_user("max");
    for denied in [
        max.read_json("commerce_cart_list", json!({})).await,
        max.read_json("commerce_cart_get", input.clone()).await,
        max.dispatch_json("commerce_cart_update", set_two(&cart, red))
            .await,
    ] {
        let error = denied.expect_err("the other site is outside the manager's role");
        assert_eq!(error.kind, ErrorKind::PermissionDenied);
        assert_eq!(error.to_json()["error"]["site"], "brand-b-en");
    }
    let ada = app.as_user("ada");
    let full = ada
        .read_json("commerce_cart_get", input.clone())
        .await
        .expect("ada views all carts");
    assert_eq!(full["id"], cart["id"]);
    assert_eq!(full["cart"]["lines"][0]["quantity"], 1);
    for view in [&cart, &full] {
        assert!(!view.to_string().contains("token"));
        assert!(!view.to_string().contains("digest"));
    }
    app.clock().advance(Duration::from_hours(30 * 24));
    assert_eq!(
        ada.read_json("commerce_cart_list", json!({}))
            .await
            .expect("list")["total"],
        0
    );
    assert_eq!(
        ada.read_json("commerce_cart_get", input)
            .await
            .expect_err("expired")
            .kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        ada.dispatch_json("commerce_cart_update", set_two(&cart, red))
            .await
            .expect_err("expired")
            .kind,
        ErrorKind::NotFound
    );
}

pub(crate) async fn token(app: &TestApp, name: &str, scopes: Value) -> Principal {
    let created = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: name.to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(
                json!({"demo-en":scopes,"demo-nl":scopes,"brand-b-en":scopes}),
            )
            .expect("scopes"),
        })
        .await
        .expect("token");
    Principal::mcp(
        created.token,
        UserId::from_uuid(app.id("user.ada")).expect("ada"),
    )
}

#[laravel::test]
async fn ac_cart_23_token_writes_are_authorized_versioned_and_audited() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let cart = managed(&app).await;
    let input = set_two(&cart, fixture::variant_id(&app, "HO-RED").await);
    let reader = token(&app, "Reader", json!(["view"])).await;
    let writer = token(&app, "Writer", json!(["view", "edit"])).await;
    let denied = app
        .as_principal(reader)
        .dispatch_json("commerce_cart_update", input.clone())
        .await
        .expect_err("view only");
    assert_eq!(denied.kind, ErrorKind::PermissionDenied);
    let output = app
        .as_principal(writer.clone())
        .dispatch_json("commerce_cart_update", input.clone())
        .await
        .expect("write");
    assert_eq!(
        output["version"],
        cart["version"].as_u64().expect("version") + 1
    );
    assert_eq!(get(&app, pair(&first)).await["lines"][0]["amount"], 3990);
    let log = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("audit");
    let newest = &log["items"][0];
    let actor = json!(writer.actor());
    assert_eq!(newest["actor"]["kind"], "token");
    assert_eq!(newest["actor"]["token"], actor["token"]);
    assert_eq!(newest["actor"]["user"], json!(app.id("user.ada")));
    assert_eq!(newest["source"], "mcp");
    assert_eq!(newest["action"], "UpdateCart");
    assert_eq!(
        app.as_principal(writer)
            .dispatch_json("commerce_cart_update", input)
            .await
            .expect_err("stale")
            .kind,
        ErrorKind::StaleVersion
    );
    assert_eq!(get(&app, pair(&first)).await["lines"][0]["quantity"], 2);
}

#[laravel::test]
async fn the_visitor_deadline_does_not_move_when_a_manager_changes_a_cart() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let cart = managed(&app).await;
    app.clock().advance(Duration::from_hours(29 * 24));
    let input = set_two(&cart, fixture::variant_id(&app, "HO-RED").await);
    app.as_user("ada")
        .dispatch_json("commerce_cart_update", input)
        .await
        .expect("staff edit");
    assert_eq!(get(&app, pair(&first)).await["lines"][0]["quantity"], 2);
    app.clock().advance(Duration::from_hours(24));
    assert_eq!(get(&app, pair(&first)).await["lines"], json!([]));
    let page = app
        .as_user("ada")
        .read_json("commerce_cart_list", json!({}))
        .await
        .expect("list");
    assert_eq!(page["total"], 0);
    let pruned = app.command(&["commerce:carts-prune"]).await;
    assert_eq!(pruned.exit_code, 0);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
}

#[laravel::test]
async fn an_estimate_is_not_a_delivery_country_for_a_shipping_selection() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let cookie = pair(&first);
    let select = request(
        &app,
        EN,
        cookie,
        "PATCH",
        "",
        json!({"shipping_method":"postnl"}),
    )
    .await;
    assert_eq!(select.status, 422, "{}", select.text());
    assert_eq!(
        select.json()["error"]["problems"][0]["path"],
        "destination.country"
    );
    let chosen = change(
        &app,
        cookie,
        json!({"destination":{"country":"DE"},"shipping_method":"dhl-eu"}),
    )
    .await;
    for body in [
        json!({"destination":null}),
        json!({"destination":null,"shipping_method":"postnl"}),
    ] {
        let conflict = request(&app, EN, cookie, "PATCH", "", body).await;
        assert_eq!(conflict.status, 422);
        assert_eq!(
            conflict.json()["error"]["problems"][0]["path"],
            "destination.country"
        );
        assert_eq!(get(&app, cookie).await, chosen);
    }
}

#[laravel::test]
async fn a_request_without_choices_creates_no_cart_and_invalid_mutations_do_not_write() {
    let app = shop().await;
    for (method, suffix, body) in [
        ("POST", "/refresh", Value::Null),
        ("PATCH", "", json!({})),
        ("PATCH", "", json!({"shipping_method":null})),
    ] {
        let response = request(&app, EN, "", method, suffix, body).await;
        assert_eq!(ok(&response)["lines"], json!([]));
        assert!(cookie(&response).is_none());
    }
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    let first = add(&app, 2).await;
    let line = format!("/lines/{}", fixture::variant_id(&app, "HO-RED").await);
    for (method, suffix) in [("POST", "/refresh"), ("DELETE", &line[..]), ("DELETE", "")] {
        let failed = request(&app, EN, pair(&first), method, suffix, json!({"price":1})).await;
        assert_eq!(failed.status, 400, "{}", failed.text());
        let malformed = app
            .request(method, &format!("/commerce/demo-en/cart{suffix}"))
            .host(&host(&app, EN))
            .header("cookie", pair(&first))
            .header("accept", "application/json")
            .header("sec-fetch-site", "same-origin")
            .body("application/json", b"{".to_vec())
            .send()
            .await;
        assert_eq!(malformed.status, 400);
        assert_eq!(get(&app, pair(&first)).await["lines"][0]["quantity"], 2);
    }
}

#[laravel::test]
async fn a_wrong_host_or_unserved_site_is_not_a_target_for_input_validation() {
    let app = shop().await;
    let other = host(&app, "brand-b-en");
    for site in [EN, "brand-b-en"] {
        let refused = app
            .request("POST", &format!("/commerce/{site}/cart/lines"))
            .host(&other)
            .header("sec-fetch-site", "same-origin")
            .header("accept", "application/json")
            .json(json!({"price":0}))
            .send()
            .await;
        assert_eq!(refused.status, 404, "{}", refused.text());
    }
}

#[laravel::test]
async fn a_cart_survives_a_site_moving_out_of_its_market() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let cart = managed(&app).await;
    // Simulate an existing cart after a configuration change retired its last site.
    app.scope(async || {
        db::table("commerce_carts")
            .update(db::values! {site:"retired"})
            .await
    })
    .await
    .expect("previous site");
    let current = managed(&app).await;
    assert_eq!(current["id"], cart["id"]);
    assert_eq!(current["site"], EN);
    let read = app
        .as_user("ada")
        .read_json("commerce_cart_get", json!({"cart":cart["id"]}))
        .await
        .expect("first remaining site");
    assert_eq!(read["site"], EN);
    assert_eq!(read["cart"]["lines"][0]["amount"], 1995);
    assert_eq!(get(&app, pair(&first)).await["lines"][0]["amount"], 1995);
    app.as_user("ada")
        .dispatch_json(
            "commerce_cart_update",
            set_two(&cart, fixture::variant_id(&app, "HO-RED").await),
        )
        .await
        .expect("manage on the first remaining site");
    assert_eq!(get(&app, pair(&first)).await["lines"][0]["quantity"], 2);
}

#[laravel::test]
async fn the_cart_accepts_the_session_and_xsrf_cookie_from_an_initial_get() {
    let app = shop().await;
    let session = request(&app, EN, "", "GET", "", Value::Null).await;
    ok(&session);
    let cookies: Vec<_> = session
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, value)| value.split(';').next())
        .collect();
    let xsrf = cookies
        .iter()
        .find_map(|pair| pair.strip_prefix("XSRF-TOKEN="))
        .expect("the CSRF cookie");
    let response = app
        .request("POST", "/commerce/demo-en/cart/lines")
        .host(&host(&app, EN))
        .header("accept", "application/json")
        .header("cookie", &cookies.join("; "))
        .header(
            "x-xsrf-token",
            &percent_encoding::percent_decode_str(xsrf)
                .decode_utf8()
                .expect("decoded XSRF cookie"),
        )
        .json(json!({"variant":fixture::variant_id(&app,"HO-RED").await}))
        .send()
        .await;
    assert_eq!(ok(&response)["lines"][0]["amount"], 1995);
}

#[laravel::test]
async fn the_version_and_its_lines_come_from_one_snapshot_even_when_the_cart_is_empty() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let cart = managed(&app).await;
    let queries = fixture::Queries::listen(&app).await;
    let cart_queries = |sql: Vec<String>| {
        sql.into_iter()
            .filter(|query| query.contains("commerce_cart"))
            .count()
    };
    let (view, sql) = queries.during(async || get(&app, pair(&first)).await).await;
    assert_eq!(view["lines"][0]["quantity"], 1);
    assert_eq!(cart_queries(sql), 1);
    ok(&request(
        &app,
        EN,
        pair(&first),
        "DELETE",
        &format!("/lines/{red}"),
        Value::Null,
    )
    .await);
    let (detail, sql) = queries
        .during(async || {
            app.as_user("ada")
                .read_json("commerce_cart_get", json!({"cart":cart["id"]}))
                .await
                .expect("empty cart")
        })
        .await;
    assert_eq!(detail["version"], 2);
    assert_eq!(detail["cart"]["lines"], json!([]));
    assert_eq!(cart_queries(sql), 1);
}

#[laravel::test]
async fn cart_edits_require_json_objects_including_the_destination() {
    let app = shop().await;
    let first = add(&app, 1).await;
    let line = format!("/lines/{}", fixture::variant_id(&app, "HO-RED").await);
    for (method, suffix, body) in [
        ("PATCH", &line[..], json!([2])),
        ("PATCH", "", json!({"destination":["NL"]})),
        ("DELETE", "", json!([])),
    ] {
        let response = request(&app, EN, pair(&first), method, suffix, body).await;
        assert_eq!(response.status, 400, "{}", response.text());
        assert_eq!(get(&app, pair(&first)).await, first.json());
    }
    let cart = managed(&app).await;
    let input = json!({"cart":cart["id"],"base_version":cart["version"],
        "change":{"type":"choices","destination":["NL"]}});
    let denied = app
        .as_user("ada")
        .dispatch_json("commerce_cart_update", input)
        .await
        .expect_err("an array is not a destination object");
    assert_eq!(denied.kind, ErrorKind::InvalidInput);
    assert_eq!(get(&app, pair(&first)).await, first.json());
}

#[laravel::test]
async fn a_method_needs_a_country_still_served_by_the_market() {
    let app = shop().await;
    let first = add(&app, 1).await;
    // The cart predates a change that removed France from the delivery countries.
    app.scope(async || {
        db::table("commerce_carts")
            .update(db::values! {country:"FR"})
            .await
    })
    .await
    .expect("old country");
    let response = request(
        &app,
        EN,
        pair(&first),
        "PATCH",
        "",
        json!({"shipping_method":"postnl"}),
    )
    .await;
    assert_eq!(response.status, 422, "{}", response.text());
    assert_eq!(
        response.json()["error"]["problems"][0]["path"],
        "destination.country"
    );
    let actual = change(
        &app,
        pair(&first),
        json!({"destination":{"country":"NL"},"shipping_method":"postnl"}),
    )
    .await;
    assert_eq!(actual["shipping_method"], "postnl");
    assert_eq!(actual["calculation"]["estimated"], false);
}
