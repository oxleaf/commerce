//! Customer order emails through the storefront, simulated provider and in-process mailers.

use std::time::Duration;

use laravel::mail::{self, Email, Message};
use laravel::str::Uuid;
use oxleaf::site::SiteRegistry;
use oxleaf::testing::{HtmlPage, TestApp};
use serde_json::json;

use super::ac_cart::rows;
use super::ac_orders::{EN, NL, add, confirmation, follow, input, ok, place, review, set_price};
use super::mail::{custom, deliveries, fail_payment, shop};
use super::mail_delivery::recover;
use super::payment::{
    Guest, MollieFake, current, detail, guest, guest_with, opened, paid, start, sync, webhook,
};
use crate::order_mail::MailKind;

#[laravel::test]
async fn ac_mail_23_immediate_payment_sends_one_complete_paid_overview() {
    let (app, mollie) = shop().await;
    let mail = app.scope(async || mail::fake()).await;
    let buyer = guest(&app, NL).await;
    ok(&start(&app, &buyer.link, json!({})).await);
    mail.assert_nothing_sent();
    notify(&app, &mollie, "paid").await;
    let messages = mail.sent::<Message>();
    assert_eq!(messages.len(), 1);
    let overview = &messages[0];
    assert_eq!(overview.subject(), format!("Bestelling {}", number(&buyer)));
    assert_message(&app, &buyer, overview).await;
    for body in bodies(overview) {
        for expected in [
            "Betaald",
            "1 × Trui",
            "HO-RED",
            "EUR 19,95",
            "PostNL",
            "EUR 4,95",
            "EUR 4,32",
            "EUR 24,90",
            "Bekijk bestelling",
        ] {
            assert!(body.contains(expected), "missing {expected}");
        }
        assert!(!body.contains("Verder met betalen"));
        assert!(!body.contains("Wacht op betaling"));
    }
    notify(&app, &mollie, "paid").await;
    app.clock().advance(Duration::from_secs(120));
    recover(&app).await;
    mail.assert_sent_times::<Message>(1);
}

#[laravel::test]
async fn ac_mail_24_an_abandoned_checkout_never_releases_an_overview() {
    let (app, _fake) = shop().await;
    let buyer = guest(&app, EN).await;
    assert_eq!(app.mailbox().len(), 0);
    for seconds in [119, 1, 3600, 86400] {
        app.clock().advance(Duration::from_secs(seconds));
        sync(&app).await;
        recover(&app).await;
        assert_eq!(app.mailbox().len(), 0);
        assert_eq!(deliveries(&app, &buyer).await[0]["attempts"], 0);
    }
    assert_eq!(current(&app, &buyer).await["status"], "expired");
    assert_eq!(deliveries(&app, &buyer).await[0]["status"], "skipped");
}

#[laravel::test]
async fn ac_mail_25_failure_releases_one_overview_and_retry_sends_only_a_receipt() {
    let (app, mollie) = shop().await;
    let buyer = opened(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    notify(&app, &mollie, "failed").await;
    let sent = app.mailbox();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].text.contains("Continue payment"));
    assert!(sent[0].text.contains("HO-RED"));
    notify(&app, &mollie, "failed").await;
    ok(&start(&app, &buyer.link, json!({})).await);
    notify(&app, &mollie, "paid").await;
    app.clock().advance(Duration::from_secs(120));
    recover(&app).await;
    let after = app.mailbox();
    assert_eq!(after.len(), 2);
    assert_eq!(after[0], sent[0]);
    assert_eq!(
        after[1].subject,
        format!("Payment received for order {}", number(&buyer))
    );
    assert!(!after[1].text.contains("HO-RED"));
}

#[laravel::test]
async fn ac_mail_26_ended_attempts_only_release_an_overview_for_a_payable_order() {
    let (app, mollie) = shop().await;
    for (index, status) in ["failed", "canceled", "expired"].into_iter().enumerate() {
        let buyer = opened(&app).await;
        assert_eq!(app.mailbox().len(), index);
        notify(&app, &mollie, status).await;
        assert_eq!(app.mailbox().len(), index + 1);
        let message = &app.mailbox()[index];
        assert!(message.text.contains("Continue payment"));
        assert!(message.text.contains(number(&buyer)));
        ok(&start(&app, &buyer.link, json!({})).await);
        notify(&app, &mollie, status).await;
        recover(&app).await;
        assert_eq!(app.mailbox().len(), index + 1);
    }

    let closed = opened(&app).await;
    transition(&app, &closed, "commerce_order_cancel").await;
    sync(&app).await;
    assert_eq!(current(&app, &closed).await["status"], "cancelled");
    let late = opened(&app).await;
    app.clock().advance(Duration::from_hours(24));
    notify(&app, &mollie, "expired").await;
    sync(&app).await;
    recover(&app).await;
    assert_eq!(current(&app, &late).await["status"], "expired");
    assert_eq!(app.mailbox().len(), 3);
}

