//! Payment operations inherit the order site's permissions. Provider data stays server-side.

use std::time::Duration;

use laravel::str::Uuid;
use oxleaf::ErrorKind;
use oxleaf::action::ContentEvent as _;
use oxleaf::testing::Acting;
use serde_json::{Value, json};

use super::ac_orders::{EN, NL, audit, follow, ok, site_token};
use super::payment::{MollieFake, guest, shop, start, webhook};

#[laravel::test]
async fn ac_pay_17_permissions_scope_attempts_before_counting_and_paging() {
    let (app, fake) = shop().await;
    let en = guest(&app, EN).await;
    let opened = ok(&start(&app, &en.link, json!({})).await);
    let first = fake.attempt();
    app.clock().advance(Duration::from_secs(1));
    let nl = guest(&app, NL).await;
    ok(&start(&app, &nl.link, json!({})).await);
    let second = fake.attempt();
    let requests = fake.http.sent().len();

    let viewer = app.as_principal(site_token(&app, json!(["view"])).await);
    let editor = app.as_principal(site_token(&app, json!(["view", "edit"])).await);
    let unauthorized = app.as_user("eddie");
    let page = viewer
        .read_json("commerce_payment_list", json!({"per_page":1}))
        .await
        .expect("English payments");
    assert_eq!(page["total"], 1);
    assert_eq!(page["items"][0]["id"], first);
    assert_eq!(page["items"][0]["order"], en.order["id"]);
    assert_eq!(page["items"][0]["site"], EN);
    assert!(page["items"][0].get("checkout_url").is_none());
    let other = viewer
        .read_json("commerce_payment_list", json!({"order":nl.order["id"]}))
        .await
        .expect("scoped order filter");
    assert_eq!(other["total"], 0);
    assert_eq!(other["items"], json!([]));
    let full = app
        .as_user("ada")
        .read_json("commerce_payment_list", json!({"page":2,"per_page":1}))
        .await
        .expect("all sites");
    assert_eq!(full["total"], 2);
    assert_eq!(full["items"][0]["id"], first);
    let filtered = app
        .as_user("ada")
        .read_json("commerce_payment_list", json!({"site":NL}))
        .await
        .expect("Dutch payments");
    assert_eq!(filtered["total"], 1);
    assert_eq!(filtered["items"][0]["id"], second);

    let detail = viewer
        .read_json("commerce_payment_get", json!({"payment":first}))
        .await
        .expect("own site");
    assert_eq!(detail["amount"], 2490);
    assert_eq!(detail["currency"], "EUR");
    assert_eq!(detail["status"], "open");
    assert_eq!(detail["financial_status"], "unconfirmed");
    assert_eq!(detail["refunds"], json!([]));
    assert!(detail.get("checkout_url").is_none());
    let worklist = viewer
        .read_json("commerce_payment_list", json!({"attention":true}))
        .await
        .expect("no exception on an open payment");
    assert_eq!(worklist["total"], 0);
    let managed = editor
        .read_json("commerce_payment_get", json!({"payment":first}))
        .await
        .expect("manage checkout");
    assert_eq!(managed["checkout_url"], opened["checkout_url"]);
    assert!(managed["checkout_url"].is_string());

    cannot_manage(&viewer, &en.order, &first).await;
    cannot_manage(&editor, &nl.order, &second).await;
    cannot_manage(&unauthorized, &en.order, &first).await;
    for (actor, site, payment) in [
        (&viewer, NL, &second),
        (&editor, NL, &second),
        (&unauthorized, EN, &first),
    ] {
        for (operation, input) in [
            ("commerce_payment_list", json!({"site":site})),
            ("commerce_payment_get", json!({"payment":payment})),
        ] {
            let error = actor
                .read_json(operation, input)
                .await
                .expect_err("no view permission");
            assert_eq!(
                error.kind,
                ErrorKind::PermissionDenied,
                "{operation}: {error:?}"
            );
        }
    }
    fake.http.assert_sent_count(requests);
}

async fn cannot_manage(actor: &Acting<'_>, order: &Value, payment: &str) {
    for (operation, input) in [
        ("commerce_payment_start", json!({"order":order["id"]})),
        (
            "commerce_payment_refund",
            json!({"payment":payment,"request_id":Uuid::new_v4()}),
        ),
        (
            "commerce_payment_review",
            json!({"payment":payment,"base_version":1}),
        ),
        (
            "commerce_order_cancel",
            json!({"order":order["id"],"base_version":order["version"]}),
        ),
    ] {
        let error = actor
            .dispatch_json(operation, input)
            .await
            .expect_err("no management permission");
        assert_eq!(
            error.kind,
            ErrorKind::PermissionDenied,
            "{operation}: {error:?}"
        );
    }
}

