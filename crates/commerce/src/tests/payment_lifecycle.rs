//! Deadlines, interrupted requests, cancellation and exceptional receipts.

use std::time::Duration;

use laravel::http::Method;
use laravel::str::Uuid;
use oxleaf::ErrorKind;
use oxleaf::action::ContentEvent as _;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::ac_cart::{rows, set_prices};
use super::ac_orders::{
    EN, NL, add, follow, input, ok, place_on, request, set_stock, shop_with_payments,
};
use super::fixture;
use super::payment::{
    Guest, MollieFake, current, detail, fake, guest, guest_with, opened, paid_events, shop, start,
    stock, sync, webhook,
};
use super::payment_checkout::Local;
use crate::markets::CommerceSettings;

async fn notify(app: &TestApp, mollie: &MollieFake, status: &str) {
    mollie.status(&mollie.id(), status);
    let response = webhook(app, &mollie.attempt(), &mollie.id()).await;
    assert_eq!(response.status, 200, "{}", response.text());
}

async fn locked(app: &TestApp, buyer: &Guest) {
    assert_eq!(current(app, buyer).await["status"], "awaiting_payment");
    let cart = ok(&request(app, EN, &buyer.cookie, "GET", "", Value::Null).await);
    assert_eq!(cart["locked"], true);
}

#[laravel::test]
async fn ac_pay_10_the_payment_deadline_expires_an_idle_order_but_keeps_its_receipt() {
    let (app, mollie) = shop().await;
    let buyer = guest(&app, EN).await;
    assert_eq!(buyer.order["expires_at"], "2026-12-16T12:00:00Z");
    let before = mollie.http.sent().len();
    app.clock().advance(Duration::from_hours(24));
    assert_eq!(start(&app, &buyer.link, json!({})).await.status, 409);
    sync(&app).await;
    sync(&app).await;
    let expired = current(&app, &buyer).await;
    assert_eq!(expired["status"], "expired");
    assert_eq!(expired["version"], 2);
    assert_eq!(
        app.events()
            .iter()
            .filter(|e| e.name() == "OrderExpired")
            .count(),
        1
    );
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    assert_eq!(rows(&app, "commerce_payments").await, 0);
    assert_eq!(stock(&app).await, 3);
    mollie.http.assert_sent_count(before);
    app.clock().advance(Duration::from_secs(29 * 86400 - 1));
    let receipt = ok(&follow(&app, &buyer.link).await);
    assert_eq!(
        receipt,
        json!({"status":"expired","currency":"EUR","net":2058,"tax":432,"gross":2490,"shipping":495})
    );
    app.clock().advance(Duration::from_secs(1));
    assert_eq!(follow(&app, &buyer.link).await.status, 403);
}

#[laravel::test]
async fn the_configured_window_applies_only_to_new_orders() {
    let app = shop_with_payments(|c| {
        c.payment_window_hours(6).payment_gateways(EN, &["mollie"]);
    })
    .await;
    let mollie = fake(&app).await;
    let first = guest(&app, EN).await;
    assert_eq!(first.order["expires_at"], "2026-12-15T18:00:00Z");
    let mut settings = (*app.resolve::<CommerceSettings>()).clone();
    settings.payment_window = Duration::from_hours(12);
    app.app().swap(settings);
    let second = guest(&app, EN).await;
    assert_eq!(second.order["expires_at"], "2026-12-16T00:00:00Z");
    app.clock().advance(Duration::from_hours(6));
    sync(&app).await;
    assert_eq!(current(&app, &first).await["status"], "expired");
    locked(&app, &second).await;
    assert_eq!(
        ok(&start(&app, &second.link, json!({})).await)["status"],
        "open"
    );
    assert_eq!(mollie.creates().len(), 1);
}

#[test]
fn the_payment_window_must_be_positive_and_fit_a_timestamp() {
    for hours in [0, u32::MAX] {
        let mut builder = crate::CommerceBuilder::default();
        builder.market(fixture::eu()).payment_window_hours(hours);
        assert!(crate::markets::check(&builder, &[], &[EN, NL]).is_err());
    }
}