#[laravel::test]
async fn ac_mail_27_nonterminal_attempts_wait_for_the_verified_outcome() {
    let (app, mollie) = shop().await;
    let buyer = opened(&app).await;
    for status in ["open", "pending", "authorized"] {
        notify(&app, &mollie, status).await;
        app.clock().advance(Duration::from_mins(5));
        recover(&app).await;
        assert_eq!(app.mailbox().len(), 0);
        assert_eq!(deliveries(&app, &buyer).await[0]["attempts"], 0);
    }
    notify(&app, &mollie, "paid").await;
    assert_eq!(app.mailbox().len(), 1);
    assert!(app.mailbox()[0].text.contains("Paid"));
}

#[laravel::test]
async fn rejection_on_creation_releases_the_overview_without_a_webhook() {
    use laravel::http::client;
    let (app, mollie) = shop().await;
    let buyer = guest(&app, EN).await;
    drop(mollie);
    let rejected = app
        .scope(async || {
            client::fake()
                .with(
                    "api.mollie.com/v2/methods*",
                    json!({"_embedded":{"methods":[{"id":"ideal"}]}}),
                )
                .with("api.mollie.com/v2/payments", 422)
                .prevent_stray_requests()
        })
        .await;
    assert_eq!(
        ok(&start(&app, &buyer.link, json!({})).await)["status"],
        "failed"
    );
    rejected.assert_sent_count(2);
    let sent = app.mailbox();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].text.contains("Continue payment"));
    assert!(sent[0].text.contains(number(&buyer)));
}

#[laravel::test]
async fn uncertain_creation_and_an_unverified_paid_response_both_stay_silent() {
    let (app, mollie) = shop().await;
    let buyer = guest(&app, EN).await;
    mollie.fail_create();
    assert_eq!(
        ok(&start(&app, &buyer.link, json!({})).await)["status"],
        "uncertain"
    );
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    mollie.status(&mollie.id(), "paid");
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    assert_eq!(
        detail(&app, &mollie.attempt()).await["attention"],
        "awaiting_webhook"
    );
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    notify(&app, &mollie, "paid").await;
    let mails = app.mailbox();
    assert_eq!(mails.len(), 1);
    assert!(mails[0].text.contains("Paid"));
    assert!(mails[0].text.contains("HO-RED"));
}

#[laravel::test]
async fn ac_mail_28_a_late_job_waits_for_a_new_attempt_and_combines_the_payment() {
    let (app, mollie) = shop().await;
    let queue = app.scope(async || laravel::queue::fake()).await;
    let buyer = opened(&app).await;
    notify(&app, &mollie, "failed").await;
    ok(&start(&app, &buyer.link, json!({})).await);
    drop(queue);
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    notify(&app, &mollie, "paid").await;
    recover(&app).await;
    let sent = app.mailbox();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].text.contains("HO-RED"));
    assert!(sent[0].text.contains("Paid"));
    assert!(!sent[0].text.contains("Continue payment"));
}

#[laravel::test]
async fn disabling_both_messages_leaves_no_automatic_delivery() {
    let (app, mollie) = custom(|c| {
        c.order_mail_enabled(EN, MailKind::Placed, false)
            .order_mail_enabled(EN, MailKind::Paid, false);
    })
    .await;
    let buyer = paid(&app, &mollie).await;
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    let rows = deliveries(&app, &buyer).await;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|row| row["status"] == "skipped" && row["reason"] == "disabled")
    );
}

#[laravel::test]
async fn ac_mail_01_an_unsuccessful_attempt_sends_one_overview_to_the_original_buyer() {
    let (app, mollie) = shop().await;
    let mail = app.scope(async || mail::fake()).await;
    let mut details = input();
    details["email"] = json!("buyer@example.test");
    let buyer = guest_with(&app, NL, details).await;
    assert_eq!(buyer.order["email"], "buyer@example.test");
    assert_eq!(buyer.order["status"], "awaiting_payment");
    mail.assert_nothing_sent();
    fail_payment(&app, &mollie, &buyer).await;
    let sent = mail.sent::<Message>();
    assert_eq!(sent.len(), 1);
    let overview = &sent[0];
    assert_eq!(overview.subject(), format!("Bestelling {}", number(&buyer)));
    assert_message(&app, &buyer, overview).await;
    for body in bodies(overview) {
        for expected in [
            "1 ×",
            "Trui",
            "HO-RED",
            "EUR 19,95",
            "PostNL",
            "EUR 4,95",
            "Inclusief btw",
            "EUR 4,32",
            "Totaal",
            "EUR 24,90",
            "Verder met betalen",
        ] {
            assert!(body.contains(expected), "missing {expected}");
        }
    }
    let history = deliveries(&app, &buyer).await;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["kind"], "placed");
    assert_eq!(history[0]["status"], "sent");
}

