//! Refunds through staff actions, provider notifications and scheduled recovery.

use std::time::Duration;

use laravel::http::{Method, client};
use laravel::str::Uuid;
use oxleaf::ErrorKind;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::ac_cart::{rows, token};
use super::payment::{MollieFake, current, detail, opened, paid, shop, stock, sync, webhook};

const REFUND: &str = "commerce_payment_refund";
const REVIEW: &str = "commerce_payment_review";

fn request(fake: &MollieFake, amount: Option<i64>) -> Value {
    let mut input = json!({"payment":fake.attempt(), "request_id":Uuid::new_v4()});
    if let Some(amount) = amount {
        input["amount"] = json!(amount);
    }
    input
}

async fn notify(app: &TestApp, fake: &MollieFake) {
    let response = webhook(app, &fake.attempt(), &fake.id()).await;
    assert_eq!(response.status, 200, "{}", response.text());
}

fn posts(fake: &MollieFake) -> Vec<client::Request> {
    fake.http
        .sent()
        .into_iter()
        .filter(|r| r.method() == Method::POST && r.url().ends_with("/refunds"))
        .collect()
}

fn amounts(payment: &Value) -> Value {
    assert_eq!(payment["amount"], 2490);
    assert_eq!(payment["currency"], "EUR");
    json!([
        payment["refunded"],
        payment["reserved"],
        payment["remaining"]
    ])
}

fn eur(value: &str) -> Value {
    json!({"currency":"EUR", "value":value})
}

#[laravel::test]
async fn ac_pay_12_a_full_refund_only_counts_once_the_provider_confirms_it() {
    let (app, fake) = shop().await;
    let original = paid(&app, &fake).await;
    let input = request(&fake, None);
    let ada = app.as_user("ada");
    let manager = token(&app, "Payment manager", json!(["view", "edit"])).await;
    let requested = app
        .as_principal(manager.clone())
        .dispatch_json(REFUND, input.clone())
        .await
        .expect("full refund");
    assert_eq!(requested["id"], input["request_id"]);
    assert_eq!(requested["amount"], 2490);
    assert_eq!(requested["status"], "requested");
    let audit = ada
        .read_json("audit_list", json!({}))
        .await
        .expect("refund audit");
    assert_eq!(audit["items"][0]["action"], "RefundPayment");
    assert_eq!(
        audit["items"][0]["actor"]["token"],
        json!(manager.actor())["token"]
    );
    assert_eq!(
        audit["items"][0]["actor"]["user"],
        json!(app.id("user.ada"))
    );
    assert!(posts(&fake).is_empty());
    assert_eq!(
        amounts(&detail(&app, &fake.attempt()).await),
        json!([0, 2490, 0])
    );

    sync(&app).await;
    let sent = posts(&fake);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].url(),
        format!("https://api.mollie.com/v2/payments/{}/refunds", fake.id())
    );
    assert_eq!(sent[0].data()["amount"], eur("24.90"));
    assert_eq!(sent[0].data()["metadata"]["refund"], input["request_id"]);
    assert!(sent[0].has_header(
        "Idempotency-Key",
        input["request_id"].as_str().expect("request id")
    ));
    let queued = detail(&app, &fake.attempt()).await;
    assert_eq!(queued["refunds"][0]["status"], "queued");
    assert_eq!(amounts(&queued), json!([0, 2490, 0]));

    fake.update(&fake.id(), |payment| {
        payment["amountRemaining"] = eur("0.00");
        payment["_embedded"]["refunds"][0]["status"] = json!("refunded");
    });
    notify(&app, &fake).await;
    let confirmed = detail(&app, &fake.attempt()).await;
    assert_eq!(amounts(&confirmed), json!([2490, 0, 0]));
    assert_eq!(confirmed["financial_status"], "refunded");
    assert_eq!(confirmed["refunds"][0]["id"], input["request_id"]);
    assert_eq!(confirmed["refunds"][0]["source"], "commerce");
    notify(&app, &fake).await;
    assert_eq!(detail(&app, &fake.attempt()).await, confirmed);
    assert_eq!(rows(&app, "commerce_refunds").await, 1);
    let replay = ada.dispatch_json(REFUND, input).await.expect("same refund");
    assert_eq!(replay["id"], requested["id"]);
    assert_eq!(replay["status"], "refunded");
    sync(&app).await;
    assert_eq!(posts(&fake).len(), 1);
    assert_eq!(stock(&app).await, 2);
    assert_eq!(current(&app, &original).await, original.order);
}

