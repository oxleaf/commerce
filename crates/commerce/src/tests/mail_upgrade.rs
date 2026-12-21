//! An alpha.5 worker could queue both automatic messages independently.

use std::time::Duration;

use laravel::queue;
use laravel::str::Uuid;
use laravel::testing::RunsJobs;
use oxleaf::testing::TestApp;

use super::mail::{deliveries, shop};
use super::mail_delivery::recover;
use super::payment::paid;
use crate::models::OrderMail;
use crate::order_mail::delivery::SendOrderMail;

async fn old_receipt(app: &TestApp, order: Uuid, status: &str) {
    app.scope(async || {
        let mut receipt = OrderMail::query()
            .filter(OrderMail::order_id.eq(order) & OrderMail::kind.eq("paid"))
            .first()
            .await
            .unwrap()
            .unwrap();
        let now = oxleaf::clock::now();
        let next = match status {
            "pending" => Some(now),
            "sending" => Some(now.checked_add(Duration::from_secs(90)).unwrap()),
            "sent" => None,
            _ => panic!("unexpected receipt fixture"),
        };
        receipt
            .update()
            .status(status)
            .reason(None::<String>)
            .attempts(i64::from(status != "pending"))
            .next_attempt_at(next)
            .completed_at((status == "sent").then_some(now))
            .await
            .unwrap();
    })
    .await;
}

#[laravel::test]
async fn two_due_jobs_from_before_the_upgrade_send_one_confirmation_in_either_order() {
    for first in ["placed", "paid", "concurrent"] {
        let (app, mollie) = shop().await;
        let queue = app.scope(async || queue::fake()).await;
        let buyer = paid(&app, &mollie).await;
        let id = Uuid::parse_str(buyer.order["id"].as_str().unwrap()).unwrap();
        let history = deliveries(&app, &buyer).await;
        let delivery = |kind: &str| {
            let row = history.iter().find(|row| row["kind"] == kind).unwrap();
            Uuid::parse_str(row["id"].as_str().unwrap()).unwrap()
        };
        old_receipt(&app, id, "pending").await;
        if first == "concurrent" {
            let worker = async |kind| {
                app.app()
                    .job(SendOrderMail {
                        delivery: delivery(kind),
                    })
                    .await
            };
            let (overview, receipt) = laravel::task::join!(worker("placed"), worker("paid"));
            overview.assert_succeeded();
            receipt.assert_succeeded();
        } else {
            app.app()
                .job(SendOrderMail {
                    delivery: delivery(first),
                })
                .await
                .assert_succeeded();
        }
        for kind in ["placed", "paid"] {
            app.app()
                .job(SendOrderMail {
                    delivery: delivery(kind),
                })
                .await
                .assert_succeeded();
        }
        drop(queue);
        let due = app
            .scope(async || {
                OrderMail::query()
                    .filter(OrderMail::order_id.eq(id) & OrderMail::next_attempt_at.is_not_null())
                    .count()
                    .await
                    .unwrap()
            })
            .await;
        assert_eq!(due, 0, "{first} job ran first");
        recover(&app).await;
        let messages = app.mailbox();
        assert_eq!(messages.len(), 1, "{first} job ran first");
        assert!(messages[0].text.contains("Paid"));
        assert!(messages[0].text.contains("HO-RED"));
        assert!(!messages[0].text.contains("Continue payment"));
    }
}

#[laravel::test]
async fn an_interrupted_legacy_receipt_cannot_discard_the_unsent_overview() {
    let (app, mollie) = shop().await;
    let queue = app.scope(async || queue::fake()).await;
    let buyer = paid(&app, &mollie).await;
    let id = Uuid::parse_str(buyer.order["id"].as_str().unwrap()).unwrap();
    old_receipt(&app, id, "sending").await;
    drop(queue);
    recover(&app).await;
    app.clock().advance(Duration::from_secs(89));
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    app.clock().advance(Duration::from_secs(1));
    recover(&app).await;
    recover(&app).await;
    let messages = app.mailbox();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].text.contains("HO-RED"));
    assert!(messages[0].text.contains("Paid"));
    let history = deliveries(&app, &buyer).await;
    let receipt = history.iter().find(|row| row["kind"] == "paid").unwrap();
    assert_eq!(receipt["status"], "skipped");
    assert_eq!(receipt["reason"], "combined");
}

#[laravel::test]
async fn a_queued_overview_never_repeats_a_receipt_already_sent_before_the_upgrade() {
    let (app, mollie) = shop().await;
    let queue = app.scope(async || queue::fake()).await;
    let buyer = paid(&app, &mollie).await;
    let id = Uuid::parse_str(buyer.order["id"].as_str().unwrap()).unwrap();
    drop(queue);
    old_receipt(&app, id, "sent").await;
    recover(&app).await;
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    let rows = deliveries(&app, &buyer).await;
    let overview = rows.iter().find(|row| row["kind"] == "placed").unwrap();
    assert_eq!(overview["status"], "skipped");
    assert_eq!(overview["reason"], "outdated");
    assert_eq!(overview["attempts"], 0);
}