#[laravel::test]
async fn ac_mail_02_verified_payment_after_an_overview_sends_only_a_short_receipt() {
    let (app, mollie) = shop().await;
    let mail = app.scope(async || mail::fake()).await;
    let buyer = opened(&app).await;
    notify(&app, &mollie, "failed").await;
    mail.assert_sent_times::<Message>(1);
    ok(&start(&app, &buyer.link, json!({})).await);
    notify(&app, &mollie, "paid").await;
    assert_eq!(current(&app, &buyer).await["status"], "paid");
    let sent = mail.sent::<Message>();
    assert_eq!(sent.len(), 2);
    let receipt = &sent[1];
    assert_eq!(
        receipt.subject(),
        format!("Payment received for order {}", number(&buyer))
    );
    assert_message(&app, &buyer, receipt).await;
    for body in bodies(receipt) {
        assert!(body.contains("EUR 24.90"));
        for private in [
            "Hoodie",
            "HO-RED",
            "PostNL",
            "Continue payment",
            "mollie",
            &mollie.id(),
            &mollie.attempt(),
        ] {
            assert!(!body.contains(private), "unexpected receipt detail");
        }
    }
}

fn number(buyer: &Guest) -> &str {
    buyer.order["number"].as_str().unwrap()
}

fn bodies(email: &Email) -> [&str; 2] {
    [
        email.text().expect("plain text"),
        email.html().expect("HTML"),
    ]
}

async fn assert_message(app: &TestApp, buyer: &Guest, email: &Email) {
    assert_eq!(email.to().len(), 1);
    assert_eq!(email.to()[0].email(), buyer.order["email"]);
    assert!(email.cc().is_empty() && email.bcc().is_empty());
    let [text, html] = bodies(email);
    let sites = app.resolve::<SiteRegistry>();
    let handle = buyer.order["site"].as_str().unwrap();
    let site = sites.site(handle).unwrap();
    let prefix = format!("{}/commerce/{handle}/order-status?access=", site.origin());
    let document = HtmlPage::parse(html);
    let links = document.all("a");
    assert_eq!(links.len(), 1);
    let link = links[0].attr("href").expect("status link");
    assert!(link.starts_with(&prefix));
    assert!(text.contains(link));
    assert!(html.contains(number(buyer)) && text.contains(number(buyer)));
    let page = app
        .request("GET", link.strip_prefix(site.origin()).unwrap())
        .host(site.host_key())
        .header("accept", "text/html")
        .send()
        .await;
    assert_eq!(page.status, 200);
    assert!(page.text().contains(number(buyer)));
}

async fn notify(app: &TestApp, mollie: &MollieFake, status: &str) {
    mollie.status(&mollie.id(), status);
    assert_eq!(
        webhook(app, &mollie.attempt(), &mollie.id()).await.status,
        200
    );
}

#[laravel::test]
async fn ac_mail_03_replays_retries_and_refunds_never_duplicate_order_mail() {
    let (app, mollie) = shop().await;
    let cookie = add(&app, EN, 1).await;
    let checked = ok(&review(&app, EN, &cookie, input()).await);
    let submit = || Box::pin(place(&app, EN, &cookie, confirmation(&checked)));
    let order = ok(&submit().await);
    assert_eq!(ok(&submit().await), order);
    let link = order["link"].as_str().unwrap();
    ok(&start(&app, link, json!({})).await);
    let (attempt, id) = (mollie.attempt(), mollie.id());
    assert_eq!(ok(&follow(&app, link).await)["status"], "awaiting_payment");
    notify(&app, &mollie, "failed").await;
    assert_eq!(detail(&app, &attempt).await["status"], "failed");
    assert_eq!(app.mailbox().len(), 1);

    ok(&start(&app, link, json!({})).await);
    assert_ne!(mollie.attempt(), attempt);
    notify(&app, &mollie, "paid").await;
    let original = app.mailbox();
    assert_eq!(original.len(), 2);
    assert_eq!(original[0].subject, "Order ORD-2612001");
    assert_eq!(
        original[1].subject,
        "Payment received for order ORD-2612001"
    );
    notify(&app, &mollie, "paid").await;
    assert_eq!(ok(&follow(&app, link).await)["status"], "paid");
    mollie.refund_status("refunded");
    app.as_user("ada")
        .dispatch_json(
            "commerce_payment_refund",
            json!({"payment":mollie.attempt(),"request_id":Uuid::new_v4()}),
        )
        .await
        .expect("refund the successful attempt");
    sync(&app).await;
    assert_eq!(detail(&app, &mollie.attempt()).await["refunded"], 2490);

    mollie.status(&id, "paid");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    assert_eq!(
        detail(&app, &attempt).await["attention"],
        "duplicate_payment"
    );
    assert_eq!(app.mailbox(), original);
    assert_eq!(rows(&app, "commerce_order_mails").await, 2);
}