#[laravel::test]
async fn ac_pay_13_a_partial_refund_after_fulfillment_leaves_only_the_remainder() {
    let (app, fake) = shop().await;
    let original = paid(&app, &fake).await;
    let ada = app.as_user("ada");
    ada.dispatch_json(
        "commerce_order_fulfill",
        json!({
            "order":original.order["id"], "base_version":original.order["version"]
        }),
    )
    .await
    .expect("fulfill paid order");
    let fulfilled = current(&app, &original).await;
    assert_eq!(fulfilled["gross"], 2490);
    assert_eq!(fulfilled["status"], "fulfilled");

    fake.refund_status("pending");
    ada.dispatch_json(REFUND, request(&fake, Some(495)))
        .await
        .expect("partial refund");
    sync(&app).await;
    assert_eq!(posts(&fake)[0].data()["amount"], eur("4.95"));
    fake.update(&fake.id(), |payment| {
        payment["amountRemaining"] = eur("19.95");
    });
    notify(&app, &fake).await;
    assert_eq!(
        amounts(&detail(&app, &fake.attempt()).await),
        json!([0, 495, 1995])
    );
    fake.update(&fake.id(), |payment| {
        payment["_embedded"]["refunds"][0]["status"] = json!("refunded");
    });
    notify(&app, &fake).await;
    let partial = detail(&app, &fake.attempt()).await;
    assert_eq!(amounts(&partial), json!([495, 0, 1995]));
    assert_eq!(partial["financial_status"], "partially_refunded");

    fake.refund_status("refunded");
    let rest = ada
        .dispatch_json(REFUND, request(&fake, None))
        .await
        .expect("remaining balance");
    assert_eq!(rest["amount"], 1995);
    sync(&app).await;
    let sent = posts(&fake);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].data()["amount"], eur("19.95"));
    assert_eq!(
        amounts(&detail(&app, &fake.attempt()).await),
        json!([2490, 0, 0])
    );
    assert_eq!(current(&app, &original).await, fulfilled);
    assert_eq!(stock(&app).await, 2);
}

#[laravel::test]
async fn ac_pay_14_only_confirmed_payments_with_a_positive_supported_amount_allow_refunds() {
    let (app, fake) = shop().await;
    opened(&app).await;
    let ada = app.as_user("ada");
    let unpaid = ada
        .dispatch_json(REFUND, request(&fake, None))
        .await
        .expect_err("unpaid");
    assert_eq!(unpaid.kind, ErrorKind::Conflict);

    fake.status(&fake.id(), "paid");
    notify(&app, &fake).await;
    for amount in [0, -1, 2491, i64::MAX] {
        let rejected = ada
            .dispatch_json(REFUND, request(&fake, Some(amount)))
            .await
            .expect_err("invalid amount");
        assert!(matches!(
            rejected.kind,
            ErrorKind::InvalidInput | ErrorKind::Conflict
        ));
    }
    let mut reused = request(&fake, Some(495));
    reused["request_id"] = json!(fake.attempt());
    assert_eq!(
        ada.dispatch_json(REFUND, reused)
            .await
            .expect_err("the payment used this id")
            .kind,
        ErrorKind::Conflict
    );
    let mut foreign = request(&fake, Some(495));
    foreign["currency"] = json!("USD");
    assert_eq!(
        ada.dispatch_json(REFUND, foreign)
            .await
            .expect_err("currency is fixed")
            .kind,
        ErrorKind::InvalidInput
    );
    fake.update(&fake.id(), |payment| {
        payment["amountRemaining"] = eur("4.95");
    });
    notify(&app, &fake).await;
    assert_eq!(
        ada.dispatch_json(REFUND, request(&fake, Some(496)))
            .await
            .expect_err("provider limit")
            .kind,
        ErrorKind::Conflict
    );
    fake.update(&fake.id(), |payment| {
        payment
            .as_object_mut()
            .expect("payment")
            .remove("amountRemaining");
    });
    notify(&app, &fake).await;
    assert_eq!(
        ada.dispatch_json(REFUND, request(&fake, None))
            .await
            .expect_err("refunds unavailable")
            .kind,
        ErrorKind::Conflict
    );
    assert_eq!(rows(&app, "commerce_refunds").await, 0);
    sync(&app).await;
    assert!(posts(&fake).is_empty());
}

