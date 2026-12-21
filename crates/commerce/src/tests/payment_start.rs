//! New attempts require a current payment method. An ambiguous create belongs to the
//! original request, credential and payment window.

use std::collections::BTreeMap;
use std::time::Duration;

use laravel::http::{Method, client};
use laravel::str::Uuid;
use oxleaf::ErrorKind;
use oxleaf::testing::TestApp;
use serde_json::json;

use super::ac_cart::rows;
use super::ac_orders::{EN, input, ok, set_price, set_stock, shop_with_payments};
use super::payment::{
    Guest, MollieFake, current, detail, fake, guest_with, paid_events, start, stock, sync, webhook,
};
use super::payment_checkout::Local;
use crate::markets::CommerceSettings;
use crate::payments::{self, Amount, Mode, Payment, PaymentStatus};

async fn two_gateways(reviewed: &str) -> (TestApp, MollieFake, Guest) {
    let app = shop_with_payments(|settings| {
        settings
            .payment_provider(Local)
            .payment_gateways(EN, &["mollie", "local"]);
    })
    .await;
    let mollie = fake(&app).await;
    set_stock(&app, json!(3)).await;
    let mut details = input();
    details["gateway"] = json!(reviewed);
    let buyer = guest_with(&app, EN, details).await;
    (app, mollie, buyer)
}

async fn interrupted() -> (TestApp, MollieFake, Guest) {
    let (app, mollie, buyer) = Box::pin(two_gateways("mollie")).await;
    let manager = app.as_user("ada");
    let switch = json!({"order":buyer.order["id"], "gateway":"local"});
    let rejected = manager
        .dispatch_json("commerce_payment_start", switch.clone())
        .await
        .expect_err("the first attempt must use the reviewed gateway");
    assert_eq!(rejected.kind, ErrorKind::Conflict);
    assert_eq!(rows(&app, "commerce_payments").await, 0);
    let request = json!({"order":buyer.order["id"]});
    let started = manager
        .dispatch_json("commerce_payment_start", request.clone())
        .await
        .expect("schedule payment");
    assert_eq!(started["status"], "requested");
    assert!(mollie.creates().is_empty());
    mollie.fail_create();
    sync(&app).await;
    let rejected = manager
        .dispatch_json("commerce_payment_start", switch)
        .await
        .expect_err("an uncertain payment blocks a switch");
    assert_eq!(rejected.kind, ErrorKind::Conflict);
    let resumed = manager
        .dispatch_json("commerce_payment_start", request)
        .await
        .expect("resume uncertain payment");
    assert_eq!(resumed["status"], "uncertain");
    assert_eq!(resumed["id"], started["id"]);
    assert_eq!(mollie.attempt(), started["id"]);
    assert_eq!(rows(&app, "commerce_payments").await, 1);
    assert_eq!(mollie.creates().len(), 1);
    (app, mollie, buyer)
}

#[laravel::test]
async fn recovery_uses_the_original_request_and_the_original_one_hour_limit() {
    let (app, mollie, _) = interrupted().await;
    let before = mollie.http.sent().len();
    mollie.update(&mollie.id(), |payment| {
        payment["amount"]["value"] = json!("99.00");
    });
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    app.clock().advance(Duration::from_mins(5));
    let attempt = Uuid::parse_str(&mollie.attempt()).unwrap();
    let claimed = app
        .scope(async || crate::payments::start::claim(attempt).await)
        .await
        .unwrap()
        .expect("another recovery worker claims the same payment");
    assert_eq!(claimed.request.request_id, attempt);
    assert_eq!(
        detail(&app, &mollie.attempt()).await["attention"],
        "uncertain"
    );
    app.clock().advance(Duration::from_mins(50));
    sync(&app).await;
    let state = detail(&app, &mollie.attempt()).await;
    assert_eq!(state["status"], "uncertain");
    assert_eq!(state["attention"], "uncertain");
    assert_eq!(rows(&app, "commerce_payments").await, 1);
    let requests = mollie.creates();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert!(request.has_header("idempotency-key", &mollie.attempt()));
    }
    assert_eq!(requests[0].data(), requests[1].data());
    // The only new HTTP request is the protected replay, even if methods have changed.
    mollie.http.assert_sent_count(before + 1);
}

#[laravel::test]
async fn a_new_credential_cannot_replay_an_ambiguous_request_in_the_same_mode() {
    let (app, mollie, _) = interrupted().await;
    let mut settings = (*app.resolve::<CommerceSettings>()).clone();
    settings
        .gateways
        .providers
        .retain(|entry| entry.0.name() != "mollie");
    settings.register_mollie(Some("test_rotated"));
    app.app().swap(settings);

    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    let state = detail(&app, &mollie.attempt()).await;
    assert_eq!(state["status"], "uncertain");
    assert_eq!(state["attention"], "uncertain");
    assert_eq!(rows(&app, "commerce_payments").await, 1);
    assert_eq!(mollie.creates().len(), 1);
}

#[laravel::test]
async fn even_a_paid_create_response_must_wait_for_a_verified_notification() {
    let (app, mollie, buyer) = interrupted().await;
    assert_eq!(stock(&app).await, 3);
    mollie.status(&mollie.id(), "paid");
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    let state = detail(&app, &mollie.attempt()).await;
    assert_eq!(state["status"], "pending");
    assert_eq!(state["attention"], "awaiting_webhook");
    assert!(state["checkout_url"].is_null());
    assert_eq!(current(&app, &buyer).await, buyer.order);
    assert_eq!(stock(&app).await, 3);
    assert_eq!(paid_events(&app), 0);
    assert_eq!(mollie.creates().len(), 2);

    let result = webhook(&app, &mollie.attempt(), &mollie.id()).await;
    assert_eq!(result.status, 200);
    assert_eq!(current(&app, &buyer).await["status"], "paid");
    assert_eq!(stock(&app).await, 2);
    assert_eq!(paid_events(&app), 1);
}