#[laravel::test]
async fn a_late_receipt_on_a_closed_order_sends_no_paid_mail() {
    let (app, mollie) = shop().await;
    for status in ["cancelled", "expired"] {
        let buyer = opened(&app).await;
        notify(&app, &mollie, "failed").await;
        if status == "cancelled" {
            transition(&app, &buyer, "commerce_order_cancel").await;
        } else {
            app.clock().advance(Duration::from_hours(24));
            sync(&app).await;
        }
        assert_eq!(current(&app, &buyer).await["status"], status);
        let before = app.mailbox();
        notify(&app, &mollie, "paid").await;
        assert_eq!(
            detail(&app, &mollie.attempt()).await["attention"],
            "late_payment"
        );
        assert_eq!(app.mailbox(), before);
        assert_eq!(deliveries(&app, &buyer).await.len(), 1);
    }
}

async fn transition(app: &TestApp, buyer: &Guest, action: &str) {
    app.as_user("ada")
        .dispatch_json(
            action,
            json!({"order":buyer.order["id"], "base_version":buyer.order["version"]}),
        )
        .await
        .expect("order transition");
}

#[laravel::test]
async fn ac_mail_04_free_pickup_needs_no_payment_but_shipping_alone_does() {
    let (app, mollie) = shop().await;
    let mail = app.scope(async || mail::fake()).await;
    set_price(&app, 0).await;
    let mut pickup = input();
    pickup["shipping_method"] = json!("pickup");
    let free = guest_with(&app, EN, pickup).await;
    assert_eq!(free.order["gross"], 0);
    assert_eq!(free.order["no_payment_required"], true);
    mollie.http.assert_nothing_sent();
    let sent = mail.sent::<Message>();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].subject(), format!("Order {}", number(&free)));
    for body in bodies(&sent[0]) {
        assert!(body.contains("No payment required") && body.contains("EUR 0.00"));
        assert!(!body.contains("Continue payment") && !body.contains("/orders/"));
    }
    assert_eq!(deliveries(&app, &free).await.len(), 1);

    let shipping = opened(&app).await;
    assert_eq!(shipping.order["gross"], 495);
    assert_eq!(shipping.order["status"], "awaiting_payment");
    mail.assert_sent_times::<Message>(1);
    notify(&app, &mollie, "paid").await;
    let sent = mail.sent::<Message>();
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[1].subject(), format!("Order {}", number(&shipping)));
    for body in bodies(&sent[1]) {
        assert!(body.contains("Paid") && body.contains("EUR 4.95"));
        assert!(!body.contains("Continue payment"));
        assert!(!body.contains("No payment required"));
    }
}

#[laravel::test]
async fn ac_mail_05_late_workers_send_full_settled_overviews_and_skip_closed_orders() {
    let (app, mollie) = shop().await;
    let inbox = app.scope(async || mail::fake()).await;
    let queue = app.scope(async || laravel::queue::fake()).await;
    let settled = paid(&app, &mollie).await;
    let fulfilled = paid(&app, &mollie).await;
    transition(&app, &fulfilled, "commerce_order_fulfill").await;
    let cancelled = guest(&app, EN).await;
    transition(&app, &cancelled, "commerce_order_cancel").await;
    let expired = guest(&app, EN).await;
    app.clock().advance(Duration::from_hours(24));
    sync(&app).await;
    inbox.assert_nothing_sent();
    drop(queue);
    recover(&app).await;
    let sent = inbox.sent::<Message>();
    assert_eq!(sent.len(), 2);
    for (buyer, status) in [
        (&settled, "paid"),
        (&fulfilled, "fulfilled"),
        (&cancelled, "cancelled"),
        (&expired, "expired"),
    ] {
        assert_eq!(current(&app, buyer).await["status"], status);
        let history = deliveries(&app, buyer).await;
        let placed = history.iter().find(|row| row["kind"] == "placed").unwrap();
        if matches!(status, "paid" | "fulfilled") {
            assert_eq!(placed["status"], "sent");
            let subject = format!("Order {}", number(buyer));
            let message = sent.iter().find(|mail| mail.subject() == subject).unwrap();
            for body in bodies(message) {
                assert!(body.contains("HO-RED"));
                assert!(body.contains("Paid"));
                if status == "fulfilled" {
                    assert!(body.contains("Fulfilled"));
                }
                assert!(!body.contains("Continue payment"));
            }
            let receipt = history.iter().find(|row| row["kind"] == "paid").unwrap();
            assert_eq!(receipt["status"], "skipped");
            assert_eq!(receipt["reason"], "combined");
        } else {
            assert_eq!(placed["status"], "skipped");
            assert_eq!(placed["reason"], "outdated");
        }
    }
}