#[laravel::test]
async fn an_agent_request_records_its_token_and_owner_before_submission() {
    let (app, fake) = shop().await;
    let guest = guest(&app, EN).await;
    let agent = site_token(&app, json!(["view", "edit"])).await;
    let requests = fake.http.sent().len();
    let result = app
        .as_principal(agent.clone())
        .dispatch_json("commerce_payment_start", json!({"order":guest.order["id"]}))
        .await
        .expect("editor requests payment");
    assert_eq!(result["status"], "requested");
    assert_eq!(result["order"], guest.order["id"]);
    assert!(result["id"].is_string());
    fake.http.assert_sent_count(requests);
    let entry = &audit(&app).await["items"][0];
    assert_eq!(entry["action"], "StartPayment");
    assert_eq!(entry["actor"]["token"], json!(agent.actor())["token"]);
    assert_eq!(entry["actor"]["user"], json!(app.id("user.ada")));
    assert_eq!(entry["source"], "mcp");
}

#[laravel::test]
async fn ac_pay_18_provider_and_guest_secrets_stay_out_of_responses_events_and_audit() {
    let (app, fake) = shop().await;
    let buyer = guest(&app, EN).await;
    let response = start(&app, &buyer.link, json!({})).await;
    let opened = ok(&response);
    assert_eq!(
        opened,
        json!({"status":"open", "checkout_url":opened["checkout_url"]})
    );
    let id = fake.id();
    let attempt = fake.attempt();
    let marker = "sensitive-provider-diagnostic";
    fake.fail_get(json!({"title":marker,"detail":"Bearer test_checkout"}));
    let failure = webhook(&app, &attempt, &id).await;
    assert!(matches!(failure.status, 200 | 503), "{}", failure.text());
    fake.status(&id, "paid");
    fake.update(&id, |value| value["description"] = json!(marker));
    let accepted = webhook(&app, &attempt, &id).await;
    assert_eq!(accepted.status, 200);
    let receipt_response = follow(&app, &buyer.link).await;
    let receipt = ok(&receipt_response);
    assert_eq!(receipt["status"], "paid");
    let viewer = app.as_principal(site_token(&app, json!(["view"])).await);
    let page = viewer
        .read_json("commerce_payment_list", json!({}))
        .await
        .expect("payments");
    let detail = viewer
        .read_json("commerce_payment_get", json!({"payment":attempt}))
        .await
        .expect("payment detail");
    assert_eq!(detail["financial_status"], "paid");
    assert!(detail.get("checkout_url").is_none());
    let events = app
        .events()
        .into_iter()
        .filter(|event| matches!(event.name(), "PaymentUpdated" | "OrderPaid" | "OrderPlaced"))
        .map(|event| event.to_json())
        .collect::<Vec<_>>();
    assert!(events.iter().any(|event| event["payment"] == attempt));
    let token = buyer.cookie.split_once('=').unwrap().1;
    let signature = buyer.link.split_once("signature=").unwrap().1;
    let private = [
        "guest@example.test",
        "Robin Example",
        "Voorbeeldstraat",
        "1234 AB",
        token,
        signature,
        &buyer.link,
    ];
    check_outbound(&fake, &private);
    let output = json!([
        response.headers,
        receipt_response.headers,
        receipt,
        failure.text(),
        failure.headers,
        accepted.text(),
        accepted.headers,
        page,
        detail,
        events,
        audit(&app).await
    ])
    .to_string();
    assert!(!output.contains(&id));
    let output = format!("{output}{opened}").to_ascii_lowercase();
    for secret in private.into_iter().chain([
        "test_checkout",
        "bearer ",
        "authorization",
        "idempotency-key",
        marker,
        "credential_id",
        "provider_id",
        "webhook_url",
        "return_url",
        "token_digest",
        "signature=",
    ]) {
        assert!(
            !output.contains(&secret.to_ascii_lowercase()),
            "private data in payment output"
        );
    }
}

fn check_outbound(fake: &MollieFake, private: &[&str]) {
    for request in fake.http.sent() {
        let body = String::from_utf8_lossy(request.body());
        let wire = format!("{} {:?} {body}", request.url(), request.headers());
        for &secret in private {
            assert!(
                !wire.contains(secret),
                "private order data reached the provider"
            );
        }
        assert!(request.header("cookie").is_none());
        assert!(!request.url().contains("test_checkout"));
        assert!(!body.contains("test_checkout"));
    }
}
