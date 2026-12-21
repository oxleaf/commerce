//! A guest starts payment from a signed receipt. Only a verified notification can settle it.

use std::time::Duration;

use laravel::http::Method;
use laravel::str::Uuid;
use oxleaf::site::SiteRegistry;
use oxleaf::testing::TestResponse;
use serde_json::{Value, json};

use super::ac_cart::{host, rows, token};
use super::ac_orders::{EN, NL, audit, follow, ok, request, set_price, shop_with_payments};
use super::payment::{
    current, detail, fake, guest, opened, paid_events, shop, start, stock, sync, webhook,
};
use crate::Commerce;

#[laravel::test]
async fn ac_pay_01_the_hosted_payment_uses_the_frozen_order_and_configured_site() {
    let (app, mollie) = shop().await;
    let guest = guest(&app, EN).await;
    set_price(&app, 4200).await;
    let response = app
        .assert_writes_in_actions::<Commerce, _>(Box::pin(start(&app, &guest.link, json!({}))))
        .await;
    let result = ok(&response);
    assert_eq!(response.header("cache-control"), Some("private, no-store"));
    assert_eq!(result["status"], "open");
    assert_eq!(
        result["checkout_url"],
        "https://www.mollie.com/checkout/tr_0000000001"
    );
    assert_eq!(rows(&app, "commerce_payments").await, 1);
    let creates = mollie.creates();
    assert_eq!(creates.len(), 1);
    let create = &creates[0];
    assert_eq!(create.url(), "https://api.mollie.com/v2/payments");
    assert!(create.has_header("authorization", "Bearer test_checkout"));
    let attempt = mollie.attempt();
    assert!(create.has_header("idempotency-key", &attempt));
    let payload = create.data();
    assert_eq!(payload["amount"], json!({"currency":"EUR","value":"24.90"}));
    assert!(
        payload["description"]
            .as_str()
            .unwrap()
            .contains(guest.order["number"].as_str().unwrap())
    );
    assert_eq!(payload["metadata"], json!({"attempt":attempt}));
    let sites = app.resolve::<SiteRegistry>();
    let site = sites.site(EN).unwrap();
    assert_eq!(
        payload["webhookUrl"],
        format!(
            "{}/commerce/payments/mollie/webhook/{attempt}",
            site.origin()
        )
    );
    assert_eq!(payload["redirectUrl"], site.url("/"));
    let cart = ok(&request(&app, EN, &guest.cookie, "GET", "", Value::Null).await);
    assert_eq!(cart["locked"], true);
    assert_eq!(stock(&app).await, 3);
}

fn private(response: &TestResponse) {
    assert_eq!(response.header("cache-control"), Some("private, no-store"));
    assert!(!response.text().contains("2490"));
    assert!(!response.text().contains("checkout_url"));
}

#[laravel::test]
async fn ac_pay_03_only_the_current_site_bound_credential_can_start_payment() {
    let (app, mollie) = shop().await;
    let guest = guest(&app, EN).await;
    let before = mollie.http.sent().len();
    for invalid in [
        format!("/commerce/{EN}/orders/ORD-2612001"),
        guest.link.split('?').next().unwrap().to_owned(),
        format!("{}x", guest.link),
        guest.link.replace(EN, NL),
    ] {
        let response = start(&app, &invalid, json!({})).await;
        assert!(matches!(response.status, 403 | 404), "{}", response.text());
        private(&response);
    }
    let tail = guest.link.split_once("/commerce/").unwrap().1;
    for (authority, origin) in [
        (host(&app, EN), "cross-site"),
        (host(&app, "brand-b-en"), "same-origin"),
    ] {
        let response = app
            .request("POST", &format!("/commerce/{tail}"))
            .host(&authority)
            .header("accept", "application/json")
            .header("sec-fetch-site", origin)
            .json(json!({}))
            .send()
            .await;
        assert!(
            matches!(response.status, 403 | 404),
            "{authority} {origin}: {} {}",
            response.status,
            response.text()
        );
        private(&response);
    }
    // Unknown hosts are refused by the host middleware before any shop route runs.
    let unknown = app
        .request("POST", &format!("/commerce/{tail}"))
        .host("elsewhere.test")
        .header("accept", "application/json")
        .header("sec-fetch-site", "same-origin")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(unknown.status, 400);
    assert!(!unknown.text().contains("checkout_url"));
    assert!(!unknown.text().contains("2490"));
    for body in [
        json!({"amount":1}),
        json!({"currency":"USD"}),
        json!({"mode":"test"}),
        json!({"redirectUrl":"https://elsewhere.test/"}),
        json!({"webhookUrl":"https://elsewhere.test/"}),
    ] {
        let response = start(&app, &guest.link, body).await;
        assert_eq!(response.status, 400, "{}", response.text());
        private(&response);
    }
    app.clock().advance(Duration::from_hours(30 * 24));
    let response = start(&app, &guest.link, json!({})).await;
    assert_eq!(response.status, 403);
    private(&response);
    mollie.http.assert_sent_count(before);
    assert_eq!(rows(&app, "commerce_payments").await, 0);
}

