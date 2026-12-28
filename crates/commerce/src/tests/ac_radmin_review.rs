//! Financial reviews on the Payments tab of an order.

use std::time::Duration;

use laravel::str::Uuid;
use oxleaf::testing::{TestApp, TestResponse};
use serde_json::{Value, json};

use super::ac_cart::token;
use super::ac_orders::{EN, audit, ok, set_stock};
use super::order_admin::{action, describe, orders, read};
use super::payment::{
    Guest, MollieFake, current, detail, guest, opened, paid, start, stock, sync, webhook,
};
use super::payment_lifecycle::reach_stock_limit;
use super::refund_admin::shop;

const REVIEW: &str = "commerce_payment_review";

async fn table(app: &TestApp, user: &str) -> Value {
    let description = describe(app, user).await;
    let tab = orders(&description)["detail"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["handle"] == "payments")
        .expect("Payments tab");
    tab["sections"][0]["table"].clone()
}

#[laravel::test]
async fn ac_radmin_19_each_financial_reason_has_its_own_confirmation() {
    let (app, _) = shop().await;
    let table = table(&app, "ada").await;
    let reviews: Vec<_> = table["row_controls"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|control| control["action"] == REVIEW)
        .collect();
    assert_eq!(reviews.len(), 3);
    for (reason, label, title) in [
        (
            "chargeback",
            "Review chargeback",
            "Review chargeback on {payment}?",
        ),
        (
            "late_payment",
            "Review late payment",
            "Review late payment on {payment}?",
        ),
        (
            "duplicate_payment",
            "Review duplicate payment",
            "Review duplicate payment on {payment}?",
        ),
    ] {
        let control = reviews
            .iter()
            .find(|control| control["input"]["reason"]["value"] == reason)
            .expect("one control for each reason");
        assert_eq!(control["label"]["text"], label);
        assert_eq!(control["input"]["payment"], json!({"row":"id"}));
        assert_eq!(control["input"]["base_version"], json!({"row":"version"}));
        assert_eq!(control["confirm"]["title"]["text"], title);
        assert_eq!(
            control["confirm"]["title"]["args"]["payment"],
            json!({"row":"payment_reference"})
        );
        assert_eq!(
            control["visible_when"],
            json!({"all":[
                {"eq":[{"row":"can_manage"}, true]},
                {"eq":[{"row":format!("attention.{reason}")}, true]}
            ]})
        );
        assert_eq!(control["success"]["then"], "reload");
    }
}

