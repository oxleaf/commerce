//! Order state, stock, cart retirement and VAT review through the dispatcher.

use std::time::Duration;

use oxleaf::action::{ContentEvent, Principal};
use oxleaf::auth::CreateToken;
use oxleaf::id::UserId;
use oxleaf::testing::TestApp;
use oxleaf::{Error, ErrorKind};
use serde_json::{Value, json};

use super::ac_cart::{host, rows, set_prices, set_stock_for};
use super::ac_orders::{
    EN, NL, add, add_variant, input, ok, order, place_on, placed, request, set_stock, shop,
};
use super::fixture;
use super::order_input::{fake_valid, german};
use crate::Commerce;

const CANCEL: &str = "commerce_order_cancel";
const FULFILL: &str = "commerce_order_fulfill";
const CONFIRM: &str = "commerce_order_payment_confirm";
const EXPIRE: &str = "commerce_order_expire";
const REVIEW: &str = "commerce_order_vat_review";

async fn token(app: &TestApp, name: &str, scopes: Value) -> Principal {
    let created = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: name.to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({"demo-en":scopes})).expect("scopes"),
        })
        .await
        .expect("a site token");
    Principal::mcp(
        created.token,
        UserId::from_uuid(app.id("user.ada")).expect("ada"),
    )
}

fn target(order: &Value) -> Value {
    json!({"order":order["id"], "base_version":order["version"]})
}

async fn internal(app: &TestApp, action: &str, order: &Value) -> Result<Value, Error> {
    app.assert_writes_in_actions::<Commerce, _>(Box::pin(
        app.as_principal(Principal::extension::<Commerce>())
            .dispatch_json(action, json!({"order":order["id"]})),
    ))
    .await
}

/// Supply the verified receipt that the internal order transition consumes. The provider
/// and webhook tests exercise the HTTP path independently.
async fn receipt(app: &TestApp, order: &Value) {
    use crate::payments::{self, Amount, Mode, Payment, PaymentStatus};
    use crate::prices::stored_currency;

    if current(app, order).await["status"] != "awaiting_payment" {
        return;
    }
    let order_id = serde_json::from_value(order["id"].clone()).expect("order id");
    if app
        .scope(async || payments::active(order_id).await)
        .await
        .expect("active attempt")
        .is_some_and(|p| p.confirmed_at.is_some())
    {
        return;
    }
    let payment = app
        .as_user("ada")
        .dispatch_json("commerce_payment_start", json!({"order":order_id}))
        .await
        .expect("start local payment");
    let id = serde_json::from_value(payment["id"].clone()).expect("payment id");
    app.scope(async || {
        payments::start::process(id).await?;
        let attempt = payments::find(id).await?;
        let verified = Payment {
            id: attempt.provider_id.clone().expect("local payment"),
            reference: id,
            status: PaymentStatus::Paid,
            amount: Amount::new(attempt.amount, stored_currency(&attempt.currency)?),
            mode: Mode::Test,
            checkout_url: None,
            cancelable: false,
            refundable: None,
            charged_back: 0,
            refunds: vec![],
        };
        payments::sync::record(&attempt, verified, true).await
    })
    .await
    .expect("verified payment");
}

pub(super) async fn paid(app: &TestApp, order: &Value) -> Value {
    receipt(app, order).await;
    internal(app, CONFIRM, order)
        .await
        .expect("confirmed payment")
}

async fn variant(app: &TestApp, sku: &str) -> Value {
    let id = fixture::variant_id(app, sku).await;
    app.as_user("ada")
        .read_json("commerce_variant_get", json!({"variant":id}))
        .await
        .expect("variant")
}

async fn log(app: &TestApp) -> Value {
    app.as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log")
}

async fn place_cart(app: &TestApp, site: &str, cookie: &str, details: Value) -> Value {
    let response = place_on(app, site, cookie, details).await;
    order(app, response["number"].as_str().expect("number")).await
}

async fn current(app: &TestApp, record: &Value) -> Value {
    order(app, record["number"].as_str().expect("number")).await
}