async fn red_variant(app: &TestApp) -> Value {
    let variant = fixture::variant_id(app, "HO-RED").await;
    app.as_user("ada")
        .read_json("commerce_variant_get", json!({"variant":variant}))
        .await
        .expect("red hoodie")
}

pub(super) async fn reach_stock_limit(app: &TestApp, mollie: &MollieFake) {
    let red = red_variant(app).await;
    // At zero weight and a free bulk price even the largest quantity costs only shipping.
    let ada = app.as_user("ada");
    ada.dispatch_json(
        "commerce_variant_update",
        json!({
            "variant":red["id"], "base_version":red["version"], "weight_g":0,"stock":null
        }),
    )
    .await
    .expect("allow a bulk order");
    set_prices(
        app,
        json!([{"variant":red["id"],"currency":"EUR","min_quantity":10,"amount":0}]),
    )
    .await;
    let cookie = add(app, EN, i64::MAX).await;
    let bulk = place_on(app, EN, &cookie, input()).await;
    assert_eq!(bulk["gross"], 495);
    let single = guest(app, EN).await;
    set_stock(app, json!(0)).await;
    for link in [bulk["link"].as_str().unwrap(), &single.link] {
        ok(&start(app, link, json!({})).await);
        notify(app, mollie, "paid").await;
    }
}

#[laravel::test]
async fn ac_pay_11_a_verified_receipt_survives_stock_overflow_until_correction() {
    let (app, mollie) = shop().await;
    let buyer = opened(&app).await;
    let (attempt, id) = (mollie.attempt(), mollie.id());
    notify(&app, &mollie, "failed").await;
    let queued = schedule(&app, &buyer).await;
    reach_stock_limit(&app, &mollie).await;
    let ada = app.as_user("ada");
    let before = red_variant(&app).await;
    assert_eq!(before["stock"], i64::MIN);
    assert_eq!(paid_events(&app), 2);
    mollie.status(&id, "paid");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    let receipt = detail(&app, &attempt).await;
    assert_eq!(receipt["status"], "paid");
    assert_eq!(receipt["attention"], "stock_out_of_range");
    let review = ada
        .dispatch_json(
            "commerce_payment_review",
            json!({"payment":attempt,"base_version":receipt["version"]}),
        )
        .await;
    assert_eq!(
        review.expect_err("the receipt still needs settlement").kind,
        ErrorKind::Conflict
    );
    assert_eq!(
        detail(&app, &attempt).await["attention"],
        "stock_out_of_range"
    );
    app.scope(async || crate::payments::start::process(Uuid::parse_str(&queued).unwrap()).await)
        .await
        .expect("recheck the queued attempt before submitting it");
    assert_eq!(mollie.creates().len(), 3);
    assert_eq!(start(&app, &buyer.link, json!({})).await.status, 409);
    app.clock().advance(Duration::from_hours(24));
    sync(&app).await;
    assert_eq!(current(&app, &buyer).await, buyer.order);
    locked(&app, &buyer).await;
    assert_eq!(red_variant(&app).await, before);
    assert_eq!(paid_events(&app), 2);

    set_stock(&app, json!(3)).await;
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    assert_eq!(current(&app, &buyer).await["status"], "paid");
    assert!(detail(&app, &attempt).await["attention"].is_null());
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    assert_eq!(stock(&app).await, 2);
    assert_eq!(paid_events(&app), 3);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    assert_eq!(mollie.creates().len(), 3);
}

async fn schedule(app: &TestApp, buyer: &Guest) -> String {
    let queued = app
        .as_user("ada")
        .dispatch_json("commerce_payment_start", json!({"order":buyer.order["id"]}))
        .await
        .expect("request payment after placement");
    assert_eq!(queued["status"], "requested");
    queued["id"].as_str().unwrap().to_owned()
}

