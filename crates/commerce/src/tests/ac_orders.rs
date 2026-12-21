//! A guest reviews and places the hoodie on either site. The clock is fixed by the test kit.

use std::time::Duration;

use oxleaf::ErrorKind;
use oxleaf::action::Principal;
use oxleaf::auth::CreateToken;
use oxleaf::id::UserId;
use oxleaf::testing::seed::By;
use oxleaf::testing::{TestApp, TestAppBuilder, TestResponse};
use serde_json::{Value, json};

use super::ac_cart::{host, managed, pair, rows, set_prices, token};
pub(crate) use super::ac_cart::{ok, publish, request, set_stock};
use super::fixture;
use crate::{Commerce, CommerceBuilder};

pub(crate) const EN: &str = "demo-en";
pub(crate) const NL: &str = "demo-nl";

pub(crate) fn shop_configure(
    extra: impl FnOnce(&mut CommerceBuilder),
) -> impl Future<Output = TestApp> {
    shop_with_key("", |settings| {
        local_payments(settings);
        extra(settings);
    })
}

pub(crate) fn local_payments(settings: &mut CommerceBuilder) {
    settings
        .payment_provider(super::payment_checkout::Local)
        .payment_gateways(EN, &["local"])
        .payment_gateways(NL, &["local"]);
}

pub(crate) fn shop_with_payments(
    extra: impl FnOnce(&mut CommerceBuilder),
) -> impl Future<Output = TestApp> {
    shop_with_key("test_checkout", extra)
}

pub(crate) async fn shop_with_key(key: &str, extra: impl FnOnce(&mut CommerceBuilder)) -> TestApp {
    // Keep order and payment assertions independent of the test kit's inline queue.
    use crate::order_mail::MailKind;
    Box::pin(boot_shop(shop_builder(key, |builder| {
        for site in [EN, NL] {
            builder
                .order_mail_enabled(site, MailKind::Placed, false)
                .order_mail_enabled(site, MailKind::Paid, false);
        }
        extra(builder);
    })))
    .await
}

pub(super) fn shop_builder(key: &str, extra: impl FnOnce(&mut CommerceBuilder)) -> TestAppBuilder {
    let (builder, _) = fixture::listen(fixture::builder(move |c| {
        fixture::configure_taxes_with(
            c,
            fixture::eu()
                .tax_origin("NL")
                .countries(&["NL", "BE", "DE", "US"])
                .default_country("NL")
                .preferred_shipping_method("NL", "postnl"),
        );
        extra(c);
    }));
    builder.env("COMMERCE_MOLLIE_KEY", key)
}

pub(super) async fn boot_shop(builder: TestAppBuilder) -> TestApp {
    let app = Box::pin(fixture::storefront_booted(builder)).await;
    seed_hoodie(&app).await;
    fixture::tax_zones(&app).await;
    fixture::create_shipping_methods(&app).await;
    app
}

pub(crate) async fn seed_hoodie(app: &TestApp) {
    fixture::complete(app).await;
    publish(app, "leaf_publish", EN).await;
    app.seed()
        .localize(
            "product.hoodie",
            NL,
            "hoodie",
            json!({"title":"Trui"}),
            By::User("user.ada"),
        )
        .await;
    publish(app, "leaf_publish", NL).await;
}

pub(crate) async fn shop() -> TestApp {
    shop_configure(|_| {}).await
}

pub(crate) fn input() -> Value {
    json!({
        "email":"guest@example.test",
        "billing":{"name":"Robin Example","line1":"Voorbeeldstraat 10","postal_code":"1234 AB","city":"Utrecht","country":"NL"},
        "same_as_billing":true, "shipping_method":"postnl"
    })
}

pub(crate) async fn add(app: &TestApp, site: &str, quantity: i64) -> String {
    add_variant(app, site, "HO-RED", quantity).await
}

pub(crate) async fn add_variant(app: &TestApp, site: &str, sku: &str, quantity: i64) -> String {
    let id = fixture::variant_id(app, sku).await;
    let response = request(
        app,
        site,
        "",
        "POST",
        "/lines",
        json!({"variant":id,"quantity":quantity}),
    )
    .await;
    ok(&response);
    pair(&response).to_owned()
}

pub(crate) async fn set_price(app: &TestApp, amount: i64) {
    let variant = fixture::variant_id(app, "HO-RED").await;
    set_prices(
        app,
        json!([{"variant":variant,"currency":"EUR","amount":amount}]),
    )
    .await;
}

