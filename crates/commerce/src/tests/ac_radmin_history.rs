use std::time::Duration;

use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::ac_orders::{EN, NL, input, ok, set_price};
use super::mail::fail_payment;
use super::order_admin::{describe, orders, read, response};
use super::payment::{self, MollieFake, guest, guest_with, start, webhook};
use super::refund_admin::shop;

const REFUNDS: &str = "commerce_admin_order_refunds";
const PAYMENTS: &str = "commerce_admin_order_payments";

async fn history(app: &TestApp, order: &Value, page: u32) -> Value {
    read(
        app,
        "ada",
        REFUNDS,
        json!({"order":order, "page":page, "per_page":1}),
    )
    .await
}

async fn inspect(app: &TestApp, order: &Value) -> Value {
    read(app, "ada", PAYMENTS, json!({"order":order})).await
}

fn eur(value: &str) -> Value {
    json!({"currency":"EUR", "value":value})
}

async fn inject_dashboard_refund(
    app: &TestApp,
    fake: &MollieFake,
    attempt: &str,
    provider: &str,
    remaining: &str,
) {
    fake.update(provider, |payment| {
        payment["amountRemaining"] = eur(remaining);
        payment["_embedded"]["refunds"]
            .as_array_mut()
            .expect("provider history")
            .push(json!({
                "resource":"refund", "id":"re_dashboard", "paymentId":provider,
                "amount":eur("4.95"), "status":"refunded", "metadata":null
            }));
    });
    assert_eq!(webhook(app, attempt, provider).await.status, 200);
}

fn related_table<'a>(resource: &'a Value, section: &str) -> &'a Value {
    &super::refund_admin::sections(resource)
        .iter()
        .find(|item| item["name"] == section && item["kind"] == "related")
        .expect("Related table")["table"]
}

#[laravel::test]
async fn ac_radmin_05_refund_history_pages_independently_for_one_order() {
    let (app, fake) = shop().await;
    let buyer = guest(&app, EN).await;
    let order = &buyer.order["id"];
    fail_payment(&app, &fake, &buyer).await;
    let (first, original) = (fake.attempt(), fake.id());

    app.clock().advance(Duration::from_secs(1));
    ok(&start(&app, &buyer.link, json!({})).await);
    let (second, retry) = (fake.attempt(), fake.id());
    fake.status(&retry, "paid");
    assert_eq!(webhook(&app, &second, &retry).await.status, 200);
    fake.status(&original, "paid");
    assert_eq!(webhook(&app, &first, &original).await.status, 200);

    inject_dashboard_refund(&app, &fake, &first, &original, "19.95").await;
    app.clock().advance(Duration::from_secs(1));
    inject_dashboard_refund(&app, &fake, &second, &retry, "19.95").await;

    let payments = inspect(&app, order).await;
    let newest = history(&app, order, 1).await;
    let oldest = history(&app, order, 2).await;
    let beyond = history(&app, order, 3).await;
    assert_eq!(payments["total"], 2);
    assert_eq!(payments["items"][0]["id"], second);
    assert_eq!(payments["items"][1]["id"], first);
    for (page, position, attempt_number) in [(&newest, 0, "02"), (&oldest, 1, "01")] {
        assert_eq!(page["total"], 2);
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        let reference = format!(
            "{}-{attempt_number}",
            buyer.order["number"].as_str().unwrap()
        );
        assert_eq!(page["items"][0]["payment_reference"], reference);
        assert_eq!(
            page["items"][0]["payment_reference"],
            payments["items"][position]["payment_reference"]
        );
    }
    assert_eq!(oldest["per_page"], 1);
    assert_eq!(oldest["page"], 2);
    assert_eq!(beyond["total"], 2);
    assert_eq!(beyond["items"], json!([]));
    let description = describe(&app, "ada").await;
    let resource = orders(&description);
    let refunds = related_table(resource, "refunds");
    assert_eq!(refunds["read"], REFUNDS);
    assert_eq!(refunds["input"]["order"], json!({"record":"id"}));
    assert_eq!(refunds["caption"]["text"], "Refunds");
    assert_eq!(refunds["empty"]["text"], "No refunds yet.");
    assert_eq!(related_table(resource, "payments")["read"], PAYMENTS);

    set_price(&app, 0).await;
    let mut details = input();
    details["shipping_method"] = json!("pickup");
    let free = guest_with(&app, EN, details).await;
    assert_eq!(free.order["no_payment_required"], true);
    let empty = history(&app, &free.order["id"], 1).await;
    assert_eq!(empty["total"], 0);
    assert_eq!(empty["items"], json!([]));
}