#[laravel::test]
async fn ac_order_18_cancellation_is_authorized_versioned_and_audited() {
    let app = shop().await;
    set_stock(&app, json!(3)).await;
    let original = placed(&app, 1).await;
    let reader = token(&app, "Reader", json!(["view"])).await;
    let writer = token(&app, "Writer", json!(["view", "edit"])).await;
    let before = log(&app).await;
    for action in [CANCEL, FULFILL] {
        let denied = app
            .as_principal(reader.clone())
            .dispatch_json(action, target(&original))
            .await
            .expect_err("the token can only read orders");
        assert_eq!(denied.kind, ErrorKind::PermissionDenied);
        assert_eq!(
            denied.to_json()["error"]["permission"],
            "commerce.orders.manage"
        );
    }
    let stale = app
        .as_principal(writer.clone())
        .dispatch_json(CANCEL, json!({"order":original["id"],"base_version":2}))
        .await
        .expect_err("version one");
    assert_eq!(stale.kind, ErrorKind::StaleVersion);
    assert_eq!(current(&app, &original).await, original);
    assert_eq!(log(&app).await, before);
    let cancelled = app
        .as_principal(writer.clone())
        .dispatch_json(CANCEL, target(&original))
        .await
        .expect("cancel");
    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(cancelled["version"], 2);
    assert_eq!(variant(&app, "HO-RED").await["stock"], 3);
    let entry = &log(&app).await["items"][0];
    assert_eq!(entry["action"], "CancelOrder");
    assert_eq!(entry["source"], "mcp");
    assert_eq!(entry["actor"]["token"], json!(writer.actor())["token"]);
    assert_eq!(entry["actor"]["user"], json!(app.id("user.ada")));
}

#[laravel::test]
async fn ac_order_19_only_payment_confirmation_deducts_stock_and_emits_once() {
    let app = shop().await;
    set_stock(&app, json!(3)).await;
    let original = placed(&app, 2).await;
    let writer = token(&app, "Order writer", json!(["view", "edit"])).await;
    let input = json!({"order":original["id"]});
    for denied in [
        app.as_user("ada")
            .dispatch_json(CONFIRM, input.clone())
            .await,
        app.as_principal(writer).dispatch_json(CONFIRM, input).await,
    ] {
        assert_eq!(
            denied.expect_err("manual confirmation").kind,
            ErrorKind::PermissionDenied
        );
    }
    let guest = app
        .request("POST", "/commerce/demo-en/orders")
        .host(&host(&app, EN))
        .header("sec-fetch-site", "same-origin")
        .header("accept", "application/json")
        .json(json!({"order":original["id"],"status":"paid"}))
        .send()
        .await;
    assert!((400..500).contains(&guest.status), "{}", guest.text());
    assert_eq!(current(&app, &original).await["status"], "awaiting_payment");
    assert_eq!(
        internal(&app, CONFIRM, &original)
            .await
            .expect_err("no verified payment")
            .kind,
        ErrorKind::Conflict
    );
    let before = variant(&app, "HO-RED").await;
    assert_eq!(before["stock"], 3);
    let confirmed = paid(&app, &original).await;
    assert_eq!(confirmed["status"], "paid");
    assert_eq!(confirmed["oversold"], false);
    let after = variant(&app, "HO-RED").await;
    assert_eq!(after["stock"], 1);
    assert_eq!(
        after["version"],
        before["version"].as_u64().expect("version") + 1
    );
    let audit = log(&app).await;
    assert_eq!(audit["items"][0]["action"], "ConfirmOrderPayment");
    assert_eq!(paid(&app, &original).await, confirmed);
    assert_eq!(variant(&app, "HO-RED").await, after);
    assert_eq!(log(&app).await, audit);
    let events: Vec<_> = app
        .events()
        .into_iter()
        .filter(|e| e.name() == "OrderPaid")
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].to_json()["order"], original["id"]);
}

#[laravel::test]
async fn ac_order_20_a_shortage_is_flagged_on_payment_and_untracked_stock_stays_null() {
    let app = shop().await;
    set_stock(&app, json!(2)).await;
    let ada = app.as_user("ada");
    let blue = variant(&app, "HO-BLUE").await;
    set_prices(
        &app,
        json!([{"variant":blue["id"],"currency":"EUR","amount":1595}]),
    )
    .await;
    let cookie = add(&app, EN, 2).await;
    let response = request(
        &app,
        EN,
        &cookie,
        "POST",
        "/lines",
        json!({"variant":blue["id"]}),
    )
    .await;
    assert_eq!(ok(&response)["lines"].as_array().expect("lines").len(), 2);
    let original = place_cart(&app, EN, &cookie, input()).await;
    set_stock(&app, json!(1)).await;
    let before = variant(&app, "HO-RED").await;
    let confirmed = paid(&app, &original).await;
    assert_eq!(confirmed["status"], "paid");
    assert_eq!(confirmed["oversold"], true);
    assert_eq!(current(&app, &original).await["oversold"], true);
    let stale = ada
        .dispatch_json(
            "commerce_variant_update",
            json!({
                "variant":before["id"],"base_version":before["version"],"stock":1
            }),
        )
        .await
        .expect_err("the payment advanced the variant version");
    assert_eq!(stale.kind, ErrorKind::StaleVersion);
    assert_eq!(variant(&app, "HO-RED").await["stock"], -1);
    let untracked = variant(&app, "HO-BLUE").await;
    assert_eq!(untracked.get("stock"), Some(&Value::Null));
    assert_eq!(untracked["version"], blue["version"]);
}