#[laravel::test]
async fn queued_but_unsent_work_expires_without_a_provider_call() {
    let (app, mollie) = super::payment::shop().await;
    let buyer = super::payment::guest(&app, EN).await;
    let queued = app
        .as_user("ada")
        .dispatch_json("commerce_payment_start", json!({"order":buyer.order["id"]}))
        .await
        .expect("queued payment");
    let attempt = queued["id"].as_str().unwrap();
    let requests = mollie.http.sent().len();
    app.clock().advance(Duration::from_hours(24));
    sync(&app).await;
    sync(&app).await;
    assert_eq!(detail(&app, attempt).await["status"], "expired");
    assert_eq!(current(&app, &buyer).await["status"], "expired");
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    assert_eq!(stock(&app).await, 3);
    mollie.http.assert_sent_count(requests);
}

#[laravel::test]
async fn the_same_open_payment_in_a_notification_does_not_repeat_the_creation_update() {
    let (app, mollie) = super::payment::shop().await;
    super::payment::opened(&app).await;
    let attempt = mollie.attempt();
    let created = detail(&app, &attempt).await;
    let events = app.events().len();

    assert_eq!(webhook(&app, &attempt, &mollie.id()).await.status, 200);
    assert_eq!(detail(&app, &attempt).await, created);
    assert_eq!(app.events().len(), events);
}

#[laravel::test]
async fn the_first_attempt_and_same_gateway_retry_recheck_methods_for_the_frozen_amount() {
    let app = shop_with_payments(|settings| {
        settings.payment_gateways(EN, &["mollie"]);
    })
    .await;
    let http = app
        .scope(async || {
            client::fake()
                .with(
                    "api.mollie.com/v2/methods*",
                    client::sequence()
                        .push(json!({"_embedded":{"methods":[{"id":"ideal"}]}}))
                        .push(json!({"_embedded":{"methods":[]}}))
                        .push(json!({"_embedded":{"methods":[]}})),
                )
                .with("api.mollie.com/v2/payments", 422)
                .prevent_stray_requests()
        })
        .await;
    let buyer = super::payment::guest(&app, EN).await;
    set_price(&app, 4200).await;
    for _ in 0..2 {
        let response = ok(&start(&app, &buyer.link, json!({})).await);
        assert_eq!(response["status"], "failed");
        assert!(response["checkout_url"].is_null());
    }
    http.assert_not_sent(|request| request.method() == Method::POST);
    http.assert_sent_count(3);
    for request in http.sent() {
        let url = client::reqwest::Url::parse(request.url()).unwrap();
        let query: BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["amount[currency]"], "EUR");
        assert_eq!(query["amount[value]"], "24.90");
    }
    assert_eq!(current(&app, &buyer).await, buyer.order);
}

#[laravel::test]
async fn returning_to_the_reviewed_gateway_after_another_gateway_fails_requires_new_methods() {
    let (app, mollie, buyer) = two_gateways("mollie").await;
    ok(&start(&app, &buyer.link, json!({})).await);
    mollie.status(&mollie.id(), "failed");
    assert_eq!(
        webhook(&app, &mollie.attempt(), &mollie.id()).await.status,
        200
    );
    fail_local(&app, &buyer).await;
    drop(mollie);
    unavailable_mollie(&app, &buyer).await;
    assert_eq!(rows(&app, "commerce_payments").await, 3);
}

#[laravel::test]
async fn switching_to_a_new_gateway_requires_a_method_for_this_order() {
    let (app, mollie, buyer) = two_gateways("local").await;
    fail_local(&app, &buyer).await;
    drop(mollie);
    unavailable_mollie(&app, &buyer).await;
    assert_eq!(rows(&app, "commerce_payments").await, 2);
}

async fn fail_local(app: &TestApp, buyer: &Guest) {
    let local = app
        .as_user("ada")
        .dispatch_json(
            "commerce_payment_start",
            json!({"order": buyer.order["id"], "gateway":"local"}),
        )
        .await
        .expect("request local payment");
    sync(app).await;
    let id = Uuid::parse_str(local["id"].as_str().unwrap()).unwrap();
    app.scope(async || {
        let attempt = payments::find(id).await?;
        assert_eq!(attempt.status, "open");
        let failure = Payment {
            id: attempt.provider_id.clone().unwrap(),
            reference: id,
            status: PaymentStatus::Failed,
            amount: Amount::new(2490, crate::prices::stored_currency("EUR")?),
            mode: Mode::Test,
            checkout_url: None,
            cancelable: false,
            refundable: None,
            charged_back: 0,
            refunds: vec![],
        };
        payments::sync::record(&attempt, failure, true).await
    })
    .await
    .expect("local payment failed");
}

async fn unavailable_mollie(app: &TestApp, buyer: &Guest) {
    let unavailable = app
        .scope(async || {
            client::fake()
                .with(
                    "api.mollie.com/v2/methods*",
                    json!({"_embedded":{"methods":[]}}),
                )
                .with("api.mollie.com/v2/payments", 422)
                .prevent_stray_requests()
        })
        .await;
    let response = ok(&start(app, &buyer.link, json!({"gateway":"mollie"})).await);
    assert_eq!(response["status"], "failed");
    assert!(response["checkout_url"].is_null());
    unavailable.assert_not_sent(|request| request.method() == Method::POST);
    unavailable.assert_sent_count(1);
    assert_eq!(current(app, buyer).await, buyer.order);
}
