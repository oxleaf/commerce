//! Managers can repeat a delivery to the buyer without changing the order or its access window.

use std::time::Duration;

use laravel::mail::{self, MailFake, Message};
use laravel::str::Uuid;
use oxleaf::ErrorKind;
use oxleaf::auth::{CreateToken, TokenCreated};
use oxleaf::testing::{HtmlPage, TestApp};
use serde_json::{Value, json};

use super::ac_orders::{EN, NL, audit, follow, input, set_price};
use super::mail::{deliveries, fail_payment, shop};
use super::payment::{Guest, current, guest, guest_with, paid, sync};

const LIST: &str = "commerce_order_mail_list";
const RESEND: &str = "commerce_order_mail_resend";

fn request(buyer: &Guest, kind: &str) -> Value {
    json!({"order": buyer.order["id"], "kind":kind, "request_id":Uuid::new_v4()})
}

async fn staff(app: &TestApp, scopes: Value) -> TokenCreated {
    app.as_user("ada")
        .dispatch(CreateToken {
            name: format!("Order mail {scopes}"),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({"demo-en": scopes})).unwrap(),
        })
        .await
        .expect("a token for the English site")
}

async fn tool(app: &TestApp, token: &TokenCreated, name: &str, arguments: Value) -> Value {
    app.mcp()
        .token(&token.secret)
        .call("tools/call", json!({"name": name, "arguments":arguments}))
        .await
        .message
}

#[laravel::test]
async fn ac_mail_20_history_and_resends_require_separate_permissions_on_the_order_site() {
    let (app, fake) = shop().await;
    let en = guest(&app, EN).await;
    let nl = guest(&app, NL).await;
    assert_eq!(fake.http.sent().len(), 2);
    fail_payment(&app, &fake, &en).await;
    fail_payment(&app, &fake, &nl).await;
    let checkout_requests = fake.http.sent().len();
    let viewer = staff(&app, json!(["view"])).await;
    let editor = staff(&app, json!(["view", "edit"])).await;
    let history = tool(&app, &viewer, LIST, json!({"order":en.order["id"]})).await;
    let page = &history["result"]["structuredContent"];
    assert_eq!(page["total"], 1);
    let automatic = &page["items"][0];
    assert!(automatic["id"].is_string());
    assert_eq!(
        automatic,
        &json!({
            "id": automatic["id"], "order": en.order["id"], "kind":"placed",
            "status":"sent", "reason":null, "attempts":1, "manual":false,
            "created_at":en.order["created_at"], "completed_at":en.order["created_at"]
        })
    );

    let denied = tool(&app, &viewer, RESEND, request(&en, "placed")).await;
    assert_eq!(denied["error"]["code"], -32602);
    for (name, arguments, permission) in [
        (
            LIST,
            json!({"order":nl.order["id"]}),
            "commerce.orders.view",
        ),
        (RESEND, request(&nl, "placed"), "commerce.orders.manage"),
    ] {
        let response = tool(&app, &editor, name, arguments).await;
        let error = &response["result"]["structuredContent"]["error"];
        assert_eq!(error["kind"], "permission_denied");
        assert_eq!(error["permission"], permission);
        assert_eq!(error["site"], NL);
    }

    for (key, value) in [
        ("recipient", "alternate@example.test"),
        ("link", "https://example.test/other"),
        ("content", "Injected message"),
        ("payment", "fabricated"),
    ] {
        let mut input = request(&en, "placed");
        input[key] = json!(value);
        let rejected = tool(&app, &editor, RESEND, input).await;
        let error = &rejected["result"]["structuredContent"]["error"];
        assert_eq!(error["kind"], "invalid_input");
        assert_eq!(error["issues"][0]["pointer"], format!("/{key}"));
    }
    let fabricated = tool(&app, &editor, RESEND, request(&en, "paid")).await;
    assert_eq!(
        fabricated["result"]["structuredContent"]["error"]["kind"],
        "conflict"
    );
    assert_eq!(app.mailbox().len(), 2);

    let result = tool(&app, &editor, RESEND, request(&en, "placed")).await;
    assert_eq!(result["result"]["isError"], false);
    assert_eq!(result["result"]["structuredContent"]["manual"], true);
    let entries = audit(&app).await;
    let entry = entries["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["action"] == "ResendOrderMail")
        .expect("resend audit");
    assert_eq!(entry["source"], "mcp");
    assert_eq!(entry["actor"]["token"], json!(editor.token));
    assert_eq!(entry["actor"]["user"], json!(app.id("user.ada")));
    assert!(!entry.to_string().contains("guest@example.test"));
    assert!(!entry.to_string().contains("access="));
    assert_eq!(app.mailbox().len(), 3);
    assert_eq!(app.mailbox()[2].to, "guest@example.test");
    assert_eq!(deliveries(&app, &nl).await.len(), 1);
    check_commands(&app, &en).await;
    fake.http.assert_sent_count(checkout_requests);
}

async fn check_commands(app: &TestApp, buyer: &Guest) {
    let order = buyer.order["id"].as_str().unwrap();
    let request_id = Uuid::new_v4().to_string();
    for (user, expected) in [("eddie@oxleaf.test", 4), ("ada@oxleaf.test", 0)] {
        let list = app
            .command(&[
                "oxleaf:commerce-order-mail:list",
                "--as",
                user,
                "--order",
                order,
            ])
            .await;
        assert_eq!(list.exit_code, expected, "{list:?}");
        if expected == 0 {
            let history: Value = serde_json::from_str(&list.stdout).unwrap();
            assert_eq!(history["total"], 2);
        }
        let resend = app
            .command(&[
                "oxleaf:commerce-order-mail:resend",
                "--as",
                user,
                "--order",
                order,
                "--kind",
                "placed",
                "--request-id",
                &request_id,
            ])
            .await;
        assert_eq!(resend.exit_code, expected, "{resend:?}");
    }
    assert_eq!(app.mailbox().len(), 4);
    assert_eq!(deliveries(app, buyer).await.len(), 3);
}

#[laravel::test]
async fn an_explicit_resend_does_not_depend_on_or_release_the_automatic_overview() {
    let (app, _fake) = shop().await;
    let buyer = guest(&app, EN).await;
    let input = request(&buyer, "placed");
    let admin = app.as_user("ada");
    for _ in 0..2 {
        admin.dispatch_json(RESEND, input.clone()).await.unwrap();
    }
    app.clock().advance(Duration::from_hours(2));
    super::mail_delivery::recover(&app).await;
    let sent = app.mailbox();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].text.contains("Continue payment"));
    assert_eq!(sent[0].to, "guest@example.test");
    let history = deliveries(&app, &buyer).await;
    let automatic = history.iter().find(|row| row["manual"] == false).unwrap();
    assert_eq!(automatic["reason"], "awaiting_payment");
    assert_eq!(automatic["attempts"], 0);
}