pub(crate) async fn post(
    app: &TestApp,
    site: &str,
    cookie: &str,
    path: &str,
    body: Value,
) -> TestResponse {
    app.request("POST", &format!("/commerce/{site}/{path}"))
        .host(&host(app, site))
        .header("cookie", cookie)
        .header("accept", "application/json")
        .header("sec-fetch-site", "same-origin")
        .json(body)
        .send()
        .await
}

pub(crate) async fn review(
    app: &TestApp,
    site: &str,
    cookie: &str,
    details: Value,
) -> TestResponse {
    post(app, site, cookie, "checkout", details).await
}

pub(crate) async fn place(
    app: &TestApp,
    site: &str,
    cookie: &str,
    confirmation: &str,
) -> TestResponse {
    post(
        app,
        site,
        cookie,
        "orders",
        json!({"confirmation":confirmation}),
    )
    .await
}

pub(crate) async fn order(app: &TestApp, number: &str) -> Value {
    let ada = app.as_user("ada");
    let list = ada
        .read_json("commerce_order_list", json!({"q":number}))
        .await
        .expect("orders");
    let item = list["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|row| row["number"] == number)
        .expect("order number");
    ada.read_json("commerce_order_get", json!({"order":item["id"]}))
        .await
        .expect("order detail")
}

pub(crate) async fn place_on(app: &TestApp, site: &str, cookie: &str, details: Value) -> Value {
    let preview = ok(&review(app, site, cookie, details).await);
    ok(&place(
        app,
        site,
        cookie,
        preview["confirmation"].as_str().expect("confirmation"),
    )
    .await)
}

pub(crate) async fn placed(app: &TestApp, quantity: i64) -> Value {
    let cookie = add(app, EN, quantity).await;
    let result = place_on(app, EN, &cookie, input()).await;
    order(app, result["number"].as_str().expect("order number")).await
}

pub(crate) fn confirmation(checked: &Value) -> &str {
    checked["confirmation"].as_str().expect("confirmation")
}

pub(crate) async fn audit(app: &TestApp) -> Value {
    app.as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("audit")
}

pub(crate) async fn site_token(app: &TestApp, scope: Value) -> Principal {
    let created = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: format!("Single-site staff {scope}"),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({"demo-en":scope})).expect("scope"),
        })
        .await
        .expect("token");
    Principal::mcp(
        created.token,
        UserId::from_uuid(app.id("user.ada")).expect("ada"),
    )
}

#[laravel::test]
async fn ac_order_06_protected_checkout_never_trusts_guest_totals_or_status() {
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    for key in ["gross", "buyer", "vat_status", "status", "stock"] {
        let mut details = input();
        details[key] = json!(0);
        let invalid = review(&app, EN, &cookie, details).await;
        assert_eq!(invalid.status, 400, "{}", invalid.text());
        assert_eq!(invalid.header("cache-control"), Some("private, no-store"));
    }
    let pending = review(&app, EN, &cookie, input()).await;
    let checked = ok(&pending);
    assert_eq!(pending.header("cache-control"), Some("private, no-store"));
    let other = place(&app, NL, &cookie, confirmation(&checked)).await;
    assert_eq!(other.status, 403, "{}", other.text());
    for path in ["checkout", "orders"] {
        let response = app
            .request("POST", &format!("/commerce/demo-en/{path}"))
            .host(&host(&app, EN))
            .header("cookie", &cookie)
            .header("accept", "application/json")
            .header("sec-fetch-site", "cross-site")
            .json(input())
            .send()
            .await;
        assert_eq!(response.status, 403);
        assert_eq!(response.header("cache-control"), Some("private, no-store"));
    }
    assert_eq!(rows(&app, "commerce_orders").await, 0);
}

#[laravel::test]
async fn ac_order_10_placing_the_reviewed_cart_freezes_addresses_and_audits_once() {
    use oxleaf::action::ContentEvent as _;
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    let checked = ok(&review(&app, EN, &cookie, input()).await);
    let response = app
        .assert_writes_in_actions::<Commerce, _>(Box::pin(place(
            &app,
            EN,
            &cookie,
            confirmation(&checked),
        )))
        .await;
    let result = ok(&response);
    assert_eq!(result["status"], "awaiting_payment");
    assert_eq!(result["gross"], 2490);
    assert_eq!(response.header("cache-control"), Some("private, no-store"));
    let detail = order(&app, "ORD-2612001").await;
    assert_eq!(detail["billing"]["name"], "Robin Example");
    assert_eq!(detail["billing"], detail["shipping"]);
    assert_eq!(
        json!([
            detail["site"],
            detail["market"],
            detail["locale"],
            detail["currency"]
        ]),
        json!([EN, "eu", "en", "EUR"])
    );
    assert_eq!(detail["version"], 1);
    let view = ok(&request(&app, EN, &cookie, "GET", "", Value::Null).await);
    assert_eq!(view["locked"], true);
    let events: Vec<_> = app
        .events()
        .into_iter()
        .filter(|event| event.name() == "OrderPlaced")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].to_json()["order"], detail["id"]);
    let log = audit(&app).await;
    let entries: Vec<_> = log["items"]
        .as_array()
        .expect("entries")
        .iter()
        .filter(|entry| entry["action"] == "PlaceOrder")
        .collect();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        entries[0]["actor"],
        json!({"kind":"extension","namespace":"commerce"})
    );
}