#[laravel::test]
async fn ac_radmin_06_refund_history_records_dates_amounts_and_sources_once() {
    let (app, fake) = shop().await;
    let buyer = payment::paid(&app, &fake).await;
    let order = &buyer.order["id"];
    let when = crate::ops::time::wire(app.clock().now());
    let request_id = laravel::str::Uuid::new_v4();
    app.as_user("ada")
        .dispatch_json(
            "commerce_payment_refund",
            json!({"payment":fake.attempt(), "amount":125, "request_id":request_id}),
        )
        .await
        .expect("record a Commerce refund");
    fake.refund_status("refunded");
    payment::sync(&app).await;
    assert_eq!(
        history(&app, order, 1).await["items"][0],
        json!({
            "id": request_id,
            "row_key": request_id,
            "payment_reference": "ORD-2612001-01",
            "created_at": when,
            "amount": "EUR 1.25",
            "status": "refunded",
            "source": "commerce"
        })
    );

    app.clock().advance(Duration::from_secs(30));
    let dashboard_at = crate::ops::time::wire(app.clock().now());
    inject_dashboard_refund(&app, &fake, &fake.attempt(), &fake.id(), "18.70").await;
    assert_eq!(webhook(&app, &fake.attempt(), &fake.id()).await.status, 200);
    let latest = history(&app, order, 1).await;
    let dashboard = &latest["items"][0];
    assert_eq!(latest["total"], 2);
    assert_eq!(dashboard["created_at"], dashboard_at);
    assert_eq!(dashboard["payment_reference"], "ORD-2612001-01");
    assert_eq!(dashboard["amount"], "EUR 4.95");
    assert_eq!(dashboard["status"], "refunded");
    assert_eq!(dashboard["source"], "dashboard");
    assert_eq!(
        history(&app, order, 2).await["items"][0]["id"],
        json!(request_id)
    );
}

#[laravel::test]
async fn ac_radmin_07_refund_and_payment_history_are_private_to_the_order_site() {
    let (app, fake) = shop().await;
    let english = payment::paid(&app, &fake).await;
    inject_dashboard_refund(&app, &fake, &fake.attempt(), &fake.id(), "19.95").await;
    let dutch = guest(&app, NL).await;
    ok(&start(&app, &dutch.link, json!({})).await);
    fake.status(&fake.id(), "paid");
    assert_eq!(webhook(&app, &fake.attempt(), &fake.id()).await.status, 200);
    inject_dashboard_refund(&app, &fake, &fake.attempt(), &fake.id(), "19.95").await;
    let provider_calls = fake.http.sent().len();
    for read_name in [PAYMENTS, REFUNDS] {
        let accessible = read(
            &app,
            "reader",
            read_name,
            json!({"order":english.order["id"]}),
        )
        .await;
        assert_eq!(accessible["total"], 1);
        assert!(accessible["items"][0]["payment_reference"].is_string());
        assert_eq!(
            read(&app, "mixed", read_name, json!({"order":dutch.order["id"]})).await["total"],
            1,
        );
        let denied = response(
            &app,
            "reader",
            read_name,
            json!({"order":dutch.order["id"]}),
        )
        .await;
        assert_eq!(denied.status, 403, "{}", denied.text());
        let access = denied.json();
        assert_eq!(access["error"]["kind"], "permission_denied");
        assert!(access["data"].is_null());
        for body in [accessible.to_string(), denied.text()] {
            for private in [
                english.link.as_str(),
                dutch.link.as_str(),
                "guest@example.test",
                "Robin Example",
                "provider_id",
                "re_dashboard",
                "credential_id",
                "checkout_url",
                "tr_",
            ] {
                assert!(
                    !body.contains(private),
                    "private field in {read_name}: {private}"
                );
            }
        }
    }
    fake.http.assert_sent_count(provider_calls);
}

const PARTIAL: &str = "commerce_admin_refund_partial";

async fn reserve(app: &TestApp, order: &Value, amount: &str) -> Value {
    let attempt = super::refund_admin::payment(app, "ada", order).await;
    let input = super::refund_admin::request(&attempt, order, Some(amount));
    let response = super::order_admin::action(app, "ada", PARTIAL, input).await;
    assert_eq!(response.status, 200, "{}", response.text());
    response.json()["data"].clone()
}

fn refund_state(payment: &Value) -> Value {
    json!([
        payment["refunded"],
        payment["reserved"],
        payment["remaining"]
    ])
}

async fn balance(app: &TestApp, order: &Value) -> Value {
    refund_state(&inspect(app, order).await["items"][0])
}

fn refund_posts(fake: &MollieFake) -> usize {
    fake.http
        .sent()
        .iter()
        .filter(|request| {
            request.method() == laravel::http::Method::POST && request.url().ends_with("/refunds")
        })
        .count()
}

