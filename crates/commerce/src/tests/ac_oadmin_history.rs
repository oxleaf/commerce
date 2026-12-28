//! Recorded payment and email activity in the order editor.

use std::time::Duration;

use laravel::queue;
use laravel::str::Uuid;
use oxleaf::action::Principal;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::ac_orders::{EN, NL, boot_shop, follow, input, ok, set_price};
use super::mail::{deliveries, fail_payment};
use super::order_admin::{builder_with, describe, orders, read};
use super::payment::{self, MollieFake, guest, guest_with, start, sync, webhook};
use crate::order_mail::MailKind;
use crate::{Commerce, CommerceBuilder};

const PAYMENTS: &str = "commerce_admin_order_payments";
const EMAILS: &str = "commerce_admin_order_emails";
const ORDER: &str = "commerce_admin_order_get";
const RESEND: &str = "commerce_order_mail_resend";

pub(super) async fn shop(extra: impl FnOnce(&mut CommerceBuilder)) -> (TestApp, MollieFake) {
    let builder = builder_with(|c| {
        c.payment_gateways(EN, &["mollie"])
            .payment_gateways(NL, &["mollie"]);
        extra(c);
    })
    .env("COMMERCE_MOLLIE_KEY", "test_checkout");
    let app = Box::pin(boot_shop(builder)).await;
    let fake = payment::fake(&app).await;
    (app, fake)
}

async fn payment_history(app: &TestApp, order: &Value, page: u32) -> Value {
    read(
        app,
        "ada",
        PAYMENTS,
        json!({"order":order, "page":page, "per_page":1}),
    )
    .await
}

#[laravel::test]
async fn ac_oadmin_23_payment_history_pages_attempts_and_shows_exact_balances() {
    let (app, fake) = shop(|_| {}).await;
    let customer = guest(&app, EN).await;
    fail_payment(&app, &fake, &customer).await;
    let failed = fake.attempt();
    app.clock().advance(Duration::from_secs(1));

    ok(&start(&app, &customer.link, json!({})).await);
    let paid = fake.attempt();
    fake.status(&fake.id(), "paid");
    assert_eq!(webhook(&app, &paid, &fake.id()).await.status, 200);
    app.as_user("ada")
        .dispatch_json(
            "commerce_payment_refund",
            json!({"payment":paid,"amount":495,"request_id":Uuid::new_v4()}),
        )
        .await
        .expect("record a partial refund request");
    fake.refund_status("refunded");
    sync(&app).await;
    let other = guest(&app, NL).await;
    ok(&start(&app, &other.link, json!({})).await);

    set_price(&app, 0).await;
    let mut details = input();
    details["shipping_method"] = json!("pickup");
    let free = guest_with(&app, EN, details).await;
    assert_eq!(free.order["no_payment_required"], true);
    let provider_calls = fake.http.sent().len();

    let first = payment_history(&app, &customer.order["id"], 1).await;
    let second = payment_history(&app, &customer.order["id"], 2).await;
    let empty = payment_history(&app, &free.order["id"], 1).await;
    assert_eq!(first["total"], 2);
    assert_eq!(first["items"].as_array().unwrap().len(), 1);
    assert_eq!(second["items"].as_array().unwrap().len(), 1);
    assert_eq!(empty["total"], 0);
    assert_eq!(empty["items"], json!([]));
    let newest = &first["items"][0];
    assert_eq!(newest["id"], paid);
    assert_eq!(newest["gateway"], "mollie");
    assert_eq!(newest["status"], "paid");
    assert_eq!(newest["financial_status"], "partially_refunded");
    assert_eq!(newest["amount"], "EUR 24.90");
    assert_eq!(newest["refunded"], "EUR 4.95");
    assert_eq!(newest["reserved"], "EUR 0.00");
    assert_eq!(newest["remaining"], "EUR 19.95");
    assert_eq!(newest["charged_back"], "EUR 0.00");
    assert_eq!(second["items"][0]["id"], failed);
    assert_eq!(second["items"][0]["status"], "failed");
    assert_eq!(second["items"][0]["financial_status"], "unconfirmed");
    assert_ne!(newest["created_at"], second["items"][0]["created_at"]);
    assert!(!first.to_string().contains("checkout_url"));
    assert!(!first.to_string().contains("provider_id"));
    fake.http.assert_sent_count(provider_calls);
}