#[laravel::test]
async fn ac_pay_04_a_browser_return_and_manual_confirmation_are_not_payment_evidence() {
    let (app, mollie) = shop().await;
    let guest = opened(&app).await;
    let before = mollie.http.sent().len();
    let writer = token(&app, "Order writer", json!(["view", "edit"])).await;
    let events = app.events().len();
    for _ in 0..2 {
        let disputed = follow(&app, &format!("{}&status=paid", guest.link)).await;
        assert_eq!(disputed.status, 403);
        let receipt = follow(&app, &guest.link).await;
        assert_eq!(ok(&receipt)["status"], "awaiting_payment");
        assert!(receipt.header("set-cookie").is_none());
    }
    for actor in [app.as_user("ada"), app.as_principal(writer)] {
        let denied = actor
            .dispatch_json(
                "commerce_order_payment_confirm",
                json!({"order":guest.order["id"]}),
            )
            .await;
        assert_eq!(
            denied.expect_err("manual confirmation").kind,
            oxleaf::ErrorKind::PermissionDenied
        );
    }
    assert_eq!(current(&app, &guest).await, guest.order);
    assert_eq!(stock(&app).await, 3);
    assert_eq!(app.events().len(), events);
    mollie.http.assert_sent_count(before);
}

#[laravel::test]
async fn ac_pay_05_an_authenticated_lookup_applies_the_original_order_once() {
    let (app, mollie) = shop().await;
    let guest = opened(&app).await;
    let (attempt, id) = (mollie.attempt(), mollie.id());
    mollie.status(&id, "paid");
    let response = app
        .assert_writes_in_actions::<Commerce, _>(Box::pin(webhook(&app, &attempt, &id)))
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    assert!(response.header("set-cookie").is_none());
    mollie.http.assert_sent(|r| {
        r.method() == Method::GET
            && r.url() == format!("https://api.mollie.com/v2/payments/{id}?embed=refunds")
            && r.has_header("authorization", "Bearer test_checkout")
    });
    let stored = current(&app, &guest).await;
    assert_eq!(stored["status"], "paid");
    for key in [
        "id", "number", "currency", "net", "tax", "gross", "shipping", "lines",
    ] {
        assert_eq!(stored[key], guest.order[key], "{key}");
    }
    assert_eq!(stored["gross"], 2490);
    assert_eq!(stock(&app).await, 2);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    assert_eq!(rows(&app, "commerce_cart_lines").await, 0);
    assert_eq!(paid_events(&app), 1);
    assert_eq!(detail(&app, &attempt).await["status"], "paid");
}