#[laravel::test]
async fn ac_radmin_16_requested_pending_and_uncertain_refunds_reserve_funds() {
    let (app, fake) = shop().await;
    let buyer = payment::paid(&app, &fake).await;
    let order = &buyer.order["id"];

    fake.fail_refund();
    let first = reserve(&app, order, "4.95").await;
    assert_eq!(first["status"], "requested");
    assert_eq!(
        history(&app, order, 1).await["items"][0]["status"],
        "requested"
    );
    assert_eq!(
        balance(&app, order).await,
        json!(["EUR 0.00", "EUR 4.95", "EUR 19.95"])
    );
    assert_eq!(refund_posts(&fake), 0);
    payment::sync(&app).await;
    assert_eq!(
        history(&app, order, 1).await["items"][0]["status"],
        "uncertain"
    );

    let mut uncertain = Value::Null;
    fake.update(&fake.id(), |payment| {
        uncertain = payment["_embedded"]["refunds"]
            .as_array_mut()
            .expect("provider history")
            .pop()
            .expect("ambiguous refund");
    });
    app.clock().advance(Duration::from_mins(2));
    payment::sync(&app).await;
    assert_eq!(refund_posts(&fake), 1);
    assert_eq!(
        balance(&app, order).await,
        json!(["EUR 0.00", "EUR 4.95", "EUR 19.95"])
    );

    fake.refund_status("pending");
    let other = reserve(&app, order, "1.25").await;
    assert_eq!(other["status"], "requested");
    payment::sync(&app).await;
    let latest = history(&app, order, 1).await;
    assert_eq!(latest["total"], 2);
    assert_eq!(latest["items"][0]["id"], other["id"]);
    assert_eq!(latest["items"][0]["status"], "pending");
    assert_eq!(
        balance(&app, order).await,
        json!(["EUR 0.00", "EUR 6.20", "EUR 18.70"])
    );

    uncertain["status"] = json!("failed");
    fake.update(&fake.id(), |payment| {
        payment["_embedded"]["refunds"]
            .as_array_mut()
            .expect("provider history")
            .push(uncertain);
        payment["amountRemaining"] = eur("23.65");
    });
    assert_eq!(webhook(&app, &fake.attempt(), &fake.id()).await.status, 200);
    assert_eq!(
        history(&app, order, 2).await["items"][0]["status"],
        "failed"
    );
    assert_eq!(
        balance(&app, order).await,
        json!(["EUR 0.00", "EUR 1.25", "EUR 23.65"])
    );
    assert_eq!(refund_posts(&fake), 2);
}

#[laravel::test]
async fn ac_radmin_17_payment_tab_reload_separates_requests_from_completed_refunds() {
    let (app, fake) = shop().await;
    let buyer = payment::paid(&app, &fake).await;
    let order = &buyer.order["id"];
    let request = reserve(&app, order, "4.95").await;
    assert_eq!(request["status"], "requested");

    let data = describe(&app, "ada").await;
    let payments = related_table(orders(&data), "payments");
    let control = payments["row_controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|control| control["action"] == PARTIAL)
        .expect("partial refund control");
    assert_eq!(control["success"]["then"], "reload");
    assert!(
        control["success"]["toast"]["text"]
            .as_str()
            .expect("request status")
            .to_lowercase()
            .contains("requested")
    );
    let (balances, status) = refund_on_screen(&app, order).await;
    assert_eq!(balances, json!(["EUR 0.00", "EUR 4.95", "EUR 19.95"]));
    assert_eq!(status, "requested");
    payment::sync(&app).await;
    let (balances, status) = refund_on_screen(&app, order).await;
    assert_eq!(balances, json!(["EUR 0.00", "EUR 4.95", "EUR 19.95"]));
    assert_eq!(status, "queued");

    fake.update(&fake.id(), |payment| {
        payment["amountRemaining"] = eur("19.95");
        payment["_embedded"]["refunds"][0]["status"] = json!("refunded");
    });
    assert_eq!(webhook(&app, &fake.attempt(), &fake.id()).await.status, 200);
    let (balances, status) = refund_on_screen(&app, order).await;
    assert_eq!(balances, json!(["EUR 4.95", "EUR 0.00", "EUR 19.95"]));
    assert_eq!(status, "refunded");
}

async fn refund_on_screen(app: &TestApp, order: &Value) -> (Value, Value) {
    let response = app
        .as_user("ada")
        .request("POST", "/admin/api/screens/resource.detail")
        .json(json!({
            "params":{"namespace":"commerce","resource":"orders","recordId":order},
            "query":{"tab":"payments"},
        }))
        .send()
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    let data = response.json();
    let histories = &data["data"]["props"]["data"]["related"];
    assert_eq!(histories["payments"]["total"], 1);
    assert_eq!(histories["refunds"]["total"], 1);
    let payment = &histories["payments"]["items"][0];
    let refund = &histories["refunds"]["items"][0];
    (refund_state(payment), refund["status"].clone())
}
