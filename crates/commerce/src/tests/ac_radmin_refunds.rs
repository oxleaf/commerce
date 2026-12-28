use laravel::http::Method;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::order_admin::{action, describe, orders};
use super::payment::{self, MollieFake};
use super::refund_admin::{payment, request, sections, shop};

const FULL: &str = "commerce_admin_refund_full";
const PARTIAL: &str = "commerce_admin_refund_partial";

async fn control(app: &TestApp, action: &str) -> Value {
    let description = describe(app, "ada").await;
    sections(orders(&description))[0]["table"]["row_controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|control| control["action"] == action)
        .unwrap_or_else(|| panic!("Missing control for {action}"))
        .clone()
}

fn assert_control_inputs(control: &Value, request_id: &str) {
    assert_eq!(
        control["input"],
        json!({
            "order":{"record":"id"},
            "payment":{"row":"id"},
            "currency":{"row":"currency"},
            "base_version":{"row":"version"},
            "request_id":{"row":request_id},
        })
    );
}

fn refund_posts(fake: &MollieFake) -> usize {
    fake.http
        .sent()
        .iter()
        .filter(|request| request.method() == Method::POST && request.url().ends_with("/refunds"))
        .count()
}

#[laravel::test]
async fn ac_radmin_10_full_refund_confirms_and_reserves_the_displayed_balance() {
    let (app, fake) = shop().await;
    let guest = payment::paid(&app, &fake).await;
    let order = &guest.order["id"];
    let row = payment(&app, "ada", order).await;
    assert_eq!(row["remaining"], "EUR 24.90");
    let result = action(&app, "ada", FULL, request(&row, order, None)).await;
    assert_eq!(result.status, 200, "{}", result.text());
    assert_eq!(result.json()["data"]["status"], "requested");
    assert_eq!(result.json()["data"]["amount"], "EUR 24.90");
    assert_eq!(refund_posts(&fake), 0);
    let reserved = payment(&app, "ada", order).await;
    assert_eq!(reserved["reserved"], "EUR 24.90");
    assert_eq!(reserved["refunded"], "EUR 0.00");
    assert_eq!(reserved["remaining"], "EUR 0.00");

    let full = control(&app, FULL).await;
    assert_control_inputs(&full, "full_request_id");
    let confirmation = &full["confirm"];
    assert_eq!(confirmation["danger"], true);
    assert_eq!(full["success"]["then"], "reload");
    let args = format!(
        "{}{}",
        confirmation["title"]["args"], confirmation["text"]["args"]
    );
    assert!(args.contains("\"row\":\"payment_reference\""), "{args}");
    assert!(args.contains("\"row\":\"remaining\""), "{args}");
}

#[laravel::test]
async fn ac_radmin_11_partial_refund_accepts_exact_decimal_text_and_the_remaining_balance() {
    let (app, fake) = shop().await;
    let guest = payment::paid(&app, &fake).await;
    let order = &guest.order["id"];
    for (entered, expected) in [
        ("4,95", "EUR 4.95"),
        ("1.00", "EUR 1.00"),
        ("18.95", "EUR 18.95"),
    ] {
        let row = payment(&app, "ada", order).await;
        let result = action(&app, "ada", PARTIAL, request(&row, order, Some(entered))).await;
        assert_eq!(result.status, 200, "{}", result.text());
        assert_eq!(result.json()["data"]["amount"], expected);
    }
    let charged = payment(&app, "ada", order).await;
    assert_eq!(charged["remaining"], "EUR 0.00");
    assert_eq!(charged["reserved"], "EUR 24.90");
    assert_eq!(refund_posts(&fake), 0);

    let partial = control(&app, PARTIAL).await;
    assert_control_inputs(&partial, "partial_request_id");
    assert!(partial["confirm"].is_null());
    let form = &partial["form"];
    assert_eq!(form["mode"], "create");
    assert_eq!(form["layout"], "dialog");
    assert_eq!(form["submit"]["text"], "Request refund");
    let field = &form["fields"][0];
    assert_eq!(field["input"], "amount");
    assert_eq!(field["required"], true);
    assert!(field["default"].is_null());
    let context = format!(
        "{}{}{}",
        form["title"]["args"], field["help"]["args"], field["label"]["args"]
    );
    for key in ["payment_reference", "remaining", "currency"] {
        assert!(context.contains(&format!("\"row\":\"{key}\"")), "{context}");
    }
}

#[laravel::test]
async fn ac_radmin_12_invalid_partial_amounts_cannot_reserve_funds() {
    let (app, fake) = shop().await;
    let guest = payment::paid(&app, &fake).await;
    let order = &guest.order["id"];
    let row = payment(&app, "ada", order).await;
    let mut missing = request(&row, order, Some("1.00"));
    missing.as_object_mut().unwrap().remove("amount");
    let required = action(&app, "ada", PARTIAL, missing).await;
    assert_eq!(required.status, 400, "{}", required.text());
    assert_eq!(required.json()["error"]["issues"][0]["pointer"], "/amount");
    assert_eq!(required.json()["error"]["issues"][0]["code"], "missing");
    for entered in [
        "",
        " ",
        "0",
        "0,00",
        "-1",
        "3,3.3",
        "24.901",
        "92233720368547758.08",
        "24.91",
    ] {
        let result = action(&app, "ada", PARTIAL, request(&row, order, Some(entered))).await;
        assert_eq!(result.status, 422, "{}", result.text());
        let reply = result.json();
        let problem = &reply["error"]["problems"][0];
        let key = if entered == "24.91" {
            "commerce.admin.refund.amount_exceeds_balance"
        } else {
            "commerce.admin.refund.amount_invalid"
        };
        assert_eq!(problem["path"], "amount", "{}", result.text());
        assert_eq!(problem["key"], key, "{}", result.text());
    }
    let mut wrong_currency = request(&row, order, Some("4.95"));
    wrong_currency["currency"] = json!("USD");
    let denied = action(&app, "ada", PARTIAL, wrong_currency).await;
    assert_eq!(denied.status, 409, "{}", denied.text());
    let original = payment(&app, "ada", order).await;
    assert_eq!(original["reserved"], "EUR 0.00");
    assert_eq!(original["version"], row["version"]);
    assert_eq!(refund_posts(&fake), 0);

    for (currency, malformed, entered, expected) in [
        ("JPY", "1.1", "1", "JPY 1"),
        ("KWD", "0.0011", "0,001", "KWD 0.001"),
    ] {
        let guest = payment::paid(&app, &fake).await;
        let order = &guest.order["id"];
        let row = payment(&app, "ada", order).await;
        let id: laravel::str::Uuid = serde_json::from_value(row["id"].clone()).unwrap();
        app.scope(async || {
            use laravel::db::{self, col, values};
            db::table("commerce_payments")
                .filter(col("id").eq(id))
                .update(values! {currency: currency})
                .await
                .expect("an earlier receipt in this currency");
        })
        .await;
        let row = payment(&app, "ada", order).await;
        let invalid = action(&app, "ada", PARTIAL, request(&row, order, Some(malformed))).await;
        assert_eq!(invalid.status, 422, "{}", invalid.text());
        let valid = action(&app, "ada", PARTIAL, request(&row, order, Some(entered))).await;
        assert_eq!(valid.status, 200, "{}", valid.text());
        assert_eq!(valid.json()["data"]["amount"], expected);
    }
    assert_eq!(refund_posts(&fake), 0);
}

#[laravel::test]
async fn ac_radmin_13_changes_invalidate_an_open_refund_confirmation() {
    let (app, fake) = shop().await;
    let guest = payment::paid(&app, &fake).await;
    let order = &guest.order["id"];
    let before = payment(&app, "ada", order).await;
    let full = request(&before, order, None);
    let still_affordable = request(&before, order, Some("1.00"));
    fake.update(&fake.id(), |stored| {
        stored["amountChargedBack"] = json!({"currency":"EUR","value":"1.00"});
    });
    let notification = payment::webhook(&app, &fake.attempt(), &fake.id()).await;
    assert_eq!(notification.status, 200, "{}", notification.text());
    for (wire, input) in [(FULL, full), (PARTIAL, still_affordable)] {
        let refused = action(&app, "ada", wire, input).await;
        assert_eq!(refused.status, 409, "{}", refused.text());
        assert_eq!(refused.json()["error"]["kind"], "stale_version");
        assert!(
            control(&app, wire).await["errors"]["stale_version"]["text"]
                .as_str()
                .expect("stale version message")
                .to_lowercase()
                .contains("reload")
        );
    }
    let current = payment(&app, "ada", order).await;
    assert_ne!(current["version"], before["version"]);
    assert_eq!(current["reserved"], "EUR 0.00");
    assert_eq!(current["remaining"], "EUR 23.90");
    assert_eq!(refund_posts(&fake), 0);
}

#[laravel::test]
async fn ac_radmin_14_only_an_identical_request_can_recover_a_refund() {
    let (app, fake) = shop().await;
    let guest = payment::paid(&app, &fake).await;
    let order = &guest.order["id"];
    let row = payment(&app, "ada", order).await;
    let input = request(&row, order, Some("4.95"));
    let first = action(&app, "ada", PARTIAL, input.clone()).await;
    assert_eq!(first.status, 200, "{}", first.text());
    let first = first.json()["data"].clone();
    let audit = super::ac_orders::audit(&app).await;
    let duplicate = action(&app, "ada", PARTIAL, input.clone()).await;
    assert_eq!(duplicate.status, 200, "{}", duplicate.text());
    assert_eq!(duplicate.json()["data"], first);
    assert_eq!(super::ac_orders::audit(&app).await, audit);

    let mut changed_amount = input.clone();
    changed_amount["amount"] = json!("1.00");
    let mut changed_kind = input.clone();
    changed_kind.as_object_mut().unwrap().remove("amount");
    let mut wrong_order = input.clone();
    wrong_order["order"] = json!(laravel::str::Uuid::new_v4());
    let before = super::ac_cart::rows(&app, "commerce_refunds").await;
    for (wire, payload) in [
        (PARTIAL, changed_amount),
        (FULL, changed_kind),
        (PARTIAL, wrong_order),
    ] {
        let conflict = action(&app, "ada", wire, payload).await;
        assert_eq!(conflict.status, 409, "{}", conflict.text());
    }

    let other = payment::paid(&app, &fake).await;
    let other_order = &other.order["id"];
    let other_row = payment(&app, "ada", other_order).await;
    let mut changed_payment = request(&other_row, other_order, Some("4.95"));
    changed_payment["request_id"] = input["request_id"].clone();
    let conflict = action(&app, "ada", PARTIAL, changed_payment).await;
    assert_eq!(conflict.status, 409, "{}", conflict.text());
    assert_eq!(conflict.json()["error"]["reason"], "refund_request_reused");
    assert_eq!(super::ac_cart::rows(&app, "commerce_refunds").await, before);
    assert_eq!(refund_posts(&fake), 0);
}

#[laravel::test]
async fn ac_radmin_15_concurrent_reservations_cannot_both_use_the_same_payment_version() {
    let (app, fake) = shop().await;
    let guest = payment::paid(&app, &fake).await;
    let order = &guest.order["id"];
    let row = payment(&app, "ada", order).await;
    let input = request(&row, order, Some("1.00"));
    let mut concurrent = input.clone();
    concurrent["request_id"] = json!(laravel::str::Uuid::new_v4());
    let (a, b) = laravel::task::join!(
        action(&app, "ada", PARTIAL, input),
        action(&app, "sam", PARTIAL, concurrent)
    );
    let (success, refused) = if a.status == 200 { (a, b) } else { (b, a) };
    assert_eq!(success.status, 200, "{}", success.text());
    assert_eq!(refused.status, 409, "{}", refused.text());
    assert_eq!(refused.json()["error"]["kind"], "stale_version");
    assert_eq!(super::ac_cart::rows(&app, "commerce_refunds").await, 1);
    let current = payment(&app, "ada", order).await;
    assert_eq!(current["remaining"], "EUR 23.90");

    let stale_full = action(&app, "ada", FULL, request(&row, order, None)).await;
    assert_eq!(stale_full.status, 409, "{}", stale_full.text());
    assert_eq!(stale_full.json()["error"]["kind"], "stale_version");
    let full = action(&app, "ada", FULL, request(&current, order, None)).await;
    assert_eq!(full.status, 200, "{}", full.text());
    assert_eq!(full.json()["data"]["amount"], "EUR 23.90");
    assert_eq!(refund_posts(&fake), 0);
}