#[laravel::test]
async fn a_lower_provider_balance_at_submission_prevents_an_excess_refund() {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    app.as_user("ada")
        .dispatch_json(REFUND, request(&fake, Some(1500)))
        .await
        .expect("reserved");
    fake.update(&fake.id(), |payment| {
        payment["amountRemaining"] = eur("4.95");
    });
    sync(&app).await;
    assert!(posts(&fake).is_empty());
    assert_eq!(
        amounts(&detail(&app, &fake.attempt()).await),
        json!([0, 0, 495])
    );
}

#[laravel::test]
async fn concurrent_refunds_cannot_reserve_the_same_balance() {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    let ada = app.as_user("ada");
    let reserve = || Box::pin(ada.dispatch_json(REFUND, request(&fake, Some(1500))));
    let (first, second) = laravel::task::join!(reserve(), reserve());
    let ((Ok(_), Err(loser)) | (Err(loser), Ok(_))) = (&first, &second) else {
        panic!("expected one reservation and one conflict, got {first:?} {second:?}");
    };
    assert_eq!(loser.kind, ErrorKind::Conflict);
    assert_eq!(
        amounts(&detail(&app, &fake.attempt()).await),
        json!([0, 1500, 990])
    );
    assert_eq!(rows(&app, "commerce_refunds").await, 1);
}

#[laravel::test]
async fn a_failed_balance_check_preserves_the_unsent_request_for_recovery() {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    let input = request(&fake, Some(495));
    let ada = app.as_user("ada");
    ada.dispatch_json(REFUND, input.clone())
        .await
        .expect("reserve");
    fake.fail_get(json!({"detail":"service unavailable"}));
    sync(&app).await;
    assert!(posts(&fake).is_empty());
    assert_eq!(
        ada.dispatch_json(REFUND, input.clone())
            .await
            .expect("reserved")["status"],
        "requested"
    );
    assert_eq!(
        amounts(&detail(&app, &fake.attempt()).await),
        json!([0, 495, 1995])
    );

    app.clock().advance(Duration::from_mins(2));
    sync(&app).await;
    sync(&app).await;
    let sent = posts(&fake);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].data()["metadata"]["refund"], input["request_id"]);
}