#[laravel::test]
async fn ac_pay_19_recovery_reuses_a_committed_request_and_submits_unclaimed_work_once() {
    let (app, mollie) = shop().await;
    let first = guest(&app, EN).await;
    let interrupted = schedule(&app, &first).await;
    let unknown = Uuid::parse_str(&interrupted).unwrap();
    app.scope(async || {
        let claimed = crate::payments::start::claim(unknown)
            .await
            .unwrap()
            .expect("claimed once");
        let _lost_reply = claimed.provider.create(&claimed.request).await.unwrap();
    })
    .await;
    assert_eq!(detail(&app, &interrupted).await["status"], "creating");
    let other = guest(&app, EN).await;
    let untouched = schedule(&app, &other).await;
    assert_eq!(mollie.creates().len(), 1);

    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    sync(&app).await;
    let requests = mollie.creates();
    let interrupted_posts: Vec<_> = requests
        .iter()
        .filter(|r| r.has_header("idempotency-key", &interrupted))
        .collect();
    assert_eq!(interrupted_posts.len(), 2);
    assert_eq!(interrupted_posts[0].data(), interrupted_posts[1].data());
    assert_eq!(
        requests
            .iter()
            .filter(|r| r.has_header("idempotency-key", &untouched))
            .count(),
        1
    );
    assert_eq!(detail(&app, &interrupted).await["status"], "open");
    assert_eq!(detail(&app, &untouched).await["status"], "open");
    assert_eq!(rows(&app, "commerce_payments").await, 2);
    assert_eq!(stock(&app).await, 3);
}

#[laravel::test]
async fn recovery_after_a_crashed_scheduler_still_has_time_to_submit_the_original_request() {
    let (app, mollie) = shop().await;
    let buyer = guest(&app, EN).await;
    let attempt = schedule(&app, &buyer).await;
    let id = Uuid::parse_str(&attempt).unwrap();
    app.scope(async || crate::payments::start::claim(id).await)
        .await
        .unwrap()
        .expect("claimed just before the scheduler stopped");
    assert!(mollie.creates().is_empty());
    // The following tick after the previous runner's lock expires must still be safe.
    app.clock()
        .advance(crate::provider::PAYMENT_SYNC_LEASE + Duration::from_mins(1));
    sync(&app).await;
    sync(&app).await;
    assert_eq!(mollie.creates().len(), 1);
    assert!(mollie.creates()[0].has_header("idempotency-key", &attempt));
    assert_eq!(detail(&app, &attempt).await["status"], "open");
}

#[laravel::test]
async fn a_failed_create_cannot_starve_other_queued_orders() {
    let (app, mollie) = shop().await;
    let one = schedule(&app, &guest(&app, EN).await).await;
    let two = schedule(&app, &guest(&app, EN).await).await;
    mollie.fail_create();
    sync(&app).await;
    let outcomes = [detail(&app, &one).await, detail(&app, &two).await];
    for status in ["uncertain", "open"] {
        assert!(outcomes.iter().any(|value| value["status"] == status));
    }
    assert_eq!(mollie.creates().len(), 2);
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    assert_eq!(mollie.creates().len(), 3);
    for id in [one, two] {
        assert_eq!(detail(&app, &id).await["status"], "open");
    }
}

#[laravel::test]
async fn ac_pay_24_a_live_attempt_can_only_resume_its_existing_checkout_or_wait() {
    let app = shop_with_payments(|c| {
        c.payment_provider(Local)
            .payment_gateways(EN, &["mollie", "local"]);
    })
    .await;
    let mollie = fake(&app).await;
    let mut details = input();
    details["gateway"] = json!("mollie");
    let buyer = guest_with(&app, EN, details.clone()).await;
    let submit = || Box::pin(start(&app, &buyer.link, json!({})));
    let first = ok(&submit().await);
    assert!(first["checkout_url"].is_string());
    assert_eq!(ok(&submit().await), first);
    for status in ["pending", "authorized"] {
        notify(&app, &mollie, status).await;
        assert!(ok(&submit().await)["checkout_url"].is_null());
        let switch = start(&app, &buyer.link, json!({"gateway":"local"})).await;
        assert_eq!(switch.status, 409);
    }
    let second = guest_with(&app, EN, details).await;
    mollie.fail_create();
    for _ in 0..2 {
        let result = ok(&start(&app, &second.link, json!({})).await);
        assert!(result["checkout_url"].is_null());
    }
    assert_eq!(
        start(&app, &second.link, json!({"gateway":"local"}))
            .await
            .status,
        409
    );
    assert_eq!(mollie.creates().len(), 2);
    assert_eq!(rows(&app, "commerce_payments").await, 2);
    assert_eq!(paid_events(&app), 0);
}