#[laravel::test]
async fn ac_mail_21_manual_overviews_reflect_current_status_and_never_renew_access() {
    let (app, fake) = shop().await;
    let mail = app.scope(async || mail::fake()).await;
    let settled = paid(&app, &fake).await;
    let admin = app.as_user("ada");
    assert!(
        manual_overview(&app, &mail, &settled, "Paid")
            .await
            .is_some()
    );
    admin
        .dispatch_json(
            "commerce_order_fulfill",
            json!({
                "order": settled.order["id"], "base_version": settled.order["version"]
            }),
        )
        .await
        .expect("fulfill the paid order");
    assert!(
        manual_overview(&app, &mail, &settled, "Fulfilled")
            .await
            .is_some()
    );

    let cancelled = guest(&app, EN).await;
    admin
        .dispatch_json(
            "commerce_order_cancel",
            json!({
                "order":cancelled.order["id"], "base_version":cancelled.order["version"]
            }),
        )
        .await
        .expect("cancel the unpaid order");
    assert!(
        manual_overview(&app, &mail, &cancelled, "Cancelled")
            .await
            .is_some()
    );

    let expired = guest(&app, EN).await;
    app.clock().advance(Duration::from_hours(24));
    sync(&app).await;
    assert_eq!(current(&app, &expired).await["status"], "expired");
    app.clock().advance(Duration::from_secs(29 * 86400 - 1));
    let link = manual_overview(&app, &mail, &expired, "Expired")
        .await
        .expect("last valid status link");
    assert_eq!(follow(&app, &link).await.status, 200);
    app.clock().advance(Duration::from_secs(1));
    assert!(
        manual_overview(&app, &mail, &expired, "Expired")
            .await
            .is_none()
    );
    assert_eq!(follow(&app, &link).await.status, 403);
    assert_eq!(follow(&app, &expired.link).await.status, 403);
}