#[laravel::test]
async fn ac_radmin_20_reviews_are_independent_and_show_the_latest_actor_and_time() {
    let (app, fake) = Box::pin(shop()).await;
    let (buyer, attempt) = duplicate_with_chargeback(&app, &fake).await;
    let both = row(&app, &buyer, &attempt).await;
    assert_eq!(
        both["attention"],
        json!({"chargeback":true,"duplicate_payment":true})
    );
    let calls = fake.http.sent().len();

    let first = review(&app, "ada", &both, "chargeback").await;
    assert_eq!(first.status, 200, "{}", first.text());
    let only_duplicate = row(&app, &buyer, &attempt).await;
    assert_eq!(
        only_duplicate["attention"],
        json!({"duplicate_payment":true})
    );
    assert_eq!(only_duplicate["reviewed_reason"], "chargeback");
    assert_eq!(
        only_duplicate["reviewed_by"],
        json!({
            "kind":"user", "user":app.id("user.ada"), "name":"Ada Admin"
        })
    );
    assert_eq!(
        only_duplicate["reviewed_at"],
        crate::ops::time::wire(app.clock().now())
    );

    app.clock().advance(Duration::from_secs(60));
    let staff = token(&app, "Finance agent", json!(["view", "edit"])).await;
    app.as_principal(staff)
        .dispatch_json(REVIEW, input(&only_duplicate, "duplicate_payment"))
        .await
        .expect("record the same decision through the existing agent action");
    let latest = row(&app, &buyer, &attempt).await;
    assert_eq!(latest["attention"], json!({}));
    assert_eq!(latest["reviewed_reason"], "duplicate_payment");
    assert_eq!(latest["reviewed_by"]["kind"], "token");
    assert_eq!(latest["reviewed_by"]["token_name"], "Finance agent");
    assert_eq!(latest["reviewed_by"]["user"], json!(app.id("user.ada")));
    assert_eq!(latest["reviewed_by"]["name"], "Ada Admin");
    assert_eq!(
        latest["reviewed_at"],
        crate::ops::time::wire(app.clock().now())
    );

    let audit = audit(&app).await;
    let entries: Vec<_> = audit["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["action"] == "ReviewPayment")
        .collect();
    assert_eq!(entries.len(), 2);
    for (entry, reason) in entries.iter().zip(["duplicate_payment", "chargeback"]) {
        assert_eq!(entry["target"]["id"], buyer.order["id"]);
        assert_eq!(entry["details"]["payment"], attempt);
        assert_eq!(entry["details"]["reviewed"], reason);
    }
    assert_eq!(entries[0]["actor"]["token"], latest["reviewed_by"]["token"]);
    assert_eq!(entries[1]["actor"]["user"], json!(app.id("user.ada")));
    fake.http.assert_sent_count(calls);
}

#[laravel::test]
async fn ac_radmin_21_stale_or_completed_reviews_keep_the_original_decision() {
    let (app, fake) = Box::pin(shop()).await;
    let (buyer, attempt) = duplicate_with_chargeback(&app, &fake).await;
    let both = row(&app, &buyer, &attempt).await;
    let success = review(&app, "sam", &both, "chargeback").await;
    assert_eq!(success.status, 200, "{}", success.text());
    let latest = row(&app, &buyer, &attempt).await;
    let before = audit(&app).await;
    let payment = detail(&app, &attempt).await;
    let order = current(&app, &buyer).await;
    let quantity = stock(&app).await;
    let events = app.events().len();
    let calls = fake.http.sent().len();

    let stale = review(&app, "ada", &both, "duplicate_payment").await;
    assert_eq!(stale.status, 409, "{}", stale.text());
    assert_eq!(stale.json()["error"]["kind"], "stale_version");
    let closed = review(&app, "ada", &latest, "chargeback").await;
    assert_eq!(closed.status, 409, "{}", closed.text());
    assert_eq!(closed.json()["error"]["reason"], "payment_review");
    assert_eq!(detail(&app, &attempt).await, payment);
    assert_eq!(current(&app, &buyer).await, order);
    assert_eq!(stock(&app).await, quantity);
    assert_eq!(audit(&app).await, before);
    assert_eq!(app.events().len(), events);
    fake.http.assert_sent_count(calls);
}

#[laravel::test]
async fn ac_radmin_22_operational_warnings_stay_open_until_recovery() {
    let (app, fake) = Box::pin(shop()).await;
    set_stock(&app, json!(3)).await;
    let table = table(&app, "ada").await;
    let columns = table["columns"].as_array().unwrap();
    let financial = columns
        .iter()
        .find(|column| column["member"] == "financial_status")
        .unwrap();
    let badges = financial["badges"].to_string();
    let actions = table["row_controls"].to_string();
    for warning in [
        "uncertain",
        "awaiting_webhook",
        "stock_out_of_range",
        "refund_uncertain",
    ] {
        assert!(badges.contains(&format!("attention.{warning}")));
        assert!(!actions.contains(&format!("attention.{warning}")));
    }

    let buyer = guest(&app, EN).await;
    fake.fail_create();
    ok(&start(&app, &buyer.link, json!({})).await);
    let attempt = fake.attempt();
    assert_unreviewable(&app, &buyer, &attempt, "uncertain").await;
    fake.status(&fake.id(), "paid");
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    assert_unreviewable(&app, &buyer, &attempt, "awaiting_webhook").await;

    let paid_buyer = paid(&app, &fake).await;
    let attempt = fake.attempt();
    fake.fail_refund();
    app.as_user("ada")
        .dispatch_json(
            "commerce_payment_refund",
            json!({"payment":attempt,"amount":495,"request_id":Uuid::new_v4()}),
        )
        .await
        .expect("reserve the refund");
    sync(&app).await;
    assert_unreviewable(&app, &paid_buyer, &attempt, "refund_uncertain").await;

    let blocked = opened(&app).await;
    let (attempt, provider) = (fake.attempt(), fake.id());
    reach_stock_limit(&app, &fake).await;
    fake.status(&provider, "paid");
    assert_eq!(webhook(&app, &attempt, &provider).await.status, 200);
    assert_unreviewable(&app, &blocked, &attempt, "stock_out_of_range").await;
}

async fn assert_unreviewable(app: &TestApp, buyer: &Guest, attempt: &str, reason: &str) {
    let current = row(app, buyer, attempt).await;
    assert_eq!(current["attention"][reason], true);
    let before = detail(app, attempt).await;
    let rejected = review(app, "ada", &current, reason).await;
    assert_eq!(rejected.status, 409, "{}", rejected.text());
    assert_eq!(rejected.json()["error"]["reason"], "payment_review");
    assert_eq!(detail(app, attempt).await, before);
}

async fn duplicate_with_chargeback(app: &TestApp, fake: &MollieFake) -> (Guest, String) {
    set_stock(app, json!(3)).await;
    let buyer = opened(app).await;
    let (attempt, provider) = (fake.attempt(), fake.id());
    fake.status(&provider, "failed");
    assert_eq!(webhook(app, &attempt, &provider).await.status, 200);
    ok(&start(app, &buyer.link, json!({})).await);
    fake.status(&fake.id(), "paid");
    assert_eq!(webhook(app, &fake.attempt(), &fake.id()).await.status, 200);
    fake.status(&provider, "paid");
    assert_eq!(webhook(app, &attempt, &provider).await.status, 200);
    fake.update(&provider, |payment| {
        payment["amountChargedBack"] = json!({"currency":"EUR","value":"3.00"});
        payment["amountRemaining"] = json!({"currency":"EUR","value":"21.90"});
    });
    assert_eq!(webhook(app, &attempt, &provider).await.status, 200);
    (buyer, attempt)
}

async fn row(app: &TestApp, buyer: &Guest, attempt: &str) -> Value {
    read(
        app,
        "ada",
        "commerce_admin_order_payments",
        json!({"order": buyer.order["id"]}),
    )
    .await["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|payment| payment["id"] == attempt)
        .expect("specific payment shown on the order")
        .clone()
}

fn input(row: &Value, reason: &str) -> Value {
    json!({"payment":row["id"], "base_version":row["version"], "reason":reason})
}

async fn review(app: &TestApp, user: &str, row: &Value, reason: &str) -> TestResponse {
    action(app, user, REVIEW, input(row, reason)).await
}

#[laravel::test]
async fn changing_one_payment_invalidates_only_its_open_admin_controls() {
    let (app, fake) = Box::pin(shop()).await;
    let (buyer, attempt) = duplicate_with_chargeback(&app, &fake).await;
    let other = fake.attempt();
    assert_ne!(other, attempt);
    let described = describe(&app, "ada").await;
    let key = orders(&described)["record_key"]
        .as_str()
        .expect("native record key");
    let opened = row(&app, &buyer, &attempt).await;
    let unchanged = row(&app, &buyer, &other).await;
    assert!(opened[key].is_string());
    assert_ne!(opened[key], unchanged[key]);
    assert_eq!(opened[key], row(&app, &buyer, &attempt).await[key]);

    let confirmed = review(&app, "ada", &opened, "chargeback").await;
    assert_eq!(confirmed.status, 200, "{}", confirmed.text());
    let updated = row(&app, &buyer, &attempt).await;
    assert_eq!(updated["id"], opened["id"]);
    assert_eq!(updated["payment_reference"], opened["payment_reference"]);
    assert_ne!(
        updated[key], opened[key],
        "a financial decision must close open controls on the previous version"
    );
    assert_eq!(row(&app, &buyer, &other).await[key], unchanged[key]);

    let order = &buyer.order["id"];
    let receipt = action(
        &app,
        "ada",
        "commerce_admin_refund_partial",
        super::refund_admin::request(&updated, order, Some("1.37")),
    )
    .await;
    assert_eq!(receipt.status, 200, "{}", receipt.text());
    assert_ne!(row(&app, &buyer, &attempt).await[key], updated[key]);
    let current = read(
        &app,
        "ada",
        "commerce_admin_order_get",
        json!({"order":order}),
    )
    .await;
    assert_eq!(current[key], *order);
    for (name, input) in [
        ("commerce_admin_order_list", json!({})),
        ("commerce_admin_order_emails", json!({"order":order})),
        ("commerce_admin_order_refunds", json!({"order":order})),
    ] {
        let page = read(&app, "ada", name, input).await;
        assert!(page["total"].as_u64().unwrap() > 0);
        for record in page["items"].as_array().unwrap() {
            assert!(record[key].is_string(), "{name}");
            assert_eq!(record[key], record["id"], "{name}");
        }
    }
}
