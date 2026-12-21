//! Interleavings between notifications, fulfillment, a staff decision and a refund.

use std::time::Duration;

use laravel::str::Uuid;
use oxleaf::ErrorKind;
use serde_json::{Value, json};

use super::ac_orders::{EN, audit, ok, set_stock};
use super::payment::{
    current, detail, guest, opened, paid, paid_events, shop, start, stock, sync, webhook,
};
use super::payment_lifecycle::reach_stock_limit;
use crate::payments;

fn chargeback(payment: &mut Value) {
    payment["amountChargedBack"] = json!({"currency":"EUR","value":"3.00"});
    payment["amountRemaining"] = json!({"currency":"EUR","value":"21.90"});
}

#[laravel::test]
async fn a_slow_paid_lookup_cannot_undo_a_newer_chargeback() {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    let id = Uuid::parse_str(&fake.attempt()).unwrap();
    let (original, stale) = app
        .scope(async || {
            let attempt = payments::find(id).await.unwrap();
            let settings = crate::reads::settings().await.unwrap();
            let provider = settings.payment_provider("mollie").unwrap();
            let old = provider.get(&fake.id()).await.unwrap();
            (attempt, old)
        })
        .await;
    assert_eq!(stale.charged_back, 0);
    fake.update(&fake.id(), chargeback);
    assert_eq!(webhook(&app, &fake.attempt(), &fake.id()).await.status, 200);
    let fresh = detail(&app, &fake.attempt()).await;
    assert_eq!(fresh["charged_back"], 300);
    assert_eq!(fresh["remaining"], 2190);
    let requests = fake.http.sent().len();
    app.scope(async || payments::sync::record(&original, stale, true).await)
        .await
        .expect("recheck the older observation");
    assert_eq!(detail(&app, &fake.attempt()).await, fresh);
    fake.http.assert_sent_count(requests + 1);
}