#[laravel::test]
async fn ac_order_11_changed_prices_shipping_or_quantities_require_a_fresh_confirmation() {
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    let original = ok(&review(&app, EN, &cookie, input()).await);
    set_price(&app, 2100).await;
    let changed = place(&app, EN, &cookie, confirmation(&original)).await;
    assert_eq!(changed.status, 409, "{}", changed.text());
    let difference = &changed.json()["error"]["details"];
    assert_eq!(difference["before"]["gross"], 2490);
    assert_eq!(difference["after"]["gross"], 2595);
    assert!(difference["after"].get("confirmation").is_none());
    let repriced = ok(&review(&app, EN, &cookie, input()).await);
    let ada = app.as_user("ada");
    let list = ada
        .read_json("commerce_shipping_method_list", json!({"q":"postnl"}))
        .await
        .expect("method");
    let method = &list["items"][0];
    ada.dispatch_json(
        "commerce_shipping_method_update",
        json!({
            "shipping_method":method["id"],"base_version":method["version"],
            "rates":{"EUR":[{"min_weight_g":0,"amount":600}]}
        }),
    )
    .await
    .expect("change shipping");
    let shipping = place(&app, EN, &cookie, confirmation(&repriced)).await;
    assert_eq!(shipping.status, 409, "{}", shipping.text());
    let after = &shipping.json()["error"]["details"]["after"];
    assert_eq!(after["gross"], 2700);
    let revised = ok(&review(&app, EN, &cookie, input()).await);
    let red = fixture::variant_id(&app, "HO-RED").await;
    ok(&request(
        &app,
        EN,
        &cookie,
        "PATCH",
        &format!("/lines/{red}"),
        json!({"quantity":2}),
    )
    .await);
    let quantity = place(&app, EN, &cookie, confirmation(&revised)).await;
    assert_eq!(quantity.status, 409);
    let updated = &quantity.json()["error"]["details"]["after"];
    assert_eq!(updated["gross"], 4800);
    assert_eq!(updated["cart"]["lines"][0]["quantity"], 2);
    assert_eq!(rows(&app, "commerce_orders").await, 0);
    assert_eq!(place_on(&app, EN, &cookie, input()).await["gross"], 4800);
}

#[laravel::test]
async fn ac_order_12_a_confirmation_expires_and_cannot_place_twice_even_concurrently() {
    use oxleaf::action::ContentEvent as _;
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    let other = add(&app, EN, 1).await;
    let old = ok(&review(&app, EN, &cookie, input()).await);
    assert_eq!(
        place(&app, EN, &other, confirmation(&old)).await.status,
        403
    );
    let tampered = format!("{}x", confirmation(&old));
    assert_eq!(place(&app, EN, &cookie, &tampered).await.status, 403);
    app.clock().advance(Duration::from_mins(15));
    assert_eq!(
        place(&app, EN, &cookie, confirmation(&old)).await.status,
        409
    );
    assert_eq!(rows(&app, "commerce_orders").await, 0);
    let checked = ok(&review(&app, EN, &cookie, input()).await);
    let send = || Box::pin(place(&app, EN, &cookie, confirmation(&checked)));
    let (a, b) = laravel::task::join!(send(), send());
    let first = ok(&a);
    assert_eq!(ok(&b), first);
    assert_eq!(ok(&send().await), first);
    app.clock().advance(Duration::from_mins(16));
    assert_eq!(ok(&send().await), first);
    assert_eq!(first["number"], "ORD-2612001");
    assert_eq!(rows(&app, "commerce_orders").await, 1);
    assert_eq!(rows(&app, "commerce_order_lines").await, 1);
    assert_eq!(
        app.events()
            .into_iter()
            .filter(|event| event.name() == "OrderPlaced")
            .count(),
        1
    );
}