#[laravel::test]
async fn ac_pay_25_a_live_payment_outlasts_the_deadline_until_its_outcome_is_known() {
    let (app, mollie) = shop().await;
    let first = opened(&app).await;
    let (attempt, id) = (mollie.attempt(), mollie.id());
    let second = opened(&app).await;
    notify(&app, &mollie, "pending").await;
    app.clock().advance(Duration::from_hours(24));
    sync(&app).await;
    for buyer in [&first, &second] {
        assert_eq!(start(&app, &buyer.link, json!({})).await.status, 409);
        locked(&app, buyer).await;
    }
    assert_eq!(stock(&app).await, 3);

    mollie.status(&id, "paid");
    for _ in 0..2 {
        assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
        notify(&app, &mollie, "failed").await;
    }
    sync(&app).await;
    assert_eq!(current(&app, &first).await["status"], "paid");
    assert_eq!(current(&app, &second).await["status"], "expired");
    assert_eq!(current(&app, &second).await["version"], 2);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    assert_eq!(stock(&app).await, 2);
    assert_eq!(paid_events(&app), 1);
    assert_eq!(mollie.creates().len(), 2);
}

fn target(buyer: &Guest) -> Value {
    json!({"order":buyer.order["id"], "base_version":buyer.order["version"]})
}

const CANCEL: &str = "commerce_order_cancel";

#[laravel::test]
async fn ac_pay_26_authorized_cancellation_waits_for_definitive_non_payment() {
    let (app, mollie) = shop().await;
    let buyer = opened(&app).await;
    let ada = app.as_user("ada");
    let before = mollie.http.sent().len();
    let denied = app
        .as_user("eddie")
        .dispatch_json(CANCEL, target(&buyer))
        .await;
    assert_eq!(
        denied.expect_err("cannot manage this order").kind,
        ErrorKind::PermissionDenied
    );
    let stale = ada
        .dispatch_json(CANCEL, json!({"order":buyer.order["id"],"base_version":2}))
        .await;
    assert_eq!(
        stale.expect_err("stale version").kind,
        ErrorKind::StaleVersion
    );
    mollie.http.assert_sent_count(before);

    ada.dispatch_json(CANCEL, target(&buyer))
        .await
        .expect("request cancellation");
    locked(&app, &buyer).await;
    assert_eq!(start(&app, &buyer.link, json!({})).await.status, 409);
    mollie
        .http
        .assert_not_sent(|r| r.method() == Method::DELETE);
    sync(&app).await;
    sync(&app).await;
    let deletes: Vec<_> = mollie
        .http
        .sent()
        .into_iter()
        .filter(|r| r.method() == Method::DELETE)
        .collect();
    assert_eq!(deletes.len(), 1);
    assert_eq!(
        deletes[0].url(),
        format!("https://api.mollie.com/v2/payments/{}", mollie.id())
    );
    assert_eq!(current(&app, &buyer).await["status"], "cancelled");
    assert_eq!(detail(&app, &mollie.attempt()).await["status"], "canceled");
    assert_eq!(stock(&app).await, 3);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
}