#[laravel::test]
async fn ac_pay_15_a_timeout_is_reconciled_by_reference_and_never_resubmitted() {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    let ada = app.as_user("ada");
    let input = request(&fake, Some(495));
    fake.fail_refund();
    ada.dispatch_json(REFUND, input.clone())
        .await
        .expect("reserved");
    sync(&app).await;
    assert_eq!(posts(&fake).len(), 1);
    let mut remote = Value::Null;
    fake.update(&fake.id(), |payment| {
        remote = std::mem::replace(&mut payment["_embedded"]["refunds"], json!([]));
    });
    let replay = ada
        .dispatch_json(REFUND, input.clone())
        .await
        .expect("recover uncertain refund");
    assert_eq!(replay["status"], "uncertain");
    assert_eq!(
        detail(&app, &fake.attempt()).await["attention"],
        "refund_uncertain"
    );
    let mut changed = input.clone();
    changed["amount"] = json!(496);
    assert_eq!(
        ada.dispatch_json(REFUND, changed)
            .await
            .expect_err("request terms changed")
            .kind,
        ErrorKind::Conflict
    );
    let mut full = request(&fake, None);
    full["request_id"] = input["request_id"].clone();
    assert_eq!(
        ada.dispatch_json(REFUND, full)
            .await
            .expect_err("different request")
            .kind,
        ErrorKind::Conflict
    );
    app.clock().advance(Duration::from_hours(2));
    sync(&app).await;
    assert_eq!(
        amounts(&detail(&app, &fake.attempt()).await),
        json!([0, 495, 1995])
    );
    assert_eq!(posts(&fake).len(), 1);

    remote[0]["status"] = json!("refunded");
    fake.update(&fake.id(), |payment| {
        payment["_embedded"]["refunds"] = remote;
        payment["amountRemaining"] = eur("19.95");
    });
    app.clock().advance(Duration::from_hours(1));
    sync(&app).await;
    let payment = detail(&app, &fake.attempt()).await;
    assert_eq!(amounts(&payment), json!([495, 0, 1995]));
    assert_eq!(payment["refunds"][0]["id"], input["request_id"]);
    assert!(payment["attention"].is_null());
    assert_eq!(rows(&app, "commerce_refunds").await, 1);
    assert_eq!(posts(&fake).len(), 1);
}

#[laravel::test]
async fn reviewing_a_chargeback_cannot_hide_a_missing_refund_result() {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    let ada = app.as_user("ada");
    fake.fail_refund();
    ada.dispatch_json(REFUND, request(&fake, Some(495)))
        .await
        .expect("reserve");
    sync(&app).await;
    fake.update(&fake.id(), |payment| {
        payment["_embedded"]["refunds"] = json!([]);
        payment["amountChargedBack"] = eur("3.00");
    });
    notify(&app, &fake).await;
    let chargeback = detail(&app, &fake.attempt()).await;
    assert_eq!(chargeback["attention"], "chargeback");
    let reviewed = ada
        .dispatch_json(
            REVIEW,
            json!({
                "payment":fake.attempt(), "base_version":chargeback["version"]
            }),
        )
        .await
        .expect("acknowledge chargeback");
    assert_eq!(reviewed["attention"], "refund_uncertain");
    assert_eq!(amounts(&reviewed), json!([0, 495, 1695]));
    assert_eq!(posts(&fake).len(), 1);
}

#[laravel::test]
async fn a_refund_seen_before_its_reference_keeps_one_identity_and_the_latest_status() {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    let input = request(&fake, Some(495));
    fake.fail_refund();
    app.as_user("ada")
        .dispatch_json(REFUND, input.clone())
        .await
        .expect("reserve");
    sync(&app).await;
    fake.update(&fake.id(), |payment| {
        let refund = &mut payment["_embedded"]["refunds"][0];
        refund["metadata"] = Value::Null;
        refund["status"] = json!("refunded");
        payment["amountRemaining"] = eur("19.95");
    });
    notify(&app, &fake).await;
    fake.update(&fake.id(), |payment| {
        let refund = &mut payment["_embedded"]["refunds"][0];
        refund["metadata"] = json!({"refund":input["request_id"]});
        refund["status"] = json!("queued");
    });
    notify(&app, &fake).await;
    let payment = detail(&app, &fake.attempt()).await;
    assert_eq!(amounts(&payment), json!([495, 0, 1995]));
    assert_eq!(payment["refunds"][0]["id"], input["request_id"]);
    assert_eq!(payment["refunds"][0]["source"], "commerce");
    assert_eq!(rows(&app, "commerce_refunds").await, 1);
    assert_eq!(posts(&fake).len(), 1);
}

