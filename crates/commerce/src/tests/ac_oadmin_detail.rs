//! Native order details and the staff actions they dispatch.

use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::ac_orders::{EN, add, input, place_on, placed};
use super::order_admin::{app, builder_with, describe, orders, read};

const GET: &str = "commerce_admin_order_get";

async fn detail(app: &TestApp, user: &str, order: &Value) -> Value {
    read(app, user, GET, json!({"order":order["id"]})).await
}

#[laravel::test]
async fn ac_oadmin_12_detail_requires_view_on_the_fixed_order_site() {
    let app = app().await;
    let original = placed(&app, 1).await;
    assert_eq!(
        detail(&app, "reader", &original).await["id"],
        original["id"]
    );
    let denied = app
        .as_user("vera")
        .request("POST", "/admin/api/reads/commerce_admin_order_get")
        .json(json!({"order":original["id"]}))
        .send()
        .await;
    assert_eq!(denied.status, 403, "{}", denied.text());
    assert!(!denied.text().contains("guest@example.test"));

    let permitted = app.as_user("reader");
    let other_site = super::ac_orders::NL;
    let cart = add(&app, other_site, 1).await;
    let other = place_on(&app, other_site, &cart, input()).await;
    let other = super::ac_orders::order(&app, other["number"].as_str().unwrap()).await;
    let denied = permitted
        .request("POST", "/admin/api/reads/commerce_admin_order_get")
        .json(json!({"order":other["id"]}))
        .send()
        .await;
    assert_eq!(denied.status, 403, "{}", denied.text());
    assert!(!denied.text().contains("guest@example.test"));

    let ada = app.as_user("ada");
    let reader = ada
        .read_json("user_get", json!({"user":app.id("user.reader")}))
        .await
        .expect("reader");
    ada.dispatch_json(
        "user_update",
        json!({
            "user": app.id("user.reader"),
            "base_version": reader["version"],
            "assignments": [{"role":"price-viewer","scope":{"site":EN},"panels":"all"}]
        }),
    )
    .await
    .expect("revoke order rights");
    let denied = permitted
        .request("POST", "/admin/api/reads/commerce_admin_order_get")
        .json(json!({"order":original["id"]}))
        .send()
        .await;
    assert_eq!(denied.status, 403, "{}", denied.text());
    assert!(!denied.text().contains("guest@example.test"));
}

#[laravel::test]
async fn ac_oadmin_13_details_show_original_order_facts_and_settlement_state() {
    let app = app().await;
    let created = placed(&app, 1).await;
    let initial = detail(&app, "reader", &created).await;
    assert_eq!(initial["number"], "ORD-2612001");
    assert_eq!(initial["site"], EN);
    assert_eq!(initial["market"], "eu");
    assert_eq!(initial["currency"], "EUR");
    assert_eq!(initial["created_at"], created["created_at"]);
    assert_eq!(initial["status"], "awaiting_payment");
    assert_eq!(initial["no_payment_required"], false);
    assert_eq!(initial["oversold"], false);

    super::ac_orders::set_stock(&app, json!(0)).await;
    super::order_lifecycle::paid(&app, &created).await;
    let settled = detail(&app, "reader", &created).await;
    assert_eq!(settled["status"], "paid");
    assert_eq!(settled["oversold"], true);

    super::ac_orders::set_stock(&app, Value::Null).await;
    super::ac_orders::set_price(&app, 0).await;
    let cart = add(&app, EN, 1).await;
    let mut free = input();
    free["shipping_method"] = json!("pickup");
    let placed = place_on(&app, EN, &cart, free).await;
    let order = super::ac_orders::order(&app, placed["number"].as_str().unwrap()).await;
    let free = detail(&app, "reader", &order).await;
    assert_eq!(free["status"], "paid");
    assert_eq!(free["no_payment_required"], true);
    assert_eq!(free["gross"], "EUR 0.00");
}