async fn manual_overview(
    app: &TestApp,
    mail: &MailFake,
    buyer: &Guest,
    status: &str,
) -> Option<String> {
    let before = mail.sent::<Message>().len();
    let order = current(app, buyer).await;
    let input = request(buyer, "placed");
    let admin = app.as_user("ada");
    let first = admin
        .dispatch_json(RESEND, input.clone())
        .await
        .expect("resend");
    let history = deliveries(app, buyer).await;
    let retry = admin
        .dispatch_json(RESEND, input)
        .await
        .expect("same request");
    assert_eq!(retry["id"], first["id"]);
    assert_eq!(deliveries(app, buyer).await, history);
    assert_eq!(current(app, buyer).await, order);
    let messages = mail.sent::<Message>();
    assert_eq!(messages.len(), before + 1);
    let message = messages.last().unwrap();
    assert_eq!(message.to()[0].email(), "guest@example.test");
    let html = message.html().expect("HTML");
    let text = message.text().expect("plain text");
    for body in [html, text] {
        assert!(body.contains(status));
        assert!(body.contains("HO-RED"));
        assert!(!body.contains("Continue payment"));
    }
    let page = HtmlPage::parse(html);
    let links = page.all("a");
    if links.is_empty() {
        assert!(!text.contains("access="));
        return None;
    }
    assert_eq!(links.len(), 1);
    let link = links[0].attr("href").unwrap();
    assert!(text.contains(link));
    Some(link.to_owned())
}

#[laravel::test]
async fn a_request_id_identifies_one_order_and_one_kind_even_during_concurrent_retries() {
    let (app, fake) = shop().await;
    let buyer = paid(&app, &fake).await;
    let other = guest(&app, NL).await;
    let before = app.mailbox().len();
    let input = request(&buyer, "paid");
    let admin = app.as_user("ada");
    let submit = || Box::pin(admin.dispatch_json(RESEND, input.clone()));
    let (first, retry) = laravel::task::join!(submit(), submit());
    assert_eq!(first.unwrap()["id"], retry.unwrap()["id"]);
    let log = audit(&app).await;
    assert_eq!(
        log["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|entry| entry["action"] == "ResendOrderMail")
            .count(),
        1
    );
    for (field, value) in [
        ("kind", json!("placed")),
        ("order", other.order["id"].clone()),
    ] {
        let mut reused = input.clone();
        reused[field] = value;
        let error = admin
            .dispatch_json(RESEND, reused)
            .await
            .expect_err("reused ID");
        assert_eq!(error.kind, ErrorKind::Conflict);
        assert_eq!(error.to_json()["error"]["reason"], "mail_request_reused");
        assert!(
            !error
                .to_json()
                .to_string()
                .contains(buyer.order["id"].as_str().unwrap())
        );
    }
    let history = deliveries(&app, &buyer).await;
    assert_eq!(
        history.iter().filter(|row| row["manual"] == true).count(),
        1
    );
    assert_eq!(deliveries(&app, &other).await.len(), 1);
    let messages = app.mailbox();
    assert_eq!(messages.len(), before + 1);
    assert!(!messages.last().unwrap().text.contains("HO-RED"));
}

#[laravel::test]
async fn a_zero_total_does_not_authorize_a_paid_confirmation() {
    let (app, fake) = shop().await;
    set_price(&app, 0).await;
    let mut details = input();
    details["shipping_method"] = json!("pickup");
    let buyer = guest_with(&app, EN, details).await;
    assert_eq!(buyer.order["no_payment_required"], true);
    let error = app
        .as_user("ada")
        .dispatch_json(RESEND, request(&buyer, "paid"))
        .await
        .expect_err("no payment took place");
    assert_eq!(error.kind, ErrorKind::Conflict);
    assert_eq!(deliveries(&app, &buyer).await.len(), 1);
    assert_eq!(app.mailbox().len(), 1);
    fake.http.assert_sent_count(0);
}