#[laravel::test]
async fn ac_order_21_fulfillment_and_expiry_require_the_right_order_state() {
    let app = shop().await;
    set_stock(&app, json!(3)).await;
    let first = placed(&app, 1).await;
    let ada = app.as_user("ada");
    let before = log(&app).await;
    let denied = ada
        .dispatch_json(FULFILL, target(&first))
        .await
        .expect_err("awaiting payment");
    assert_eq!(denied.kind, ErrorKind::Conflict);
    let early = internal(&app, EXPIRE, &first)
        .await
        .expect_err("before payment deadline");
    assert_eq!(early.kind, ErrorKind::Conflict);
    assert_eq!(current(&app, &first).await, first);
    assert_eq!(log(&app).await, before);
    let confirmed = paid(&app, &first).await;
    let fulfilled = ada
        .dispatch_json(FULFILL, target(&confirmed))
        .await
        .expect("fulfill paid order");
    assert_eq!(fulfilled["status"], "fulfilled");
    assert_eq!(fulfilled["version"], 3);
    assert_eq!(paid(&app, &first).await, fulfilled);
    assert_eq!(variant(&app, "HO-RED").await["stock"], 2);
    let second = placed(&app, 1).await;
    app.clock().advance(Duration::from_hours(24));
    let expired = internal(&app, EXPIRE, &second)
        .await
        .expect("payment window elapsed");
    assert_eq!(expired["status"], "expired");
    assert_eq!(expired["version"], 2);
    assert_eq!(variant(&app, "HO-RED").await["stock"], 2);
    let audit = log(&app).await;
    assert_eq!(
        internal(&app, CONFIRM, &second)
            .await
            .expect_err("expired")
            .kind,
        ErrorKind::Conflict
    );
    assert_eq!(current(&app, &second).await["version"], 2);
    assert_eq!(log(&app).await, audit);
}

#[laravel::test]
async fn ac_order_24_cancelled_and_expired_orders_retire_the_original_cart() {
    let app = shop().await;
    set_stock(&app, json!(3)).await;
    let ada = app.as_user("ada");
    for status in ["cancelled", "expired"] {
        let cookie = add(&app, EN, 1).await;
        let original = place_cart(&app, EN, &cookie, input()).await;
        if status == "cancelled" {
            ada.dispatch_json(CANCEL, target(&original))
                .await
                .expect("cancel");
        } else {
            app.clock().advance(Duration::from_hours(24));
            internal(&app, EXPIRE, &original).await.expect("expiry");
        }
        let stored = current(&app, &original).await;
        assert_eq!(stored["status"], status);
        assert_eq!(stored["number"], original["number"]);
        assert_eq!(stored["gross"], 2490);
        assert_eq!(variant(&app, "HO-RED").await["stock"], 3);
        for table in ["commerce_carts", "commerce_cart_lines"] {
            assert_eq!(rows(&app, table).await, 0);
        }
        let fresh = request(&app, EN, &cookie, "GET", "", Value::Null).await;
        assert_eq!(ok(&fresh)["lines"], json!([]));
    }
    let third = placed(&app, 1).await;
    let confirmed = paid(&app, &third).await;
    assert_eq!(
        ada.dispatch_json(CANCEL, target(&confirmed))
            .await
            .expect_err("paid")
            .kind,
        ErrorKind::Conflict
    );
    assert_eq!(current(&app, &third).await["status"], "paid");
}

async fn pending(app: &TestApp, actor: &Principal) -> Value {
    app.as_principal(actor.clone())
        .read_json("commerce_order_list", json!({"vat_review":"pending"}))
        .await
        .expect("open assessments")
}

async fn german_order(app: &TestApp, site: &str) -> Value {
    let cookie = add(app, site, 1).await;
    place_cart(app, site, &cookie, german()).await
}