#[laravel::test]
async fn ac_oadmin_14_lines_keep_the_original_title_sku_and_exact_count() {
    let app = app().await;
    let original = placed(&app, 1).await;
    let before = detail(&app, "reader", &original).await;
    assert_eq!(
        before["lines"],
        json!([{"title":"Hoodie", "sku":"HO-RED", "quantity":"1", "gross":"EUR 19.95"}])
    );

    let renamed = super::fixture::variant_id(&app, "HO-RED").await;
    let actor = app.as_user("ada");
    let variant = actor
        .read_json("commerce_variant_get", json!({"variant":renamed}))
        .await
        .unwrap();
    let updated = actor
        .dispatch_json(
            "commerce_variant_update",
            json!({"variant": renamed, "base_version":variant["version"], "sku":"HO-NEW"}),
        )
        .await
        .unwrap();
    assert_eq!(updated["id"], json!(renamed));
    assert_eq!(updated["sku"], "HO-NEW");
    app.seed()
        .save(
            "product.hoodie",
            EN,
            json!({"title":"New product title"}),
            oxleaf::testing::seed::By::User("user.ada"),
        )
        .await;
    super::ac_cart::publish(&app, "leaf_publish", EN).await;

    let after = detail(&app, "reader", &original).await;
    assert_eq!(after["lines"], before["lines"]);
    let mut snapshot = stored_snapshot(&app, &original).await;
    snapshot["lines"][0]["title"] = Value::Null;
    snapshot["lines"][0]["quantity"] = json!(9_007_199_254_740_993_i64);
    update_snapshot(&app, &original, snapshot).await;
    let historic = detail(&app, "reader", &original).await;
    assert_eq!(
        historic["lines"],
        json!([{"title":null,"sku":"HO-RED","quantity":"9007199254740993","gross":"EUR 19.95"}])
    );
}

#[laravel::test]
async fn ac_oadmin_15_amounts_use_frozen_tax_and_currency_precision() {
    let app = app().await;
    let cart = add(&app, EN, 1).await;
    let mut checkout = input();
    checkout["shipping"] = super::order_input::german()["billing"].clone();
    checkout["same_as_billing"] = json!(false);
    checkout["shipping_method"] = json!("dhl-eu");
    let original = place_on(&app, EN, &cart, checkout).await;
    let original = super::ac_orders::order(&app, original["number"].as_str().unwrap()).await;
    let germany = detail(&app, "reader", &original).await;
    assert_eq!(germany["lines"][0]["gross"], "EUR 19.62");
    assert_eq!(germany["shipping_gross"], "EUR 8.81");
    assert_eq!(germany["shipping_method"], "DHL Europe");
    assert_eq!(germany["net"], "EUR 23.89");
    assert_eq!(germany["tax"], "EUR 4.54");
    assert_eq!(germany["gross"], "EUR 28.43");

    let ada = app.as_user("ada");
    let lists = ada
        .read_json("commerce_price_list_list", json!({"q":"retail"}))
        .await
        .expect("retail list");
    let retail = &lists["items"][0];
    ada.dispatch_json(
        "commerce_price_list_update",
        json!({"price_list":retail["id"],"base_version":retail["version"],"prices_include_tax":false}),
    )
    .await
    .expect("start using net prices");
    let cart = add(&app, EN, 1).await;
    let mut net_checkout = super::order_input::german();
    net_checkout["vat_number"] = Value::Null;
    let net_order = place_on(&app, EN, &cart, net_checkout).await;
    let stored = super::ac_orders::order(&app, net_order["number"].as_str().unwrap()).await;
    let final_amounts = detail(&app, "reader", &stored).await;
    assert_eq!(final_amounts["lines"][0]["gross"], "EUR 23.74");
    assert_eq!(final_amounts["shipping_gross"], "EUR 8.81");
    assert_eq!(final_amounts["gross"], "EUR 32.55");
    assert_eq!(
        detail(&app, "reader", &original).await["gross"],
        "EUR 28.43"
    );

    // Earlier orders with different currency exponents use the same detail read.
    for (currency, net, tax, gross) in [
        ("JPY", "JPY 2389", "JPY 454", "JPY 2843"),
        ("KWD", "KWD 2.389", "KWD 0.454", "KWD 2.843"),
    ] {
        let mut snapshot = stored_snapshot(&app, &original).await;
        snapshot["taxes"]["currency"] = json!(currency);
        let id = uuid(&original["id"]);
        app.scope(async || {
            use laravel::db::{self, col, values};
            db::table("commerce_orders")
                .filter(col("id").eq(id))
                .update(values! {currency: currency, snapshot: snapshot.to_string()})
                .await
                .unwrap();
        })
        .await;
        let details = detail(&app, "reader", &original).await;
        assert_eq!(details["net"], net);
        assert_eq!(details["tax"], tax);
        assert_eq!(details["gross"], gross);
    }
}