#[laravel::test]
async fn awaiting_payment_at_the_deadline_no_longer_invites_payment() {
    let (app, _mollie) = shop().await;
    let queue = app.scope(async || laravel::queue::fake()).await;
    let buyer = guest(&app, EN).await;
    app.clock().advance(Duration::from_hours(24));
    assert_eq!(current(&app, &buyer).await["status"], "awaiting_payment");
    drop(queue);
    recover(&app).await;
    let sent = app.mailbox();
    assert_eq!(sent.len(), 0);
}

#[laravel::test]
async fn delayed_overviews_distinguish_a_pending_payment_from_a_free_order() {
    let (app, mollie) = shop().await;
    let queue = app.scope(async || laravel::queue::fake()).await;
    let waiting = opened(&app).await;
    notify(&app, &mollie, "pending").await;
    set_price(&app, 0).await;
    let mut pickup = input();
    pickup["shipping_method"] = json!("pickup");
    let free = guest_with(&app, NL, pickup).await;
    assert_eq!(app.mailbox().len(), 0);
    drop(queue);
    recover(&app).await;
    let sent = app.mailbox();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].subject.contains(number(&free)));
    assert!(sent[0].text.contains("Geen betaling nodig"));
    assert!(!sent[0].text.contains("Verder met betalen"));
    assert_eq!(sent[0].links.len(), 1);
    app.clock().advance(Duration::from_hours(25));
    sync(&app).await;
    recover(&app).await;
    assert_eq!(app.mailbox(), sent);
    notify(&app, &mollie, "paid").await;
    let sent = app.mailbox();
    assert_eq!(sent.len(), 2);
    assert!(sent[1].subject.contains(number(&waiting)));
    assert!(sent[1].text.contains("Paid"));
    assert!(sent[1].text.contains("HO-RED"));
    assert!(!sent[1].text.contains("Continue payment"));
}

#[laravel::test]
async fn ac_mail_09_disabling_either_kind_is_scoped_to_its_site_and_applies_to_resends() {
    for disabled in [MailKind::Placed, MailKind::Paid] {
        let (app, mollie) = custom(|settings| {
            settings.order_mail_enabled(EN, disabled, false);
        })
        .await;
        let buyer = paid(&app, &mollie).await;
        let enabled = match disabled {
            MailKind::Placed => format!("Payment received for order {}", number(&buyer)),
            MailKind::Paid => format!("Order {}", number(&buyer)),
        };
        let sent = app.mailbox();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].subject, enabled);
        let history = deliveries(&app, &buyer).await;
        assert_eq!(history.len(), 2);
        let skipped = history
            .iter()
            .find(|row| row["kind"] == disabled.key())
            .unwrap();
        assert_eq!(skipped["status"], "skipped");
        assert_eq!(skipped["reason"], "disabled");
        let manual = app
            .as_user("ada")
            .dispatch_json(
                "commerce_order_mail_resend",
                json!({"order":buyer.order["id"],"kind":disabled,"request_id":Uuid::new_v4()}),
            )
            .await
            .expect("record disabled resend");
        assert_eq!(manual["status"], "skipped");
        assert_eq!(manual["reason"], "disabled");
        assert_eq!(app.mailbox(), sent);

        let other = guest(&app, NL).await;
        ok(&start(&app, &other.link, json!({})).await);
        notify(&app, &mollie, "paid").await;
        let sent = app.mailbox();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].subject, format!("Bestelling {}", number(&other)));
        assert!(sent[1].text.contains("Betaald"));
        assert!(sent[1].text.contains("HO-RED"));
    }
}