#[laravel::test]
async fn ac_pay_16_polling_keeps_processing_funds_reserved_and_releases_terminal_failures_once() {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    for (index, status) in ["failed", "canceled"].into_iter().enumerate() {
        let input = request(&fake, Some(495));
        let ada = app.as_user("ada");
        ada.dispatch_json(REFUND, input.clone())
            .await
            .expect("reserve");
        sync(&app).await;
        fake.update(&fake.id(), |payment| {
            payment["_embedded"]["refunds"][index]["status"] = json!("processing");
            payment["amountRemaining"] = eur("19.95");
        });
        app.clock().advance(Duration::from_hours(1));
        sync(&app).await;
        assert_eq!(
            amounts(&detail(&app, &fake.attempt()).await),
            json!([0, 495, 1995])
        );
        assert_eq!(
            ada.dispatch_json(REFUND, input.clone())
                .await
                .expect("current status")["status"],
            "processing"
        );
        fake.update(&fake.id(), |payment| {
            payment["_embedded"]["refunds"][index]["status"] = json!(status);
            payment["amountRemaining"] = eur("24.90");
        });
        app.clock().advance(Duration::from_hours(1));
        sync(&app).await;
        assert_eq!(
            ada.dispatch_json(REFUND, input)
                .await
                .expect("current status")["status"],
            status
        );
        assert_eq!(
            amounts(&detail(&app, &fake.attempt()).await),
            json!([0, 0, 2490])
        );
        notify(&app, &fake).await;
        assert_eq!(
            amounts(&detail(&app, &fake.attempt()).await),
            json!([0, 0, 2490])
        );
        assert_eq!(posts(&fake).len(), index + 1);
    }
}

#[laravel::test]
async fn ac_pay_28_dashboard_refunds_and_reviewed_chargebacks_leave_fulfillment_and_stock_intact() {
    let (app, fake) = shop().await;
    let original = paid(&app, &fake).await;
    let ada = app.as_user("ada");
    ada.dispatch_json(
        "commerce_order_fulfill",
        json!({
            "order":original.order["id"], "base_version":original.order["version"]
        }),
    )
    .await
    .expect("fulfill");
    let fulfilled = current(&app, &original).await;
    fake.update(&fake.id(), |payment| {
        payment["amountRemaining"] = eur("19.95");
        payment["_embedded"]["refunds"] = json!([{
            "resource":"refund", "id":"re_1234567890", "paymentId":payment["id"],
            "amount":eur("4.95"), "status":"refunded", "metadata":null
        }]);
    });
    notify(&app, &fake).await;
    notify(&app, &fake).await;
    let payment = detail(&app, &fake.attempt()).await;
    assert_eq!(amounts(&payment), json!([495, 0, 1995]));
    assert_eq!(payment["refunds"][0]["source"], "dashboard");
    assert_eq!(rows(&app, "commerce_refunds").await, 1);

    fake.update(&fake.id(), |payment| {
        payment["amountChargedBack"] = eur("3.00");
    });
    notify(&app, &fake).await;
    let chargeback = detail(&app, &fake.attempt()).await;
    assert_eq!(chargeback["charged_back"], 300);
    assert_eq!(amounts(&chargeback), json!([495, 0, 1695]));
    assert_eq!(chargeback["financial_status"], "charged_back");
    assert_eq!(chargeback["attention"], "chargeback");
    let review = |row: &Value| json!({"payment":fake.attempt(), "base_version":row["version"]});
    let reader = token(&app, "Payment reader", json!(["view"])).await;
    let calls = fake.http.sent().len();
    assert_eq!(
        app.as_principal(reader)
            .dispatch_json(REVIEW, review(&chargeback))
            .await
            .expect_err("read only")
            .kind,
        ErrorKind::PermissionDenied
    );
    assert_eq!(
        ada.dispatch_json(REVIEW, review(&payment))
            .await
            .expect_err("stale")
            .kind,
        ErrorKind::StaleVersion
    );
    ada.dispatch_json(REVIEW, review(&chargeback))
        .await
        .expect("review");
    let reviewed = detail(&app, &fake.attempt()).await;
    assert!(reviewed["attention"].is_null());
    assert_eq!(
        reviewed["reviewed_by"],
        json!({"kind":"user", "id":app.id("user.ada")})
    );
    assert_eq!(
        reviewed["reviewed_at"],
        crate::ops::time::wire(app.clock().now())
    );
    assert_eq!(reviewed["charged_back"], 300);
    assert_eq!(
        ada.dispatch_json(REVIEW, review(&chargeback))
            .await
            .expect_err("already reviewed")
            .kind,
        ErrorKind::StaleVersion
    );
    assert_eq!(fake.http.sent().len(), calls);
    notify(&app, &fake).await;
    assert_eq!(detail(&app, &fake.attempt()).await, reviewed);
    fake.update(&fake.id(), |payment| {
        payment["amountChargedBack"] = eur("4.95");
    });
    notify(&app, &fake).await;
    assert_eq!(
        ada.dispatch_json(REVIEW, review(&reviewed))
            .await
            .expect_err("the chargeback changed")
            .kind,
        ErrorKind::StaleVersion
    );
    let next = detail(&app, &fake.attempt()).await;
    assert_eq!(next["charged_back"], 495);
    assert_eq!(next["attention"], "chargeback");
    assert!(posts(&fake).is_empty());
    assert_eq!(current(&app, &original).await, fulfilled);
    assert_eq!(stock(&app).await, 2);
}

