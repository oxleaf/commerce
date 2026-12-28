//! Exercise financial controls through the same authenticated requests the order editor uses.

use oxleaf::action::ContentEvent;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::order_admin::{describe, orders, read};
use super::payment::MollieFake;

pub(super) async fn shop() -> (TestApp, MollieFake) {
    super::ac_oadmin_history::shop(|_| {}).await
}

pub(super) async fn payment(app: &TestApp, user: &str, order: &Value) -> Value {
    let page = read(
        app,
        user,
        "commerce_admin_order_payments",
        json!({"order":order}),
    )
    .await;
    assert!(page["total"].as_u64().unwrap() > 0);
    page["items"][0].clone()
}

pub(super) fn request(row: &Value, order: &Value, amount: Option<&str>) -> Value {
    let key = if amount.is_some() {
        "partial_request_id"
    } else {
        "full_request_id"
    };
    let mut input = json!({
        "order": order,
        "payment": row["id"],
        "currency": row["currency"],
        "base_version": row["version"],
        "request_id": row[key]
    });
    if let Some(value) = amount {
        input["amount"] = json!(value);
    }
    input
}

pub(super) fn sections(resource: &Value) -> &[Value] {
    resource["detail"]["tabs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|tab| tab["handle"] == "payments")
        .expect("payments tab")["sections"]
        .as_array()
        .expect("payment sections")
}

#[laravel::test]
async fn ac_radmin_01_financial_actions_stay_inside_the_order_payment_tab() {
    let (app, _) = shop().await;
    let data = describe(&app, "ada").await;
    let menu = data["nav"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["namespace"] == "commerce")
        .unwrap();
    let items = menu["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["resource"], "commerce.orders");
    assert_eq!(data["slots"].as_array().unwrap().len(), 3);
    let order = orders(&data);
    let tabs = order["detail"]["tabs"].as_array().unwrap();
    let names: Vec<_> = tabs.iter().map(|t| t["handle"].as_str().unwrap()).collect();
    assert_eq!(names, ["order", "customer", "payments", "emails"]);
    let tables = sections(order);
    assert_eq!(tables.len(), 2);
    assert_eq!(tables[0]["name"], "payments");
    assert_eq!(tables[1]["name"], "refunds");
    assert_eq!(tables[0]["table"]["read"], "commerce_admin_order_payments");
    assert_eq!(tables[1]["table"]["read"], "commerce_admin_order_refunds");
    for table in tables {
        assert_eq!(table["kind"], "related");
        assert_eq!(table["table"]["input"]["order"], json!({"record":"id"}));
    }
    for tab in tabs.iter().filter(|t| t["handle"] != "payments") {
        assert!(!tab.to_string().contains("commerce_admin_refund"));
        assert!(!tab.to_string().contains("commerce_payment_review"));
    }
    let headless = super::fixture::catalog().await;
    let data = describe(&headless, "ada").await;
    assert!(
        !data["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|resource| resource["namespace"] == "commerce")
    );
    assert!(
        !data["nav"]
            .as_array()
            .unwrap()
            .iter()
            .any(|group| group["namespace"] == "commerce")
    );
}

use super::ac_orders::{EN, NL, audit, ok, set_stock};
use super::order_admin::action;
use super::payment as provider;

const FULL: &str = "commerce_admin_refund_full";
const PARTIAL: &str = "commerce_admin_refund_partial";
const REVIEW: &str = "commerce_payment_review";

#[laravel::test]
async fn ac_radmin_08_order_management_on_another_site_does_not_authorize_financial_actions() {
    let (app, fake) = shop().await;
    let guest = provider::guest(&app, NL).await;
    ok(&provider::start(&app, &guest.link, json!({})).await);
    fake.status(&fake.id(), "paid");
    fake.update(&fake.id(), |paid| {
        paid["amountChargedBack"] = json!({"currency":"EUR","value":"1.00"});
    });
    let notification = provider::webhook(&app, &fake.attempt(), &fake.id()).await;
    assert_eq!(notification.status, 200);
    let order = &guest.order["id"];
    let manager = payment(&app, "ada", order).await;
    let reader = payment(&app, "mixed", order).await;
    assert_eq!(manager["can_manage"], true);
    assert_eq!(reader["can_manage"], false);
    assert_eq!(reader["attention"]["chargeback"], true);
    for id in ["full_request_id", "partial_request_id"] {
        assert!(manager[id].is_string());
        assert!(reader[id].is_null());
    }
    let before = audit(&app).await;
    let calls = fake.http.sent().len();
    for (name, input) in [
        (FULL, request(&manager, order, None)),
        (PARTIAL, request(&manager, order, Some("2.50"))),
        (
            REVIEW,
            json!({"payment":manager["id"],"base_version":manager["version"],"reason":"chargeback"}),
        ),
    ] {
        let denied = action(&app, "mixed", name, input).await;
        assert_eq!(denied.status, 403, "{name}: {}", denied.text());
    }
    assert_eq!(audit(&app).await, before);
    assert_eq!(payment(&app, "mixed", order).await, reader);
    fake.http.assert_sent_count(calls);
}

#[laravel::test]
async fn ac_radmin_09_refund_eligibility_follows_the_original_provider_and_confirmed_balance() {
    use laravel::db::{self, col, values};
    let (app, fake) = super::ac_oadmin_history::shop(|c| {
        c.payment_gateways(NL, &["local"]);
    })
    .await;
    let buyer = provider::opened(&app).await;
    let id = &buyer.order["id"];
    let open = payment(&app, "ada", id).await;
    assert!(open["partial_request_id"].is_null());
    assert!(open["full_request_id"].is_null());
    fake.status(&fake.id(), "paid");
    let notified = provider::webhook(&app, &fake.attempt(), &fake.id()).await;
    assert_eq!(notified.status, 200);
    let paid = payment(&app, "ada", id).await;
    assert!(paid["full_request_id"].is_string());
    let payment_id: laravel::str::Uuid = serde_json::from_value(paid["id"].clone()).unwrap();
    let order_id: laravel::str::Uuid = serde_json::from_value(id.clone()).unwrap();
    // Model an earlier receipt on a site which no longer offers the provider for new sales.
    app.scope(async || {
        db::table("commerce_orders")
            .filter(col("id").eq(order_id))
            .update(values! {site:NL})
            .await
            .unwrap();
    })
    .await;
    let previous = payment(&app, "ada", id).await;
    assert!(previous["partial_request_id"].is_string());
    let result = action(&app, "ada", PARTIAL, request(&previous, id, Some("1"))).await;
    assert_eq!(result.status, 200, "{}", result.text());
    let registered = payment(&app, "ada", id).await;
    assert!(registered["full_request_id"].is_string());
    let description = describe(&app, "ada").await;
    let key = orders(&description)["record_key"].as_str().unwrap();
    // A provider change can add or remove controls even without a payment write.
    app.scope(async || {
        db::table("commerce_payments")
            .filter(col("id").eq(payment_id))
            .update(values! {mode:"live"})
            .await
            .unwrap();
    })
    .await;
    let mismatched = payment(&app, "ada", id).await;
    assert_eq!(registered["version"], mismatched["version"]);
    assert_eq!(registered["id"], mismatched["id"]);
    assert_ne!(
        registered[key], mismatched[key],
        "the available actions changed"
    );
    assert!(mismatched["full_request_id"].is_null());
    assert!(mismatched["partial_request_id"].is_null());
    let mut invalid = request(&mismatched, id, None);
    invalid["request_id"] = json!(laravel::str::Uuid::new_v4());
    assert_eq!(action(&app, "ada", FULL, invalid).await.status, 409);
    for limit in [None, Some(0_i64)] {
        app.scope(async || {
            db::table("commerce_payments")
                .filter(col("id").eq(payment_id))
                .update(values! {mode:"test",refundable:limit})
                .await
                .unwrap();
        })
        .await;
        let unavailable = payment(&app, "ada", id).await;
        assert!(unavailable["partial_request_id"].is_null());
        assert!(unavailable["full_request_id"].is_null());
        let mut invalid = request(&unavailable, id, None);
        invalid["request_id"] = json!(laravel::str::Uuid::new_v4());
        assert_eq!(action(&app, "ada", FULL, invalid).await.status, 409);
    }
    assert_eq!(super::ac_cart::rows(&app, "commerce_refunds").await, 1);
}

#[laravel::test]
async fn ac_radmin_18_refunds_preserve_fulfillment_and_pending_stock_settlement() {
    let (app, fake) = Box::pin(shop()).await;
    set_stock(&app, json!(3)).await;
    let buyer = provider::paid(&app, &fake).await;
    let id = &buyer.order["id"];
    app.as_user("ada")
        .dispatch_json(
            "commerce_order_fulfill",
            json!({
                "order":id,"base_version":buyer.order["version"]
            }),
        )
        .await
        .unwrap();
    let before = provider::current(&app, &buyer).await;
    let count = app.mailbox().len();
    let row = payment(&app, "ada", id).await;
    fake.refund_status("refunded");
    assert_eq!(
        action(&app, "ada", FULL, request(&row, id, None))
            .await
            .status,
        200
    );
    provider::sync(&app).await;
    assert_eq!(payment(&app, "ada", id).await["refunded"], "EUR 24.90");
    assert_eq!(provider::current(&app, &buyer).await, before);
    assert_eq!(provider::stock(&app).await, 2);
    assert_eq!(app.mailbox().len(), count);
    let guest = provider::opened(&app).await;
    let (attempt, provider_id) = (fake.attempt(), fake.id());
    super::payment_lifecycle::reach_stock_limit(&app, &fake).await;
    fake.status(&provider_id, "paid");
    assert_eq!(
        provider::webhook(&app, &attempt, &provider_id).await.status,
        200
    );
    let order = &guest.order["id"];
    let blocked = payment(&app, "ada", order).await;
    assert_eq!(blocked["attention"]["stock_out_of_range"], true);
    assert!(blocked["partial_request_id"].is_string());
    let refund = action(&app, "ada", PARTIAL, request(&blocked, order, Some("4,95"))).await;
    assert_eq!(refund.status, 200, "{}", refund.text());
    provider::sync(&app).await;
    assert_eq!(provider::stock(&app).await, i64::MIN);
    assert_eq!(
        provider::current(&app, &guest).await["status"],
        "awaiting_payment"
    );
    set_stock(&app, json!(3)).await;
    assert_eq!(
        provider::webhook(&app, &attempt, &provider_id).await.status,
        200
    );
    assert_eq!(provider::stock(&app).await, 2);
    assert_eq!(provider::current(&app, &guest).await["status"], "paid");
    assert_eq!(payment(&app, "ada", order).await["refunded"], "EUR 4.95");
}

#[laravel::test]
async fn ac_radmin_23_one_financial_request_records_the_operator_before_provider_processing() {
    let (app, fake) = shop().await;
    let guest = provider::paid(&app, &fake).await;
    let id = &guest.order["id"];
    let row = payment(&app, "sam", id).await;
    let input = request(&row, id, Some("5.00"));
    let event_count = || {
        app.events()
            .into_iter()
            .filter(|e| e.name() == "PaymentUpdated")
            .count()
    };
    let before = event_count();
    for _ in 0..2 {
        let result = action(&app, "sam", PARTIAL, input.clone()).await;
        assert_eq!(result.status, 200, "{}", result.text());
    }
    assert_eq!(event_count(), before + 1);
    let entries = audit(&app).await;
    let matches = entries["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["code"] == "commerce.refund_requested")
        .collect::<Vec<_>>();
    assert_eq!(matches.len(), 1);
    let entry = matches[0];
    assert_eq!(entry["actor"]["user"], json!(app.id("user.sam")));
    assert_eq!(entry["target"]["id"], *id);
    assert_eq!(entry["source"], "admin");
    assert_eq!(entry["site"], EN);
    assert_eq!(entry["details"]["payment"], row["id"]);
    assert_eq!(entry["details"]["amount"], 500);
    assert_eq!(entry["details"]["currency"], "EUR");
    assert!(!entry.to_string().contains("guest@example.test"));
    provider::sync(&app).await;
    let later = audit(&app).await;
    assert_eq!(later["items"][0]["actor"]["kind"], "extension");
    assert_eq!(
        later["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["code"] == "commerce.refund_requested")
            .count(),
        1
    );
}

#[laravel::test]
async fn ac_radmin_24_the_operator_language_covers_financial_actions_and_feedback() {
    let (app, _) = shop().await;
    let english = describe(&app, "ada").await;
    let dutch = describe(&app, "noor").await;
    let en = sections(orders(&english));
    let nl = sections(orders(&dutch));
    for (i, (a, b)) in [("Payments", "Betalingen"), ("Refunds", "Terugbetalingen")]
        .into_iter()
        .enumerate()
    {
        assert_eq!(en[i]["heading"]["text"], a);
        assert_eq!(nl[i]["heading"]["text"], b);
        assert_ne!(en[i]["table"]["columns"], nl[i]["table"]["columns"]);
        assert_ne!(en[i]["table"]["empty"], nl[i]["table"]["empty"]);
    }
    let controls = nl[0]["table"]["row_controls"].as_array().unwrap();
    assert_eq!(controls.len(), 5);
    for control in controls {
        let input = &control["input"];
        assert_eq!(input["payment"], json!({"row":"id"}));
        assert_eq!(input["base_version"], json!({"row":"version"}));
        assert_eq!(control["success"]["then"], "reload");
        assert!(
            control["errors"]["stale_version"]["text"]
                .as_str()
                .unwrap()
                .contains("opnieuw")
        );
        match control["action"].as_str().unwrap() {
            FULL => assert_eq!(control["label"]["text"], "Volledig terugbetalen"),
            PARTIAL => assert_eq!(control["form"]["submit"]["text"], "Terugbetaling aanvragen"),
            REVIEW => assert!(
                control["confirm"]["title"]["text"]
                    .as_str()
                    .unwrap()
                    .contains("beoordelen")
            ),
            other => panic!("unexpected financial action {other}"),
        }
    }
}