#[laravel::test]
async fn ac_oadmin_24_payment_history_shows_each_reason_without_starting_another_payment() {
    let (app, fake) = shop(|_| {}).await;
    let customer = payment::paid(&app, &fake).await;
    fake.fail_refund();
    app.as_user("ada")
        .dispatch_json(
            "commerce_payment_refund",
            json!({"payment":fake.attempt(),"amount":495,"request_id":Uuid::new_v4()}),
        )
        .await
        .expect("record the refund request");
    sync(&app).await;
    fake.update(&fake.id(), |payment| {
        payment["_embedded"]["refunds"] = json!([]);
        payment["amountChargedBack"] = json!({"currency":"EUR","value":"3.00"});
    });
    assert_eq!(webhook(&app, &fake.attempt(), &fake.id()).await.status, 200);

    let history = payment_history(&app, &customer.order["id"], 1).await;
    let payment = &history["items"][0];
    assert_eq!(payment["financial_status"], "charged_back");
    assert_eq!(payment["charged_back"], "EUR 3.00");
    assert_eq!(payment["reserved"], "EUR 4.95");
    assert_eq!(payment["remaining"], "EUR 16.95");
    assert_eq!(
        payment["attention"],
        json!({"chargeback":true,"refund_uncertain":true}),
    );

    let description = describe(&app, "noor").await;
    let resource = orders(&description);
    assert!(!resource.to_string().contains("commerce_payment_start"));
    assert!(!resource.to_string().contains("commerce_payment_refund"));
    let table = related_table(resource, "payments");
    assert_eq!(table["read"], PAYMENTS);
    assert_eq!(table["header_controls"], json!([]));
    assert!(
        table["row_controls"]
            .as_array()
            .unwrap()
            .iter()
            .all(|control| control["input"]["payment"] == json!({"row":"id"}))
    );
    let badges = table["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|column| column["member"] == "financial_status")
        .expect("financial status badges")["badges"]
        .to_string();
    assert!(badges.contains("Terugboeking"));
    assert!(badges.contains("Onzekere terugbetaling"));
}

fn related_table<'a>(resource: &'a Value, tab: &str) -> &'a Value {
    let tab = resource["detail"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["handle"] == tab)
        .expect("activity tab");
    assert_eq!(tab["sections"][0]["kind"], "related");
    &tab["sections"][0]["table"]
}

async fn email_history(app: &TestApp, order: &Value, page: u32) -> Value {
    read(
        app,
        "ada",
        EMAILS,
        json!({"order":order, "page":page, "per_page":1}),
    )
    .await
}

async fn resend(app: &TestApp, order: &Value, kind: &str, request_id: &Value) -> Value {
    let sent = app
        .as_user("ada")
        .request("POST", &format!("/admin/api/actions/{RESEND}"))
        .json(json!({"order":order, "kind":kind, "request_id":request_id}))
        .send()
        .await;
    assert_eq!(sent.status, 200, "{}", sent.text());
    sent.json()["data"].clone()
}

#[laravel::test]
async fn ac_oadmin_25_email_history_pages_delivery_metadata_without_customer_data() {
    let (app, _fake) = shop(|_| {}).await;
    let customer = guest(&app, EN).await;
    let order = &customer.order["id"];
    let waiting = email_history(&app, order, 1).await;
    assert_eq!(waiting["total"], 1);
    let waiting = &waiting["items"][0];
    assert_eq!(waiting["status"], "pending");
    assert_eq!(waiting["reason"], "awaiting_payment");
    assert_eq!(waiting["manual"], false);
    assert_eq!(waiting["attempts"], 0);

    app.clock().advance(Duration::from_secs(1));
    resend(&app, order, "placed", &json!(Uuid::new_v4())).await;
    app.as_user("ada")
        .dispatch_json(
            "commerce_order_cancel",
            json!({"order":order, "base_version":customer.order["version"]}),
        )
        .await
        .expect("cancel the unpaid order");
    let other = guest(&app, NL).await;
    assert_ne!(other.order["id"], *order);

    let queue = app.scope(async || queue::fake()).await;
    app.clock().advance(Duration::from_secs(1));
    let new_request = resend(&app, order, "placed", &json!(Uuid::new_v4())).await;
    let id = new_request["id"].clone();
    drop(queue);
    let worker = app.as_principal(Principal::extension::<Commerce>());
    for attempt in 1..=3 {
        let started = worker
            .dispatch_json("commerce_order_mail_claim", json!({"delivery":id}))
            .await
            .expect("claim before simulating an interrupted delivery");
        assert_eq!(started, attempt);
        app.clock().advance(Duration::from_secs(90));
    }
    super::mail_delivery::recover(&app).await;

    for (page, status, reason, manual, attempts) in [
        (1, "failed", json!("delivery_failed"), true, 3),
        (2, "sent", Value::Null, true, 1),
        (3, "skipped", json!("outdated"), false, 0),
    ] {
        let history = email_history(&app, order, page).await;
        assert_eq!(history["total"], 3);
        assert_eq!(history["items"].as_array().unwrap().len(), 1);
        let message = &history["items"][0];
        assert_eq!(message["kind"], "placed");
        assert_eq!(message["status"], status);
        assert_eq!(message["reason"], reason);
        assert_eq!(message["manual"], manual);
        assert_eq!(message["attempts"], attempts);
        assert!(message["created_at"].is_string());
        assert!(message["completed_at"].is_string());
        let output = message.to_string();
        for value in [
            "guest@example.test",
            "access=",
            "request_id",
            "recipient",
            "body",
            "html",
        ] {
            assert!(!output.contains(value), "email activity exposed {value}");
        }
    }
}