#[laravel::test]
async fn ac_oadmin_16_only_the_detail_exposes_frozen_contact_and_vat_facts() {
    let app = app().await;
    let _vies = super::order_input::fake_valid(&app).await;
    let cart = add(&app, EN, 1).await;
    let mut checkout = super::order_input::german();
    checkout["phone"] = json!("+31 6 12345678");
    checkout["vat_number"] = json!("DE123456789");
    let original = place_on(&app, EN, &cart, checkout.clone()).await;
    let stored = super::ac_orders::order(&app, original["number"].as_str().unwrap()).await;
    let record = detail(&app, "reader", &stored).await;
    assert_eq!(record["email"], "guest@example.test");
    assert_eq!(record["phone"], checkout["phone"]);
    assert_eq!(record["billing"]["name"], checkout["billing"]["name"]);
    assert_eq!(record["billing"]["line1"], checkout["billing"]["line1"]);
    assert_eq!(
        record["shipping"]["postal_code"],
        checkout["billing"]["postal_code"]
    );
    assert_eq!(record["vat_number"], "DE123456789");
    assert_eq!(record["vat_status"], "valid");
    assert_eq!(record["vat_review"], "pending");
    assert!(record.get("link").is_none());
    assert!(record.get("checkout_url").is_none());
    assert!(record.get("customer").is_none());
    assert!(
        !record
            .to_string()
            .contains(original["link"].as_str().unwrap())
    );
}

fn uuid(value: &Value) -> laravel::str::Uuid {
    serde_json::from_value(value.clone()).expect("an identifier")
}

async fn stored_snapshot(app: &TestApp, order: &Value) -> Value {
    let id = uuid(&order["id"]);
    let snapshot = app
        .scope(async || crate::orders::find(id).await.unwrap().snapshot)
        .await;
    serde_json::from_str(&snapshot).unwrap()
}

async fn update_snapshot(app: &TestApp, order: &Value, snapshot: Value) {
    use laravel::db::{self, col, values};

    let id = uuid(&order["id"]);
    app.scope(async || {
        db::table("commerce_orders")
            .filter(col("id").eq(id))
            .update(values! {snapshot: snapshot.to_string()})
            .await
            .unwrap();
    })
    .await;
}

const CANCEL: &str = "commerce_order_cancel";
const FULFILL: &str = "commerce_order_fulfill";
const REVIEW: &str = "commerce_order_vat_review";

async fn control(app: &TestApp, action: &str, outcome: Option<&str>) -> Value {
    let description = describe(app, "ada").await;
    orders(&description)["detail"]["header_controls"]
        .as_array()
        .expect("detail controls")
        .iter()
        .find(|control| {
            control["action"] == action
                && outcome.is_none_or(|value| control["input"]["outcome"]["value"] == value)
        })
        .unwrap_or_else(|| panic!("missing control for {action}"))
        .clone()
}

async fn dispatch(
    app: &TestApp,
    user: &str,
    control: &Value,
    order: &Value,
) -> oxleaf::testing::TestResponse {
    let action = control["action"].as_str().expect("an action");
    let payload: serde_json::Map<String, Value> = control["input"]
        .as_object()
        .expect("action inputs")
        .iter()
        .map(|(key, value)| {
            let input = match value["record"].as_str() {
                Some(member) => order[member].clone(),
                None => value["value"].clone(),
            };
            (key.clone(), input)
        })
        .collect();
    app.as_user(user)
        .request("POST", &format!("/admin/api/actions/{action}"))
        .json(json!(payload))
        .send()
        .await
}