pub(crate) async fn follow(app: &TestApp, url: &str) -> TestResponse {
    let path = url.split_once("/commerce/").expect("shop link").1;
    app.request("GET", &format!("/commerce/{path}"))
        .host(&host(app, EN))
        .header("accept", "application/json")
        .send()
        .await
}

#[laravel::test]
async fn ac_order_16_the_temporary_link_reveals_only_status_and_amounts_for_thirty_days() {
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    let placed = place_on(&app, EN, &cookie, input()).await;
    let url = placed["link"].as_str().expect("link");
    let expected = json!({"status":"awaiting_payment","currency":"EUR","net":2058,"tax":432,"gross":2490,"shipping":495});
    let receipt = follow(&app, url).await;
    assert_eq!(ok(&receipt), expected);
    assert!(receipt.header("set-cookie").is_none());
    assert_eq!(receipt.header("cache-control"), Some("private, no-store"));
    for invalid in [
        url.replace(EN, NL),
        format!("{url}x"),
        "/commerce/demo-en/orders/ORD-2612001".to_owned(),
    ] {
        let response = follow(&app, &invalid).await;
        assert!(matches!(response.status, 403 | 404), "{}", response.text());
        assert!(!response.text().contains("2490"));
    }
    app.clock().advance(Duration::from_secs(30 * 86400 - 1));
    assert_eq!(ok(&follow(&app, url).await), expected);
    assert_eq!(
        order(&app, "ORD-2612001").await["expires_at"],
        "2026-12-16T12:00:00Z"
    );
    app.clock().advance(Duration::from_secs(1));
    assert_eq!(follow(&app, url).await.status, 403);
}

#[laravel::test]
async fn ac_order_17_order_reads_are_site_scoped_paged_and_keep_personal_data_private() {
    use oxleaf::action::ContentEvent as _;
    let app = shop().await;
    let en = placed(&app, 1).await;
    let cookie = add(&app, NL, 1).await;
    let other = place_on(&app, NL, &cookie, input()).await;
    let nl = order(&app, other["number"].as_str().expect("number")).await;
    let staff = app.as_principal(site_token(&app, json!(["view"])).await);
    let page = staff
        .read_json("commerce_order_list", json!({"status":"awaiting_payment"}))
        .await
        .expect("site orders");
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["id"], en["id"]);
    let view = staff
        .read_json("commerce_order_get", json!({"order":en["id"]}))
        .await
        .expect("our order");
    assert_eq!(view["email"], "guest@example.test");
    assert_eq!(view["gross"], 2490);
    let denied = staff
        .read_json("commerce_order_get", json!({"order":nl["id"]}))
        .await
        .expect_err("another site");
    assert_eq!(denied.kind, ErrorKind::PermissionDenied);
    let ada = app.as_user("ada");
    let first = ada
        .read_json("commerce_order_list", json!({"per_page":1}))
        .await
        .expect("page one");
    let second = ada
        .read_json("commerce_order_list", json!({"per_page":1,"page":2}))
        .await
        .expect("page two");
    assert_eq!(first["total"], 2);
    assert_ne!(first["items"][0]["id"], second["items"][0]["id"]);
    let filtered = ada
        .read_json("commerce_order_list", json!({"site":NL}))
        .await
        .expect("filtered");
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["items"][0]["id"], nl["id"]);
    let events = app
        .events()
        .into_iter()
        .filter(|e| e.name() == "OrderPlaced")
        .map(|e| e.to_json())
        .collect::<Vec<_>>();
    for payload in [page, filtered, audit(&app).await, json!(events)] {
        let text = payload.to_string();
        for secret in [
            "guest@example.test",
            "Voorbeeldstraat",
            "1234 AB",
            "Robin Example",
            "confirmation",
            "token_digest",
            "signature=",
        ] {
            assert!(!text.contains(secret), "{text}");
        }
    }
}