#[laravel::test]
async fn ac_oadmin_26_a_confirmed_resend_retries_safely_without_renewing_access() {
    let (app, _fake) = shop(|_| {}).await;
    let customer = guest(&app, EN).await;
    let order = &customer.order["id"];
    app.as_user("ada")
        .dispatch_json(
            "commerce_order_cancel",
            json!({"order":order,"base_version":customer.order["version"]}),
        )
        .await
        .expect("cancel the order before requesting delivery");

    let description = describe(&app, "ada").await;
    let control = &related_table(orders(&description), "emails")["header_controls"][0];
    assert_eq!(control["action"], RESEND);
    assert_eq!(
        control["confirm"]["title"]["args"]["number"],
        json!({"record":"number"})
    );
    assert_eq!(control["input"]["order"], json!({"record":"id"}));
    assert_eq!(control["input"]["kind"], json!({"value":"placed"}));
    assert_eq!(
        control["input"]["request_id"],
        json!({"record":"placed_request_id"})
    );
    assert_eq!(control["success"]["then"], "reload");

    app.clock().advance(Duration::from_secs(30 * 86400 - 1));
    let request = read(&app, "ada", ORDER, json!({"order":order})).await;
    let key = &request["placed_request_id"];
    assert!(key.is_string());
    let first = resend(&app, order, "placed", key).await;
    let replay = resend(&app, order, "placed", key).await;
    assert_eq!(first["id"], replay["id"]);
    let sent = app.mailbox();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "guest@example.test");
    assert!(sent[0].text.contains("Cancelled"));
    assert_eq!(sent[0].links.len(), 1);
    assert_eq!(follow(&app, &sent[0].links[0]).await.status, 200);

    app.clock().advance(Duration::from_secs(1));
    let refreshed = read(&app, "ada", ORDER, json!({"order":order})).await;
    let next = &refreshed["placed_request_id"];
    assert!(next.is_string());
    assert_ne!(next, key);
    let repeated = resend(&app, order, "placed", next).await;
    assert_ne!(repeated["id"], first["id"]);
    assert_eq!(follow(&app, &sent[0].links[0]).await.status, 403);
    let all = app.mailbox();
    assert_eq!(all.len(), 2);
    assert_eq!(all[1].to, "guest@example.test");
    assert_eq!(all[1].links.len(), 0);
}

#[laravel::test]
async fn ac_oadmin_27_receipts_require_positive_settlement_and_keep_disabled_mail_disabled() {
    let (app, fake) = shop(|c| {
        c.order_mail_enabled(EN, MailKind::Paid, false);
    })
    .await;
    let paid = payment::paid(&app, &fake).await;
    let awaiting = guest(&app, EN).await;
    set_price(&app, 0).await;
    let mut details = input();
    details["shipping_method"] = json!("pickup");
    let free = guest_with(&app, EN, details).await;
    for unpaid in [&awaiting, &free] {
        let data = read(&app, "ada", ORDER, json!({"order":unpaid.order["id"]})).await;
        assert!(data["paid_request_id"].is_null());
        let rejected = app
            .as_user("ada")
            .request("POST", &format!("/admin/api/actions/{RESEND}"))
            .json(json!({"order":unpaid.order["id"], "kind":"paid", "request_id":Uuid::new_v4()}))
            .send()
            .await;
        assert_eq!(rejected.status, 409);
        assert_eq!(rejected.json()["error"]["reason"], "order_not_paid");
    }

    let records = describe(&app, "ada").await;
    let receipt = &related_table(orders(&records), "emails")["header_controls"][1];
    assert_eq!(receipt["input"]["kind"], json!({"value":"paid"}));
    assert_eq!(
        receipt["input"]["request_id"],
        json!({"record":"paid_request_id"})
    );
    assert_eq!(
        receipt["success"]["toast"]["text"],
        "Email delivery requested."
    );
    let record = read(&app, "ada", ORDER, json!({"order":paid.order["id"]})).await;
    assert!(record["paid_request_id"].is_string());
    assert_ne!(record["paid_request_id"], record["placed_request_id"]);
    let sent = app.mailbox();
    let request = resend(&app, &paid.order["id"], "paid", &record["paid_request_id"]).await;
    assert_eq!(request["status"], "skipped");
    let deliveries = deliveries(&app, &paid).await;
    let last = deliveries
        .iter()
        .find(|row| row["id"] == request["id"])
        .expect("record the disabled manual receipt");
    assert_eq!(last["manual"], true);
    assert_eq!(last["reason"], "disabled");
    assert_eq!(last["attempts"], 0);
    assert_eq!(app.mailbox(), sent);
}