#[laravel::test]
async fn a_partial_chargeback_and_an_extra_receipt_require_separate_reviews() {
    let (app, fake) = shop().await;
    let buyer = opened(&app).await;
    let (attempt, id) = (fake.attempt(), fake.id());
    fake.status(&id, "failed");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    ok(&start(&app, &buyer.link, json!({})).await);
    fake.status(&fake.id(), "paid");
    assert_eq!(webhook(&app, &fake.attempt(), &fake.id()).await.status, 200);
    fake.status(&id, "paid");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    fake.update(&id, chargeback);
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    let both = detail(&app, &attempt).await;
    assert_eq!(
        both["attention_reasons"],
        json!(["chargeback", "duplicate_payment"])
    );
    let ada = app.as_user("ada");
    let action = "commerce_payment_review";
    let missing = json!({"payment":attempt,"base_version":both["version"]});
    assert_eq!(
        ada.dispatch_json(action, missing)
            .await
            .expect_err("choose the issue")
            .kind,
        ErrorKind::Conflict
    );
    let review = |row: &Value, reason: &str| json!({"payment":attempt,"base_version":row["version"],"reason":reason});
    let first = ada
        .dispatch_json(action, review(&both, "chargeback"))
        .await
        .unwrap();
    assert_eq!(first["attention_reasons"], json!(["duplicate_payment"]));
    assert_eq!(first["reviewed_reason"], "chargeback");
    assert_eq!(
        ada.dispatch_json(action, review(&both, "duplicate_payment"))
            .await
            .unwrap_err()
            .kind,
        ErrorKind::StaleVersion
    );
    let queue = ada
        .read_json("commerce_payment_list", json!({"attention":true}))
        .await
        .unwrap();
    assert_eq!(queue["total"], 1);
    let second = ada
        .dispatch_json(action, review(&first, "duplicate_payment"))
        .await
        .unwrap();
    assert_eq!(second["attention_reasons"], json!([]));
    assert_eq!(second["reviewed_reason"], "duplicate_payment");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    assert_eq!(detail(&app, &attempt).await["attention_reasons"], json!([]));
    let entries = audit(&app).await;
    let outcomes: Vec<_> = entries["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["action"] == "ReviewPayment")
        .map(|item| &item["details"]["reviewed"])
        .collect();
    assert_eq!(json!(outcomes), json!(["duplicate_payment", "chargeback"]));
    assert_eq!(stock(&app).await, 2);
    assert_eq!(paid_events(&app), 1);
}

#[laravel::test]
async fn a_refund_during_stock_recovery_preserves_both_the_receipt_and_deduction() {
    let (app, fake) = shop().await;
    let buyer = opened(&app).await;
    let (receipt, id) = (fake.attempt(), fake.id());
    fake.status(&id, "failed");
    assert_eq!(webhook(&app, &receipt, &id).await.status, 200);
    ok(&start(&app, &buyer.link, json!({})).await);
    let other = fake.attempt();
    assert!(detail(&app, &other).await["checkout_url"].is_string());
    reach_stock_limit(&app, &fake).await;
    fake.status(&id, "paid");
    assert_eq!(webhook(&app, &receipt, &id).await.status, 200);
    assert_eq!(
        detail(&app, &receipt).await["attention"],
        "stock_out_of_range"
    );
    assert!(detail(&app, &other).await.get("checkout_url").is_none());
    assert_eq!(start(&app, &buyer.link, json!({})).await.status, 409);
    fake.refund_status("refunded");
    app.as_user("ada")
        .dispatch_json(
            "commerce_payment_refund",
            json!({"payment":receipt,"request_id":Uuid::new_v4()}),
        )
        .await
        .expect("refund the receipt now");
    sync(&app).await;
    assert_eq!(detail(&app, &receipt).await["refunded"], 2490);
    assert_eq!(current(&app, &buyer).await, buyer.order);
    assert_eq!(stock(&app).await, i64::MIN);
    set_stock(&app, json!(2)).await;
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    sync(&app).await;
    assert_eq!(current(&app, &buyer).await["status"], "paid");
    assert_eq!(detail(&app, &receipt).await["refunded"], 2490);
    assert_eq!(stock(&app).await, 1);
    assert_eq!(paid_events(&app), 3);
}

#[laravel::test]
async fn stock_recovery_cannot_clear_a_bank_reversal() {
    let (app, fake) = shop().await;
    let buyer = opened(&app).await;
    let (attempt, id) = (fake.attempt(), fake.id());
    reach_stock_limit(&app, &fake).await;
    fake.status(&id, "paid");
    fake.update(&id, chargeback);
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    let blocked = detail(&app, &attempt).await;
    assert_eq!(
        blocked["attention_reasons"],
        json!(["chargeback", "stock_out_of_range"])
    );
    set_stock(&app, json!(2)).await;
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    assert_eq!(current(&app, &buyer).await["status"], "paid");
    let applied = detail(&app, &attempt).await;
    assert_eq!(applied["attention_reasons"], json!(["chargeback"]));
    assert_eq!(applied["charged_back"], 300);
    assert_eq!(stock(&app).await, 1);
}

#[laravel::test]
async fn cancellation_audit_distinguishes_immediate_and_pending_results() {
    let (app, _fake) = shop().await;
    for (buyer, expected) in [
        (guest(&app, EN).await, "cancelled"),
        (opened(&app).await, "pending"),
    ] {
        app.as_user("ada")
            .dispatch_json(
                "commerce_order_cancel",
                json!({"order":buyer.order["id"],"base_version":buyer.order["version"]}),
            )
            .await
            .unwrap();
        let entry = &audit(&app).await["items"][0];
        assert_eq!(entry["code"], "commerce.order_cancellation");
        assert_eq!(entry["details"]["outcome"], expected);
    }
    sync(&app).await;
    assert_eq!(
        audit(&app).await["items"][0]["code"],
        "commerce.order_cancelled"
    );
}