#[laravel::test]
async fn ac_pay_06_notifications_cannot_supply_a_status_or_replace_the_authenticated_payment() {
    let (app, mollie) = shop().await;
    let guest = opened(&app).await;
    let (attempt, id) = (mollie.attempt(), mollie.id());
    let unknown = webhook(&app, &Uuid::new_v4().to_string(), &id).await;
    let unrelated = webhook(&app, &attempt, "tr_unrelated").await;
    assert_eq!(unknown.status, 200);
    assert_eq!(unrelated.status, 200);
    assert_eq!(unknown.text(), unrelated.text());
    let _spoof = webhook(&app, &attempt, &format!("{id}&status=paid&amount=24.90")).await;
    let _redirect = webhook(&app, &attempt, "https%3A%2F%2Felsewhere.test%2Ftr_x").await;
    assert_eq!(current(&app, &guest).await["status"], "awaiting_payment");
    mollie.status(&id, "paid");
    let mut original = Value::Null;
    mollie.update(&id, |value| original = value.clone());
    for (field, invalid) in [
        ("id", json!("tr_another")),
        ("metadata", json!({"attempt":Uuid::new_v4()})),
        ("mode", json!("live")),
        ("amount", json!({"currency":"USD","value":"24.90"})),
        ("amount", json!({"currency":"EUR","value":"24.89"})),
        ("amount", json!({"currency":"EUR","value":"24.901"})),
    ] {
        mollie.update(&id, |value| {
            value.clone_from(&original);
            value[field] = invalid;
        });
        let response = webhook(&app, &attempt, &id).await;
        assert!(!response.text().contains("ORD-"));
        assert_eq!(
            current(&app, &guest).await["status"],
            "awaiting_payment",
            "{field}"
        );
        assert_eq!(stock(&app).await, 3);
    }
    mollie.update(&id, |value| *value = original);
    mollie.fail_get(json!({"detail":"transient failure"}));
    assert_eq!(webhook(&app, &attempt, &id).await.status, 503);
    assert_eq!(paid_events(&app), 0);
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    assert_eq!(current(&app, &guest).await["status"], "paid");
    mollie
        .http
        .assert_not_sent(|r| !r.url().starts_with("https://api.mollie.com/v2/"));
}