async fn latest_audit(app: &TestApp) -> u64 {
    app.as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("audit")["items"][0]["seq"]
        .as_u64()
        .expect("audit sequence")
}

#[laravel::test]
async fn a_late_definitive_rejection_releases_an_uncertain_refund_only_once() {
    use crate::payments::refunds::RecordRefund;
    use crate::payments::{ProviderError, dispatch};

    for confirmed in [false, true] {
        let (app, fake) = shop().await;
        paid(&app, &fake).await;
        let input = request(&fake, Some(495));
        let payment = Uuid::parse_str(&fake.attempt()).unwrap();
        let refund = serde_json::from_value(input["request_id"].clone()).unwrap();
        fake.refund_status("refunded");
        fake.fail_refund();
        app.as_user("ada")
            .dispatch_json(REFUND, input)
            .await
            .expect("reserve");
        sync(&app).await;
        let pending = detail(&app, &fake.attempt()).await;
        assert_eq!(pending["refunds"][0]["status"], "uncertain");
        assert_eq!(amounts(&pending), json!([0, 495, 1995]));

        if confirmed {
            notify(&app, &fake).await;
        } else {
            fake.update(&fake.id(), |payment| {
                payment["_embedded"]["refunds"] = json!([]);
            });
        }
        let reject = async || {
            app.scope(async || {
                dispatch(RecordRefund::submitted(
                    payment,
                    refund,
                    Err(ProviderError::Rejected),
                ))
                .await
            })
            .await
            .expect("definitive rejection");
        };
        let prior_audit = latest_audit(&app).await;
        let prior_events = app.events().len();
        reject().await;
        let resolved = detail(&app, &fake.attempt()).await;
        assert!(resolved["attention"].is_null());
        if confirmed {
            assert_eq!(resolved["refunds"][0]["status"], "refunded");
            assert_eq!(amounts(&resolved), json!([495, 0, 1995]));
        } else {
            assert_eq!(resolved["refunds"][0]["status"], "failed");
            assert_eq!(amounts(&resolved), json!([0, 0, 2490]));
        }

        let audit = latest_audit(&app).await;
        let events = app.events().len();
        assert_eq!(audit, prior_audit + u64::from(!confirmed));
        assert_eq!(events, prior_events + usize::from(!confirmed));
        reject().await;
        app.clock().advance(Duration::from_mins(2));
        sync(&app).await;
        assert_eq!(detail(&app, &fake.attempt()).await, resolved);
        assert_eq!(latest_audit(&app).await, audit);
        assert_eq!(app.events().len(), events);
        assert_eq!(posts(&fake).len(), 1);
    }
}