#[laravel::test]
async fn ac_order_27_the_vat_worklist_respects_sites_and_records_a_decision_without_a_refund() {
    let app = shop().await;
    let _vies = fake_valid(&app).await;
    let reviewer = token(&app, "Reviewer", json!(["view", "edit"])).await;
    let viewer = token(&app, "Viewer", json!(["view"])).await;
    let english = german_order(&app, EN).await;
    let confirmed = paid(&app, &english).await;
    let dutch = german_order(&app, NL).await;
    let visible = pending(&app, &reviewer).await;
    assert_eq!(visible["total"], 1);
    assert_eq!(visible["items"][0]["id"], english["id"]);
    let admin = app.as_user("ada");
    let all = admin
        .read_json("commerce_order_list", json!({"vat_review":"pending"}))
        .await
        .expect("all sites");
    assert_eq!(all["total"], 2);
    let mut correction = target(&confirmed);
    correction["outcome"] = json!("correction_required");
    let denied = app
        .as_principal(viewer)
        .dispatch_json(REVIEW, correction.clone())
        .await
        .expect_err("view only");
    assert_eq!(denied.kind, ErrorKind::PermissionDenied);
    let decision = app
        .as_principal(reviewer.clone())
        .dispatch_json(REVIEW, correction.clone())
        .await
        .expect("decision recorded");
    assert_eq!(decision["version"], 3);
    assert_eq!(pending(&app, &reviewer).await["total"], 0);
    let stored = current(&app, &english).await;
    assert_eq!(stored["vat_review"], "correction_required");
    assert_eq!(
        stored["vat_reviewed_at"],
        crate::ops::time::wire(app.clock().now())
    );
    assert_eq!(
        stored["vat_reviewed_by"],
        json!({"kind":"token","id":json!(reviewer.actor())["token"]})
    );
    assert_eq!(stored["status"], "paid");
    assert_eq!(stored["tax"], 454);
    assert_eq!(stored["gross"], 2843);
    correction["base_version"] = decision["version"].clone();
    assert_eq!(
        admin
            .dispatch_json(REVIEW, correction)
            .await
            .expect_err("already reviewed")
            .kind,
        ErrorKind::Conflict
    );
    let mut due = target(&dutch);
    due["outcome"] = json!("vat_due");
    assert_eq!(
        admin.dispatch_json(REVIEW, due).await.expect("VAT is due")["vat_review"],
        "vat_due"
    );
    let third = german_order(&app, EN).await;
    admin
        .dispatch_json(CANCEL, target(&third))
        .await
        .expect("cancel");
    assert_eq!(pending(&app, &reviewer).await["total"], 0);
    let mut cancelled = target(&current(&app, &third).await);
    cancelled["outcome"] = json!("vat_due");
    assert_eq!(
        admin
            .dispatch_json(REVIEW, cancelled)
            .await
            .expect_err("cancelled")
            .kind,
        ErrorKind::Conflict
    );
}

#[laravel::test]
async fn stock_and_payment_accept_quantities_beyond_a_signed_32_bit_count() {
    const UNITS: i64 = 2_147_483_649;
    let app = shop().await;
    assert_eq!(
        variant(&app, "HO-RED").await.get("stock"),
        Some(&Value::Null)
    );

    let cookie = add(&app, EN, UNITS).await;
    let mut details = input();
    details["shipping_method"] = json!("pickup");
    let original = place_cart(&app, EN, &cookie, details).await;
    set_stock(&app, json!(0)).await;
    let confirmed = paid(&app, &original).await;
    assert_eq!(confirmed["status"], "paid");
    assert_eq!(confirmed["oversold"], true);
    assert_eq!(variant(&app, "HO-RED").await["stock"], -UNITS);

    set_stock(&app, json!(UNITS)).await;
    let restored = variant(&app, "HO-RED").await;
    assert_eq!(restored["stock"], UNITS);
    assert_eq!(restored["weight_g"], 450);
    assert_eq!(paid(&app, &original).await, confirmed);
    assert_eq!(variant(&app, "HO-RED").await["stock"], UNITS);
    set_stock(&app, Value::Null).await;
    assert_eq!(
        variant(&app, "HO-RED").await.get("stock"),
        Some(&Value::Null)
    );
}