#[laravel::test]
async fn ac_pay_07_concurrent_notifications_and_stale_results_keep_one_paid_transition() {
    let (app, mollie) = shop().await;
    let guest = opened(&app).await;
    let (attempt, id) = (mollie.attempt(), mollie.id());
    let notify = || Box::pin(webhook(&app, &attempt, &id));
    for status in ["open", "pending", "authorized"] {
        mollie.status(&id, status);
        assert_eq!(notify().await.status, 200);
        assert_eq!(detail(&app, &attempt).await["status"], status);
        assert_eq!(current(&app, &guest).await["status"], "awaiting_payment");
        assert_eq!(stock(&app).await, 3);
        assert_eq!(paid_events(&app), 0);
    }
    mollie.status(&id, "paid");
    let (first, replay) = laravel::task::join!(notify(), notify());
    assert_eq!((first.status, replay.status), (200, 200));
    assert_eq!(notify().await.status, 200);
    let paid = current(&app, &guest).await;
    assert_eq!(paid["version"], 2);
    let fulfilled = app
        .as_user("ada")
        .dispatch_json(
            "commerce_order_fulfill",
            json!({"order":paid["id"],"base_version":paid["version"]}),
        )
        .await
        .expect("fulfill paid order");
    mollie.status(&id, "open");
    assert_eq!(notify().await.status, 200);
    assert_eq!(current(&app, &guest).await["status"], "fulfilled");
    assert_eq!(current(&app, &guest).await["version"], fulfilled["version"]);
    assert_eq!(detail(&app, &attempt).await["status"], "paid");
    assert_eq!(stock(&app).await, 2);
    assert_eq!(paid_events(&app), 1);
    let log = audit(&app).await;
    assert_eq!(
        log["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["action"] == "ConfirmOrderPayment")
            .count(),
        1
    );
}

#[laravel::test]
async fn ac_pay_08_a_definitive_failure_allows_a_fresh_attempt_on_the_same_order() {
    let (app, mollie) = shop().await;
    let guest = opened(&app).await;
    for outcome in ["failed", "canceled", "expired"] {
        let (attempt, id) = (mollie.attempt(), mollie.id());
        mollie.status(&id, outcome);
        assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
        assert_eq!(detail(&app, &attempt).await["status"], outcome);
        assert_eq!(stock(&app).await, 3);
        app.clock().advance(Duration::from_mins(5));
        assert_eq!(
            ok(&start(&app, &guest.link, json!({})).await)["status"],
            "open"
        );
        assert_ne!(mollie.attempt(), attempt);
        assert_ne!(mollie.id(), id);
        let earlier = detail(&app, &attempt).await;
        assert_eq!(earlier["order"], guest.order["id"]);
        assert_eq!(earlier["status"], outcome);
    }
    mollie.status(&mollie.id(), "paid");
    assert_eq!(
        webhook(&app, &mollie.attempt(), &mollie.id()).await.status,
        200
    );
    let paid = current(&app, &guest).await;
    assert_eq!(paid["status"], "paid");
    assert_eq!(paid["number"], guest.order["number"]);
    assert_eq!(paid["expires_at"], guest.order["expires_at"]);
    assert_eq!(stock(&app).await, 2);
    assert_eq!(rows(&app, "commerce_orders").await, 1);
    assert_eq!(rows(&app, "commerce_payments").await, 4);
}

#[laravel::test]
async fn ac_pay_09_concurrent_starts_and_an_early_notification_share_one_payment_identity() {
    let (app, mollie) = shop().await;
    let guest = guest(&app, EN).await;
    mollie.fail_create();
    let submit = || Box::pin(start(&app, &guest.link, json!({})));
    let (one, two) = laravel::task::join!(submit(), submit());
    for result in [one, two] {
        assert!(ok(&result)["checkout_url"].is_null());
    }
    let (attempt, id) = (mollie.attempt(), mollie.id());
    assert_eq!(rows(&app, "commerce_payments").await, 1);
    assert_eq!(mollie.creates().len(), 1);
    mollie.status(&id, "paid");
    let response = webhook(&app, &attempt, &id).await;
    assert_eq!(response.status, 200, "{}", response.text());
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    assert_eq!(current(&app, &guest).await["status"], "paid");
    assert_eq!(paid_events(&app), 1);
    assert_eq!(stock(&app).await, 2);
    assert_eq!(rows(&app, "commerce_payments").await, 1);
    assert!(
        mollie
            .creates()
            .iter()
            .all(|r| r.has_header("idempotency-key", &attempt))
    );
}

#[laravel::test]
async fn ac_pay_22_a_signed_receipt_resumes_checkout_with_a_site_relative_return() {
    let app = shop_with_payments(|c| {
        c.payment_gateways(NL, &["mollie"])
            .payment_return_path(NL, "/bedankt");
    })
    .await;
    let mollie = fake(&app).await;
    let guest = guest(&app, NL).await;
    assert_eq!(rows(&app, "commerce_payments").await, 0);
    assert!(mollie.creates().is_empty());
    let before = mollie.http.sent().len();
    app.clock().advance(Duration::from_hours(2));
    let receipt = follow(&app, &guest.link).await;
    assert_eq!(ok(&receipt)["status"], "awaiting_payment");
    assert!(receipt.header("set-cookie").is_none());
    mollie.http.assert_sent_count(before);
    assert_eq!(
        ok(&start(&app, &guest.link, json!({})).await)["status"],
        "open"
    );
    let create = mollie.creates().pop().unwrap().data();
    let sites = app.resolve::<SiteRegistry>();
    let site = sites.site(NL).unwrap();
    assert_eq!(
        create["redirectUrl"],
        format!("{}/nl/bedankt", site.origin())
    );
    assert_eq!(
        create["webhookUrl"],
        format!(
            "{}/commerce/payments/mollie/webhook/{}",
            site.origin(),
            mollie.attempt()
        )
    );
    assert!(!create.to_string().contains("signature="));
    assert_eq!(rows(&app, "commerce_orders").await, 1);
    assert_eq!(current(&app, &guest).await["number"], guest.order["number"]);
}

#[test]
fn payment_return_paths_cannot_escape_the_configured_origin_or_site_prefix() {
    for path in [
        "https://elsewhere.test/",
        "//elsewhere.test/",
        "../path",
        "/a/../b",
        "/a\\b",
        "/a#b",
        "/%2e%2e/",
    ] {
        let mut builder = crate::CommerceBuilder::default();
        builder
            .market(super::fixture::eu())
            .payment_return_path(NL, path);
        let result = crate::markets::check(&builder, &[], &[EN, NL]);
        assert!(result.is_err(), "accepted {path}");
    }
}