#[laravel::test]
async fn unchanged_refund_polls_keep_the_audit_events_versions_and_schedule_intact() {
    for status in ["queued", "pending", "processing", "uncertain"] {
        let (app, fake) = shop().await;
        paid(&app, &fake).await;
        if status == "uncertain" {
            fake.fail_refund();
        } else {
            fake.refund_status(status);
        }
        app.as_user("ada")
            .dispatch_json(REFUND, request(&fake, Some(495)))
            .await
            .expect("reserve");
        sync(&app).await;
        fake.update(&fake.id(), |payment| {
            if status == "uncertain" {
                payment["_embedded"]["refunds"] = json!([]);
            } else {
                payment["amountRemaining"] = eur("19.95");
            }
        });
        let before = detail(&app, &fake.attempt()).await;
        assert_eq!(before["refunds"][0]["status"], status);
        let audit = latest_audit(&app).await;
        let events = app.events().len();
        let payment = Uuid::parse_str(&fake.attempt()).unwrap();
        let history = async || {
            app.scope(async || crate::payments::refunds::history(payment).await)
                .await
                .expect("refund rows")
        };
        let saved = json!(history().await);
        for _ in 0..2 {
            app.clock().advance(Duration::from_mins(1));
            let requests = fake.http.sent().len();
            sync(&app).await;
            assert_eq!(fake.http.sent().len(), requests + 1, "{status}");
            assert_eq!(posts(&fake).len(), 1);
            assert_eq!(latest_audit(&app).await, audit, "{status}");
            assert_eq!(app.events().len(), events, "{status}");
            assert_eq!(detail(&app, &fake.attempt()).await, before, "{status}");
            assert_eq!(json!(history().await), saved, "{status}");
        }
    }
}

#[laravel::test]
async fn a_full_batch_of_unchanged_refunds_cannot_starve_a_new_reservation() {
    progress_after_full_batch(Duration::from_mins(1)).await;
}

#[laravel::test]
async fn refund_progress_does_not_depend_on_even_or_odd_scheduler_minutes() {
    // A slow first batch can prevent the next scheduler tick from running.
    progress_after_full_batch(Duration::from_mins(2)).await;
}

async fn progress_after_full_batch(interval: Duration) {
    let (app, fake) = shop().await;
    paid(&app, &fake).await;
    fake.update(&fake.id(), |payment| {
        let queued: Vec<_> = (1..=50)
            .map(|id| {
                json!({
                    "resource":"refund", "id":format!("re_9{id:09}"), "paymentId":payment["id"],
                    "amount":eur("0.01"), "status":"queued", "metadata":null
                })
            })
            .collect();
        payment["_embedded"]["refunds"] = json!(queued);
        payment["amountRemaining"] = eur("24.40");
    });
    notify(&app, &fake).await;
    app.clock().advance(Duration::from_mins(2));
    let input = request(&fake, Some(495));
    app.as_user("ada")
        .dispatch_json(REFUND, input.clone())
        .await
        .expect("reserve");
    for _ in 0..2 {
        let before = fake.http.sent().len();
        sync(&app).await;
        if !posts(&fake).is_empty() {
            break;
        }
        // One authenticated lookup covers all pending refunds for this payment.
        assert_eq!(fake.http.sent().len(), before + 1);
        app.clock().advance(interval);
    }
    let sent = posts(&fake);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].data()["metadata"]["refund"], input["request_id"]);
}