#[laravel::test]
async fn ac_order_26_agent_checkout_requires_cart_and_order_management_and_binds_the_reviewer() {
    let app = shop().await;
    add(&app, EN, 1).await;
    let cart = managed(&app).await;
    let http = super::order_input::fake_valid(&app).await;
    let details = json!({"site":EN,"cart":cart["id"],"checkout":super::order_input::german()});
    let limited = app.as_principal(site_token(&app, json!(["view", "edit"])).await);
    let denied = limited
        .read_json("commerce_checkout_review", details.clone())
        .await
        .expect_err("no access to the full cart");
    assert_eq!(denied.kind, ErrorKind::PermissionDenied);
    http.assert_nothing_sent();
    let agent = token(&app, "Checkout", json!(["view", "edit"])).await;
    let staff = app.as_principal(agent.clone());
    let reviewed = staff
        .read_json("commerce_checkout_review", details)
        .await
        .expect("authorized review");
    let request = json!({"site":EN,"cart":cart["id"],"confirmation":reviewed["confirmation"]});
    let other = app
        .as_user("ada")
        .dispatch_json("commerce_order_place", request.clone())
        .await
        .expect_err("not the reviewer");
    assert_eq!(other.kind, ErrorKind::PermissionDenied);
    let result = staff
        .dispatch_json("commerce_order_place", request)
        .await
        .expect("agent places");
    assert_eq!(result["number"], "ORD-2612001");
    http.assert_sent_count(1);
    let entry = &audit(&app).await["items"][0];
    assert_eq!(entry["actor"]["token"], json!(agent.actor())["token"]);
    assert_eq!(entry["actor"]["user"], json!(app.id("user.ada")));
    assert_eq!(entry["source"], "mcp");
}

#[laravel::test]
async fn checkout_reads_the_version_and_lines_in_one_statement() {
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    let queries = fixture::Queries::listen(&app).await;
    let (reviewed, sql) = queries
        .during(async || review(&app, EN, &cookie, input()).await)
        .await;
    assert_eq!(ok(&reviewed)["gross"], 2490);
    let cart_reads: Vec<_> = sql
        .iter()
        .filter(|query| query.contains("commerce_cart"))
        .collect();
    assert_eq!(cart_reads.len(), 1, "{cart_reads:?}");
}

#[laravel::test]
async fn a_rate_observed_at_microsecond_precision_can_be_confirmed() {
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    app.as_user("ada")
        .dispatch_json(
            "commerce_exchange_rate_set",
            json!({
                "base":"EUR","quote":"USD","rate":"1.0832","pinned":true,
                "observed_at":"2026-12-15T10:00:00.123456Z"
            }),
        )
        .await
        .expect("manual rate");
    ok(&request(&app, EN, &cookie, "PATCH", "", json!({"currency":"USD"})).await);
    let receipt = place_on(&app, EN, &cookie, input()).await;
    assert_eq!(receipt["currency"], "USD");
    assert_eq!(receipt["gross"], 2794);
}

#[laravel::test]
async fn sufficient_stock_changes_do_not_invalidate_the_customers_price() {
    let app = shop().await;
    set_stock(&app, json!(100)).await;
    let cookie = add(&app, EN, 1).await;
    let checked = ok(&review(&app, EN, &cookie, input()).await);
    set_stock(&app, json!(99)).await;
    let placed = ok(&place(&app, EN, &cookie, confirmation(&checked)).await);
    assert_eq!(placed["gross"], 2490);
}

#[laravel::test]
async fn rolling_back_placement_preserves_the_cart_and_number_without_an_audit_or_event() {
    use oxleaf::action::{ContentEvent as _, Dispatcher};
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    let cart = managed(&app).await;
    let ada = app.as_user("ada");
    let checked = ada
        .read_json(
            "commerce_checkout_review",
            json!({
                "site":EN,"cart":cart["id"],"checkout":input()
            }),
        )
        .await
        .expect("review");
    let submission = json!({"site":EN,"cart":cart["id"],"confirmation":checked["confirmation"]});
    let before = audit(&app).await;
    let principal = Principal::admin(UserId::from_uuid(app.id("user.ada")).expect("ada"));
    let dispatcher = app.resolve::<Dispatcher>();
    let rollback: laravel::Result<()> = app
        .scope(async || {
            laravel::db::transaction(async |_tx| {
                let placed = Box::pin(dispatcher.dispatch_json(
                    &principal,
                    "commerce_order_place",
                    submission.clone(),
                ))
                .await
                .expect("place");
                assert_eq!(placed["number"], "ORD-2612001");
                Err(laravel::Error::msg("abort the outer transaction"))
            })
            .await
        })
        .await;
    assert!(rollback.is_err());
    assert_eq!(rows(&app, "commerce_orders").await, 0);
    assert_eq!(rows(&app, "commerce_order_lines").await, 0);
    assert_eq!(rows(&app, "commerce_order_sequences").await, 0);
    assert_eq!(managed(&app).await, cart);
    assert_eq!(audit(&app).await, before);
    assert!(!app.events().iter().any(|e| e.name() == "OrderPlaced"));
    let result = place_on(&app, EN, &cookie, input()).await;
    assert_eq!(result["number"], "ORD-2612001");
}