#[laravel::test]
async fn ac_oadmin_18_cancel_retires_the_cart_without_changing_stock() {
    let app = app().await;
    super::ac_orders::set_stock(&app, json!(3)).await;
    let original = placed(&app, 1).await;
    let displayed = detail(&app, "sam", &original).await;
    assert_eq!(displayed["cancel_state"], "available");
    let cancel = control(&app, CANCEL, None).await;
    assert_eq!(cancel["confirm"]["danger"], true);
    assert_eq!(
        cancel["confirm"]["title"]["args"]["order"]["record"],
        "number"
    );
    assert_eq!(cancel["input"]["base_version"], json!({"record":"version"}));
    assert_eq!(cancel["success"]["then"], "reload");
    assert_eq!(super::ac_cart::rows(&app, "commerce_carts").await, 1);
    let response = dispatch(&app, "sam", &cancel, &displayed).await;
    assert_eq!(response.status, 200, "{}", response.text());
    let cancelled = detail(&app, "sam", &original).await;
    assert_eq!(cancelled["status"], "cancelled");
    assert!(cancelled["cancel_state"].is_null());
    assert_eq!(super::ac_cart::rows(&app, "commerce_carts").await, 0);
    assert_eq!(super::payment::stock(&app).await, 3);

    let second = placed(&app, 1).await;
    super::order_lifecycle::paid(&app, &second).await;
    let paid = detail(&app, "sam", &second).await;
    assert!(paid["cancel_state"].is_null());
    let response = dispatch(&app, "sam", &cancel, &paid).await;
    assert_eq!(response.status, 409, "{}", response.text());
    assert_eq!(detail(&app, "sam", &second).await["status"], "paid");
}

#[laravel::test]
async fn ac_oadmin_19_cancellation_shows_provider_pending_blocked_or_completed() {
    let app = Box::pin(super::ac_orders::boot_shop(
        builder_with(|c| {
            c.payment_gateways(EN, &["mollie"]);
        })
        .env("COMMERCE_MOLLIE_KEY", "test_checkout"),
    ))
    .await;
    let mollie = super::payment::fake(&app).await;
    let cancel = control(&app, CANCEL, None).await;
    let pending = super::payment::opened(&app).await;
    let before = detail(&app, "sam", &pending.order).await;
    assert_eq!(before["cancel_state"], "available");
    let response = dispatch(&app, "sam", &cancel, &before).await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert_eq!(
        cancel["success"]["toast"]["text"],
        "{status, select, cancelled {Order cancelled.} other {Cancellation requested.}}"
    );
    assert_eq!(
        cancel["success"]["toast"]["args"]["status"],
        json!({"output":"status"})
    );
    let requested = detail(&app, "sam", &pending.order).await;
    assert_eq!(requested["status"], "awaiting_payment");
    assert_eq!(requested["cancel_state"], "pending");
    super::payment::sync(&app).await;
    let closed = detail(&app, "sam", &pending.order).await;
    assert_eq!(closed["status"], "cancelled");
    assert!(closed["cancel_state"].is_null());

    let blocked = super::payment::opened(&app).await;
    mollie.status(&mollie.id(), "pending");
    let update = super::payment::webhook(&app, &mollie.attempt(), &mollie.id()).await;
    assert_eq!(update.status, 200, "{}", update.text());
    let displayed = detail(&app, "sam", &blocked.order).await;
    assert_eq!(displayed["cancel_state"], "blocked");
    let refused = dispatch(&app, "sam", &cancel, &displayed).await;
    assert_eq!(refused.status, 409, "{}", refused.text());

    mollie.status(&mollie.id(), "paid");
    let update = super::payment::webhook(&app, &mollie.attempt(), &mollie.id()).await;
    assert_eq!(update.status, 200, "{}", update.text());
    let stale = dispatch(&app, "sam", &cancel, &displayed).await;
    assert_eq!(stale.status, 409, "{}", stale.text());
    assert_eq!(detail(&app, "sam", &blocked.order).await["status"], "paid");
}

