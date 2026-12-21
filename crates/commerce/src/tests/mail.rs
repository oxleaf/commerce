//! Order emails are tested with a private in-process mailbox and simulated payments.

use std::time::Duration;

use oxleaf::testing::{TestApp, TestResponse};
use serde_json::{Value, json};

use super::ac_cart::{host, managed};
use super::ac_orders::{EN, NL, add, boot_shop, input, ok, shop_builder};
use super::payment::{self, Guest, MollieFake, guest};
use crate::CommerceBuilder;

pub(super) async fn shop() -> (TestApp, MollieFake) {
    custom(|_| {}).await
}

pub(super) async fn fail_payment(app: &TestApp, fake: &MollieFake, buyer: &Guest) {
    ok(&payment::start(app, &buyer.link, json!({})).await);
    fake.status(&fake.id(), "failed");
    let response = payment::webhook(app, &fake.attempt(), &fake.id()).await;
    assert_eq!(response.status, 200);
}

pub(super) async fn custom(extra: impl FnOnce(&mut CommerceBuilder)) -> (TestApp, MollieFake) {
    let app = Box::pin(boot_shop(shop_builder("test_checkout", |c| {
        c.payment_gateways(EN, &["mollie"])
            .payment_gateways(NL, &["mollie"]);
        extra(c);
    })))
    .await;
    let fake = payment::fake(&app).await;
    super::ac_orders::set_stock(&app, json!(3)).await;
    (app, fake)
}

pub(super) async fn deliveries(app: &TestApp, guest: &Guest) -> Vec<Value> {
    let history = app
        .as_user("ada")
        .read_json(
            "commerce_order_mail_list",
            json!({"order":guest.order["id"]}),
        )
        .await
        .expect("mail history");
    history["items"].as_array().expect("deliveries").clone()
}

async fn get(app: &TestApp, url: &str, site: &str) -> TestResponse {
    let (_, path) = url.split_once("/commerce/").expect("status path");
    app.request("GET", &format!("/commerce/{path}"))
        .host(&host(app, site))
        .header("accept", "text/html")
        .send()
        .await
}

pub(super) async fn url(app: &TestApp, guest: &Guest) -> String {
    let sites = app.resolve::<oxleaf::site::SiteRegistry>();
    let site = sites.site(guest.order["site"].as_str().unwrap()).unwrap();
    let id = serde_json::from_value(guest.order["id"].clone()).unwrap();
    app.scope(async || {
        let order = crate::orders::find(id).await.unwrap();
        crate::order_mail::status_url(&order, site, app.clock().now())
            .unwrap()
            .expect("active link")
    })
    .await
}

pub(super) async fn page(app: &TestApp, guest: &Guest) -> TestResponse {
    get(
        app,
        &url(app, guest).await,
        guest.order["site"].as_str().unwrap(),
    )
    .await
}

#[laravel::test]
async fn ac_mail_12_a_private_status_page_expires_on_the_original_order_deadline() {
    let (app, fake) = shop().await;
    let buyer = guest(&app, EN).await;
    fail_payment(&app, &fake, &buyer).await;
    let link = app.mailbox()[0].links[0].clone();
    let sent = fake.http.sent().len();
    let valid = get(&app, &link, EN).await;
    assert_eq!(valid.status, 200, "{}", valid.text());
    assert_eq!(valid.header("cache-control"), Some("private, no-store"));
    assert_eq!(valid.header("referrer-policy"), Some("no-referrer"));
    assert!(
        valid
            .header("x-robots-tag")
            .unwrap_or_default()
            .contains("noindex")
    );
    assert!(valid.header("set-cookie").is_none());
    let number = buyer.order["number"].as_str().unwrap();
    for (site, bad) in [
        (EN, format!("{link}x")),
        (NL, link.replace(EN, NL)),
        ("brand-b-en", link.clone()),
        (EN, format!("/commerce/{EN}/order-status?access={number}")),
        (EN, format!("/commerce/{EN}/order-status")),
    ] {
        let response = get(&app, &bad, site).await;
        assert!(matches!(response.status, 403 | 404), "{}", response.status);
        assert!(!response.text().contains(number));
        assert!(!response.text().contains("HO-RED"));
        assert_eq!(response.header("cache-control"), Some("private, no-store"));
    }
    app.clock().advance(Duration::from_secs(30 * 86400 - 1));
    assert_eq!(get(&app, &link, EN).await.status, 200);
    app.clock().advance(Duration::from_secs(1));
    assert_eq!(get(&app, &link, EN).await.status, 403);
    fake.http.assert_sent_count(sent);
    assert_eq!(payment::current(&app, &buyer).await, buyer.order);
}

#[laravel::test]
async fn two_links_on_the_same_site_cannot_select_each_others_order() {
    let (app, fake) = shop().await;
    let a = guest(&app, EN).await;
    let b = guest(&app, EN).await;
    fail_payment(&app, &fake, &a).await;
    fail_payment(&app, &fake, &b).await;
    let requests = fake.http.sent().len();
    let sent = app.mailbox();
    assert_eq!(sent.len(), 2);
    for (index, own, other) in [(0, &a, &b), (1, &b, &a)] {
        let link = &sent[index].links[0];
        let other_id = other.order["id"].as_str().unwrap();
        let original = get(&app, link, EN).await;
        assert_eq!(original.status, 200);
        assert!(
            original
                .text()
                .contains(own.order["number"].as_str().unwrap())
        );
        for response in [
            original,
            get(&app, &format!("{link}&order={other_id}"), EN).await,
        ] {
            assert!(
                !response
                    .text()
                    .contains(other.order["number"].as_str().unwrap())
            );
            assert!(!response.text().contains(other_id));
        }
    }
    fake.http.assert_sent_count(requests);
}

#[laravel::test]
async fn ac_mail_22_a_staff_order_and_its_receipt_use_the_order_site_even_outside_a_request() {
    let app = boot_shop(
        shop_builder("test_checkout", |c| {
            c.payment_gateways(EN, &["mollie"])
                .payment_gateways(NL, &["mollie"]);
        })
        .env("OXLEAF_SITE_DEMO_NL_URL", "http://nl.localhost:8000"),
    )
    .await;
    let fake = payment::fake(&app).await;
    let actor = app.as_user("ada");
    add(&app, NL, 1).await;
    let cart = managed(&app).await;
    let preview = actor
        .read_json(
            "commerce_checkout_review",
            json!({"site":NL,"cart":cart["id"],"checkout":input()}),
        )
        .await
        .unwrap();
    let placed = actor
        .dispatch_json(
            "commerce_order_place",
            json!({"site":NL,"cart":cart["id"],"confirmation":preview["confirmation"]}),
        )
        .await
        .unwrap();
    actor
        .dispatch_json("commerce_payment_start", json!({"order":placed["id"]}))
        .await
        .unwrap();
    payment::sync(&app).await;
    fake.status(&fake.id(), "paid");
    assert_eq!(
        payment::webhook(&app, &fake.attempt(), &fake.id())
            .await
            .status,
        200
    );
    let messages = app.mailbox();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].text.contains("Betaald"));
    assert!(messages[0].text.contains("HO-RED"));
    for message in messages {
        let link = &message.links[0];
        assert!(link.starts_with("http://nl.localhost:8000/commerce/demo-nl/"));
        assert_eq!(get(&app, link, NL).await.status, 200);
        assert!(matches!(get(&app, link, EN).await.status, 403 | 404));
    }
}