#[laravel::test]
async fn widening_stock_keeps_existing_counts_and_untracked_variants() {
    use laravel::db::{self, col};
    const MIGRATION: &str = "2026_12_18_130629_widen_commerce_variant_stock";
    let app = shop().await;
    set_stock(&app, json!(37)).await;
    app.scope(async || {
        db::transaction(async |tx| {
            if tx.driver() == db::Driver::Postgres {
                // Start with the column a shop had before upgrading, with its rows populated.
                tx.schema()
                    .alter("commerce_variants", |table| {
                        table.integer("stock").nullable().change();
                    })
                    .await?;
            }
            let pending = db::table("migrations")
                .filter(col("migration").eq(MIGRATION))
                .delete()
                .await?;
            assert_eq!(pending, 1);
            Ok(())
        })
        .await
    })
    .await
    .expect("prepare the previous schema");
    let result = app.command(&["migrate"]).await;
    assert_eq!(result.exit_code, 0, "{result:?}");
    assert_eq!(variant(&app, "HO-RED").await["stock"], 37);
    assert_eq!(
        variant(&app, "HO-BLUE").await.get("stock"),
        Some(&Value::Null)
    );
    set_stock(&app, json!(2_147_483_649_i64)).await;
    assert_eq!(variant(&app, "HO-RED").await["stock"], 2_147_483_649_i64);
}

#[laravel::test]
async fn payments_across_the_lower_stock_limit() {
    let app = shop().await;
    // Payment processes variants in id order. Let the second one fail after the first write.
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    let (earlier, limited) = if red < blue {
        ("HO-RED", "HO-BLUE")
    } else {
        ("HO-BLUE", "HO-RED")
    };
    let item = variant(&app, limited).await;
    // At zero weight and a free bulk price, even the largest quantity incurs only shipping.
    app.as_user("ada")
        .dispatch_json(
            "commerce_variant_update",
            json!({"variant":item["id"],"base_version":item["version"],"weight_g":0}),
        )
        .await
        .expect("weightless item");
    set_prices(
        &app,
        json!([
            {"variant":blue,"currency":"EUR","amount":1595},
            {"variant":item["id"],"currency":"EUR","min_quantity":10,"amount":0}
        ]),
    )
    .await;
    let single = async |quantity| {
        let cookie = add_variant(&app, EN, limited, quantity).await;
        place_cart(&app, EN, &cookie, input()).await
    };
    let first = single(i64::MAX).await;
    let exact = single(1).await;
    set_stock_for(&app, earlier, json!(3)).await;
    let cookie = add(&app, EN, 1).await;
    let response = request(&app, EN, &cookie, "POST", "/lines", json!({"variant":blue})).await;
    assert_eq!(ok(&response)["lines"].as_array().expect("lines").len(), 2);
    let beyond = place_cart(&app, EN, &cookie, input()).await;
    assert_eq!(first["gross"], 495);
    set_stock_for(&app, limited, json!(0)).await;
    paid(&app, &first).await;
    assert_eq!(variant(&app, limited).await["stock"], -i64::MAX);
    let at_limit = paid(&app, &exact).await;
    assert_eq!(at_limit["oversold"], true);
    let before = variant(&app, limited).await;
    let other = variant(&app, earlier).await;
    assert_eq!(before["stock"], i64::MIN);
    assert_eq!(other["stock"], 3);
    assert_eq!(
        current(&app, &first).await["lines"][0]["quantity"],
        i64::MAX
    );

    receipt(&app, &beyond).await;
    let audit = log(&app).await;
    let events = app.events().len();
    let refused = internal(&app, CONFIRM, &beyond)
        .await
        .expect_err("the remaining stock would be below the signed 64-bit minimum");
    assert_eq!(refused.kind, ErrorKind::Conflict);
    let error = &refused.to_json()["error"];
    assert_eq!(error["reason"], "stock_out_of_range");
    assert_eq!(error["details"]["variant"], item["id"]);
    assert_eq!(current(&app, &beyond).await, beyond);
    assert_eq!(variant(&app, limited).await, before);
    assert_eq!(variant(&app, earlier).await, other);
    assert_eq!(log(&app).await, audit);
    assert_eq!(app.events().len(), events);
    let cart = request(&app, EN, &cookie, "GET", "", Value::Null).await;
    assert_eq!(ok(&cart)["locked"], true);

    set_stock_for(&app, limited, json!(2)).await;
    let confirmed = paid(&app, &beyond).await;
    assert_eq!(confirmed["status"], "paid");
    assert_eq!(confirmed["oversold"], false);
    assert_eq!(paid(&app, &beyond).await, confirmed);
    assert_eq!(variant(&app, limited).await["stock"], 1);
    assert_eq!(variant(&app, earlier).await["stock"], 2);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
}