#[laravel::test]
async fn ac_oadmin_20_fulfilment_requires_payment_and_keeps_stock_unchanged() {
    let app = app().await;
    super::ac_orders::set_stock(&app, json!(3)).await;
    let original = placed(&app, 1).await;
    let awaiting = detail(&app, "sam", &original).await;
    let fulfil = control(&app, FULFILL, None).await;
    assert!(fulfil["confirm"].is_object());
    assert_eq!(fulfil["input"]["order"], json!({"record":"id"}));
    let refused = dispatch(&app, "sam", &fulfil, &awaiting).await;
    assert_eq!(refused.status, 409, "{}", refused.text());

    super::order_lifecycle::paid(&app, &original).await;
    let displayed = detail(&app, "sam", &original).await;
    assert_eq!(displayed["status"], "paid");
    let success = dispatch(&app, "sam", &fulfil, &displayed).await;
    assert_eq!(success.status, 200, "{}", success.text());
    let fulfilled = detail(&app, "sam", &original).await;
    assert_eq!(fulfilled["status"], "fulfilled");
    assert_eq!(fulfilled["version"], 3);
    assert_eq!(super::payment::stock(&app).await, 2);
}

#[laravel::test]
async fn ac_oadmin_21_both_vat_outcomes_record_the_reviewer_without_moving_money() {
    let app = app().await;
    let _vies = super::order_input::fake_valid(&app).await;
    for outcome in ["vat_due", "correction_required"] {
        let control = control(&app, REVIEW, Some(outcome)).await;
        let original = order_with_vat_review(&app).await;
        let before = detail(&app, "sam", &original).await;
        assert_eq!(before["vat_review"], "pending");
        let response = dispatch(&app, "sam", &control, &before).await;
        assert_eq!(response.status, 200, "{}", response.text());
        let after = detail(&app, "sam", &original).await;
        assert_eq!(after["vat_review"], outcome);
        assert_eq!(
            after["vat_reviewed_by"]["user"],
            app.id("user.sam").to_string()
        );
        assert_eq!(
            after["vat_reviewed_at"],
            crate::ops::time::wire(app.clock().now())
        );
        for name in ["net", "tax", "gross", "status"] {
            assert_eq!(after[name], before[name]);
        }
    }
    for table in ["commerce_payments", "commerce_refunds"] {
        assert_eq!(super::ac_cart::rows(&app, table).await, 0);
    }
}

#[laravel::test]
async fn ac_oadmin_22_outdated_assessments_show_reload_and_keep_one_audit_entry() {
    let app = app().await;
    let _vies = super::order_input::fake_valid(&app).await;
    let original = order_with_vat_review(&app).await;
    let first = detail(&app, "sam", &original).await;
    let second = detail(&app, "ada", &original).await;
    let due = control(&app, REVIEW, Some("vat_due")).await;
    let correction = control(&app, REVIEW, Some("correction_required")).await;
    assert_eq!(
        correction["errors"]["stale_version"]["text"],
        "This order changed. Reload it before trying again."
    );
    let success = dispatch(&app, "sam", &due, &first).await;
    assert_eq!(success.status, 200, "{}", success.text());
    let audit = super::ac_orders::audit(&app).await;
    let events = app.events().len();

    let refused = dispatch(&app, "ada", &correction, &second).await;
    assert_eq!(refused.status, 409, "{}", refused.text());
    assert_eq!(refused.json()["error"]["kind"], "stale_version");
    assert_eq!(
        detail(&app, "ada", &original).await["vat_review"],
        "vat_due"
    );
    assert_eq!(super::ac_orders::audit(&app).await, audit);
    assert_eq!(app.events().len(), events);
}

async fn order_with_vat_review(app: &TestApp) -> Value {
    let cart = add(app, EN, 1).await;
    let mut buyer = super::order_input::german();
    buyer["vat_number"] = json!("DE123456789");
    let placed = place_on(app, EN, &cart, buyer).await;
    super::ac_orders::order(app, placed["number"].as_str().unwrap()).await
}
