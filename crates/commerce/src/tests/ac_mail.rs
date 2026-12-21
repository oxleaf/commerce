//! Customer order emails through the storefront, simulated provider and in-process mailers.

use std::time::Duration;

use laravel::mail::{self, Email, Message};
use laravel::str::Uuid;
use oxleaf::site::SiteRegistry;
use oxleaf::testing::{HtmlPage, TestApp};
use serde_json::json;

use super::ac_cart::rows;
use super::ac_orders::{EN, NL, add, confirmation, follow, input, ok, place, review, set_price};
use super::mail::{custom, deliveries, shop};
use super::mail_delivery::recover;
use super::payment::{
    Guest, MollieFake, current, detail, guest, guest_with, opened, paid, start, sync, webhook,
};
use crate::order_mail::MailKind;

#[laravel::test]
async fn ac_mail_01_placement_sends_one_overview_to_the_original_buyer() {
    let (app, _mollie) = shop().await;
    let mail = app.scope(async || mail::fake()).await;
    let mut details = input();
    details["email"] = json!("buyer@example.test");
    let buyer = guest_with(&app, NL, details).await;
    assert_eq!(buyer.order["email"], "buyer@example.test");
    assert_eq!(buyer.order["status"], "awaiting_payment");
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
async fn ac_mail_02_verified_payment_sends_only_a_short_receipt() {
    let (app, mollie) = shop().await;
    let mail = app.scope(async || mail::fake()).await;
    let buyer = opened(&app).await;
    mail.assert_sent_times::<Message>(1);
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
    mail.assert_sent_times::<Message>(2);
    notify(&app, &mollie, "paid").await;
    let sent = mail.sent::<Message>();
    assert_eq!(sent.len(), 3);
    for body in bodies(&sent[1]) {
        assert!(body.contains("Continue payment") && body.contains("EUR 4.95"));
        assert!(!body.contains("No payment required"));
    }
    assert_eq!(
        sent[2].subject(),
        format!("Payment received for order {}", number(&shipping))
    );
    for body in bodies(&sent[2]) {
        assert!(body.contains("EUR 4.95"));
    }
}

#[laravel::test]
async fn ac_mail_05_delayed_delivery_skips_obsolete_overviews_but_keeps_receipts() {
    let (app, mollie) = shop().await;
    let queue = app.scope(async || laravel::queue::fake()).await;
    let settled = paid(&app, &mollie).await;
    let fulfilled = paid(&app, &mollie).await;
    transition(&app, &fulfilled, "commerce_order_fulfill").await;
    let cancelled = guest(&app, EN).await;
    transition(&app, &cancelled, "commerce_order_cancel").await;
    let expired = guest(&app, EN).await;
    app.clock().advance(Duration::from_hours(24));
    sync(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    drop(queue);
    recover(&app).await;
    let sent = app.mailbox();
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
        assert_eq!(placed["status"], "skipped");
        assert_eq!(placed["reason"], "outdated");
        if matches!(status, "paid" | "fulfilled") {
            let subject = format!("Payment received for order {}", number(buyer));
            assert!(sent.iter().any(|message| message.subject == subject));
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
    assert_eq!(sent.len(), 1);
    assert!(!sent[0].text.contains("Continue payment"));
    assert_eq!(sent[0].links.len(), 1);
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
    assert_eq!(sent.len(), 2);
    for (buyer, status, invitation) in [
        (&waiting, "Payment processing", "Continue payment"),
        (&free, "Geen betaling nodig", "Verder met betalen"),
    ] {
        let message = sent
            .iter()
            .find(|mail| mail.subject.contains(number(buyer)))
            .unwrap();
        assert!(message.text.contains(status));
        assert!(!message.text.contains(invitation));
        assert_eq!(message.links.len(), 1);
    }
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
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[1].subject, format!("Bestelling {}", number(&other)));
        assert_eq!(
            sent[2].subject,
            format!("Betaling ontvangen voor bestelling {}", number(&other))
        );
    }
}