#[laravel::test]
async fn non_cancellable_or_uncertain_attempts_keep_the_order_and_cart_locked() {
    let (app, mollie) = shop().await;
    let pending = opened(&app).await;
    notify(&app, &mollie, "pending").await;
    let uncertain = guest(&app, EN).await;
    mollie.fail_create();
    ok(&start(&app, &uncertain.link, json!({})).await);
    for buyer in [&pending, &uncertain] {
        let result = app
            .as_user("ada")
            .dispatch_json(CANCEL, target(buyer))
            .await;
        assert_eq!(
            result.expect_err("no definitive cancellation").kind,
            ErrorKind::Conflict
        );
        locked(&app, buyer).await;
    }
    mollie
        .http
        .assert_not_sent(|r| r.method() == Method::DELETE);
    assert_eq!(stock(&app).await, 3);
}

#[laravel::test]
async fn a_provider_payment_winning_the_cancellation_race_still_requires_a_webhook() {
    let (app, mollie) = shop().await;
    let buyer = opened(&app).await;
    app.as_user("ada")
        .dispatch_json(CANCEL, target(&buyer))
        .await
        .expect("request cancellation");
    mollie.cancel_status("paid");
    sync(&app).await;
    mollie.http.assert_sent(|r| r.method() == Method::DELETE);
    locked(&app, &buyer).await;
    assert_eq!(stock(&app).await, 3);
    notify(&app, &mollie, "paid").await;
    sync(&app).await;
    assert_eq!(current(&app, &buyer).await["status"], "paid");
    assert_eq!(stock(&app).await, 2);
    assert_eq!(paid_events(&app), 1);
    assert_eq!(rows(&app, "commerce_refunds").await, 0);
}

#[laravel::test]
async fn ac_pay_27_a_late_or_second_receipt_is_flagged_and_refunded_only_by_its_own_id() {
    let (app, mollie) = shop().await;
    let ada = app.as_user("ada");
    for (outcome, reason, remaining_stock) in [
        ("cancelled", "late_payment", 3),
        ("expired", "late_payment", 3),
        ("paid", "duplicate_payment", 2),
    ] {
        let buyer = opened(&app).await;
        let (attempt, id) = (mollie.attempt(), mollie.id());
        notify(&app, &mollie, "failed").await;
        match outcome {
            "cancelled" => {
                ada.dispatch_json(CANCEL, target(&buyer))
                    .await
                    .expect("cancel after failure");
            }
            "expired" => {
                app.clock().advance(Duration::from_hours(24));
                sync(&app).await;
            }
            _ => {
                ok(&start(&app, &buyer.link, json!({})).await);
                notify(&app, &mollie, "paid").await;
            }
        }
        let original = current(&app, &buyer).await;
        assert_eq!(original["status"], outcome);
        mollie.status(&id, "paid");
        for _ in 0..2 {
            assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
        }
        let work = ada
            .read_json(
                "commerce_payment_list",
                json!({"attention":true,"order":buyer.order["id"]}),
            )
            .await
            .expect("worklist");
        assert_eq!(work["total"], 1);
        assert_eq!(work["items"][0]["id"], attempt);
        assert_eq!(work["items"][0]["attention"], reason);
        assert_eq!(current(&app, &buyer).await, original);
        assert_eq!(stock(&app).await, remaining_stock);
        let url = format!("https://api.mollie.com/v2/payments/{id}/refunds");
        mollie.http.assert_not_sent(|r| r.url() == url);
        mollie.refund_status("refunded");
        let input = json!({"payment":attempt,"request_id":Uuid::new_v4()});
        for _ in 0..2 {
            ada.dispatch_json("commerce_payment_refund", input.clone())
                .await
                .expect("return this receipt");
            sync(&app).await;
        }
        let refunds: Vec<_> = mollie
            .http
            .sent()
            .into_iter()
            .filter(|r| r.url() == url && r.method() == Method::POST)
            .collect();
        assert_eq!(refunds.len(), 1);
        assert_eq!(
            refunds[0].data()["amount"],
            json!({"currency":"EUR","value":"24.90"})
        );
        assert_eq!(detail(&app, &attempt).await["refunded"], 2490);
        assert_eq!(current(&app, &buyer).await, original);
        assert_eq!(stock(&app).await, remaining_stock);
    }
    assert_eq!(rows(&app, "commerce_refunds").await, 3);
    assert_eq!(paid_events(&app), 1);
}
