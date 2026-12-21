//! A private order page follows the order as it changes, even without the original browser.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use oxleaf::testing::seed::By;
use oxleaf::testing::{HtmlPage, TestApp};
use serde_json::{Value, json};

use super::ac_cart::{host, rows};
use super::ac_orders::{EN, NL, add, follow, input, ok, order, place_on, publish, set_price};
use super::mail::{custom, page, shop, url};
use super::order_input::fake_valid;
use super::payment::{
    Guest, current, detail, guest, guest_with, opened, paid, start, sync, webhook,
};
use super::payment_checkout::Local;
use super::payment_lifecycle::reach_stock_limit;
use crate::order_mail::{PaymentAction, StatusPage};

async fn html(app: &TestApp, buyer: &Guest) -> HtmlPage {
    let response = page(app, buyer).await;
    assert_eq!(response.status, 200);
    assert!(
        response
            .header("content-type")
            .unwrap()
            .starts_with("text/html")
    );
    let source = response.text();
    for secret in [
        "guest@example.test",
        "Robin Example",
        "Voorbeeldstraat",
        "1234 AB",
        "Utrecht",
        "00123456",
        "NL123456789B01",
        "Name from the register",
        "stock_out_of_range",
        "vat_review",
        "provider_id",
        "test_checkout",
        buyer.cookie.split_once('=').unwrap().1,
    ] {
        assert!(!source.contains(secret), "private order data in the page");
    }
    let doc = HtmlPage::parse(&source);
    let nonce = doc.all("style")[0].attr("nonce").expect("style nonce");
    assert_ne!(nonce.len(), 0);
    assert!(
        response
            .header("content-security-policy")
            .unwrap()
            .contains(&format!("'nonce-{nonce}'"))
    );
    for script in doc.all("script") {
        assert_eq!(script.attr("nonce"), Some(nonce));
    }
    doc
}

fn text(doc: &HtmlPage, id: &str) -> String {
    doc.text(
        doc.find_attr("id", id)
            .unwrap_or_else(|| panic!("missing #{id}")),
    )
}

#[laravel::test]
async fn ac_mail_11_the_status_page_localizes_the_order_and_keeps_the_json_receipt_small() {
    let (app, mollie) = custom(|c| {
        c.payment_provider(Local).payment_gateways(NL, &["local"]);
    })
    .await;
    let en = paid(&app, &mollie).await;
    let doc = html(&app, &en).await;
    assert_eq!(doc.all("html")[0].attr("lang"), Some("en"));
    assert_eq!(text(&doc, "status"), "Paid");
    assert_eq!(text(&doc, "total"), "EUR 24.90");
    let body = doc.text(doc.all("main")[0]);
    for value in [
        "Hoodie",
        "HO-RED",
        "EUR 19.95",
        "EUR 4.95",
        "EUR 4.32",
        en.order["number"].as_str().unwrap(),
    ] {
        assert!(body.contains(value), "missing {value}");
    }
    let source = page(&app, &en).await.text();
    assert!(!source.contains(&mollie.id()));
    assert!(!source.contains(&mollie.attempt()));
    assert_eq!(
        ok(&follow(&app, &en.link).await),
        json!({"status":"paid","currency":"EUR","net":2058,"tax":432,"gross":2490,"shipping":495})
    );

    drop(mollie);
    let vies = fake_valid(&app).await;
    let mut details = input();
    details["phone"] = json!("+31 06 00123456");
    details["vat_number"] = json!("NL123456789B01");
    let cookie = add(&app, NL, 2).await;
    let placed = place_on(&app, NL, &cookie, details).await;
    vies.assert_sent_count(1);
    let nl = Guest {
        cookie,
        order: order(&app, placed["number"].as_str().unwrap()).await,
        link: placed["link"].as_str().unwrap().to_owned(),
    };
    let doc = html(&app, &nl).await;
    assert_eq!(doc.all("html")[0].attr("lang"), Some("nl"));
    assert_eq!(text(&doc, "status"), "Wacht op betaling");
    assert_eq!(text(&doc, "total"), "EUR 44,85");
    let items = text(&doc, "items");
    for value in ["Trui", "HO-RED", "EUR 39,90"] {
        assert!(items.contains(value), "missing {value}");
    }
    assert_eq!(
        doc.text(doc.find_attr("class", "quantity").unwrap()),
        "Aantal 2"
    );
    let body = doc.text(doc.all("main")[0]);
    assert!(body.contains(nl.order["number"].as_str().unwrap()));
    assert!(!body.contains(en.order["number"].as_str().unwrap()));
    assert!(body.contains("EUR 4,95"));
    assert!(
        doc.find_attr("name", "viewport")
            .unwrap()
            .attr("content")
            .unwrap()
            .contains("width=device-width")
    );
    assert_eq!(doc.with_attr("src").len(), 0);
    assert_eq!(doc.all("link").len(), 0);
}

#[laravel::test]
async fn product_markup_is_text_and_cannot_change_the_payment_script() {
    let (app, _mollie) = shop().await;
    let original = guest(&app, NL).await;
    let first = html(&app, &original).await;
    let title = r#"</script><img src="example"> Café & Co"#;
    app.seed()
        .save(
            "product.hoodie",
            NL,
            json!({"title":title}),
            By::User("user.ada"),
        )
        .await;
    publish(&app, "leaf_publish", NL).await;
    let changed = guest(&app, NL).await;
    let second = html(&app, &changed).await;
    assert!(text(&second, "items").contains(title));
    assert_eq!(second.all("img").len(), 0);
    assert_eq!(second.all("script").len(), 1);
    assert_ne!(
        first.all("script")[0].attr("nonce"),
        second.all("script")[0].attr("nonce")
    );
    assert_eq!(
        first.inner_html(first.all("script")[0]),
        second.inner_html(second.all("script")[0])
    );
    assert!(text(&html(&app, &original).await, "items").contains("Trui"));
}

fn path(link: &str) -> String {
    format!("/commerce/{}", link.split_once("/commerce/").unwrap().1)
}

async fn pay(app: &TestApp, doc: &HtmlPage, choice: Value) -> Value {
    pay_after_cart_response(app, doc, choice, 200).await
}

async fn pay_after_cart_response(
    app: &TestApp,
    doc: &HtmlPage,
    choice: Value,
    cart_status: u16,
) -> Value {
    let form = doc.find_attr("id", "payment").expect("payment action");
    assert_eq!(form.attr("method"), Some("post"));
    let cart = path(form.attr("data-cart-url").unwrap());
    assert_eq!(cart, "/commerce/demo-en/cart");
    let session = app
        .request("GET", &cart)
        .host(&host(app, EN))
        .header("accept", "application/json")
        .send()
        .await;
    assert_eq!(session.status, cart_status);
    let cookies: Vec<_> = session
        .headers
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, value)| value.split(';').next())
        .collect();
    let xsrf = cookies
        .iter()
        .find_map(|pair| pair.strip_prefix("XSRF-TOKEN="))
        .unwrap();
    let token = percent_encoding::percent_decode_str(xsrf)
        .decode_utf8()
        .unwrap();
    let response = app
        .request("POST", &path(form.attr("action").unwrap()))
        .host(&host(app, EN))
        .header("accept", "application/json")
        .header("cookie", &cookies.join("; "))
        .header("x-xsrf-token", &token)
        .json(choice)
        .send()
        .await;
    ok(&response)
}

fn no_payment(doc: &HtmlPage) {
    assert_eq!(doc.all("form").len(), 0);
    assert_eq!(doc.all("script").len(), 0);
    assert!(doc.find_attr("id", "pay").is_none());
    assert!(doc.find_attr("id", "gateway").is_none());
}

#[laravel::test]
async fn a_site_requiring_same_origin_can_pay_without_a_token_cookie() {
    use super::ac_orders::{boot_shop, shop_builder};
    use super::payment::fake;
    use laravel::http::middleware::PreventRequestForgery;
    struct OriginOnly;
    impl laravel::foundation::ServiceProvider for OriginOnly {
        fn register(&self, app: &mut laravel::container::Registrar) {
            app.middleware()
                .replace(PreventRequestForgery::new().origin_only());
        }
    }
    let app = boot_shop(
        shop_builder("test_checkout", |c| {
            c.payment_gateways(EN, &["mollie"]);
        })
        .provider(OriginOnly),
    )
    .await;
    let fake = fake(&app).await;
    let buyer = guest(&app, EN).await;
    let document = html(&app, &buyer).await;
    let form = document.find_attr("id", "payment").unwrap();
    let session = app
        .request("GET", &path(form.attr("data-cart-url").unwrap()))
        .host(&host(&app, EN))
        .send()
        .await;
    assert_eq!(session.status, 200);
    assert!(
        !session
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("set-cookie")
                && value.starts_with("XSRF-TOKEN="))
    );
    let url = form.attr("action").unwrap();
    let foreign = app
        .request("POST", &path(url))
        .host(&host(&app, EN))
        .header("sec-fetch-site", "cross-site")
        .header("accept", "application/json")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(foreign.status, 403);
    assert_eq!(fake.creates().len(), 0);
    assert_eq!(ok(&start(&app, url, json!({})).await)["status"], "open");
    assert_eq!(fake.creates().len(), 1);
}

#[laravel::test]
async fn an_existing_order_can_still_be_paid_when_its_site_leaves_the_market() {
    let (app, mollie) = shop().await;
    let buyer = guest(&app, EN).await;
    let mut builder = crate::CommerceBuilder::default();
    builder.payment_gateways(EN, &["mollie"]);
    let mut settings = crate::markets::check(&builder, &[], &[EN, NL]).unwrap();
    settings.register_mollie(Some("test_checkout"));
    app.app().swap(settings);

    let doc = html(&app, &buyer).await;
    let first = pay_after_cart_response(&app, &doc, json!({}), 404).await;
    assert_eq!(first["status"], "open");
    let again = html(&app, &buyer).await;
    assert_eq!(
        pay_after_cart_response(&app, &again, json!({}), 404).await,
        first
    );
    assert_eq!(mollie.creates().len(), 1);
}

#[laravel::test]
async fn a_declined_method_leaves_the_same_order_ready_for_an_alternative() {
    use laravel::http::client;
    let (app, fake) = custom(|c| {
        c.payment_provider(Local)
            .payment_gateways(EN, &["mollie", "local"]);
    })
    .await;
    let mut details = input();
    details["gateway"] = json!("mollie");
    let buyer = guest_with(&app, EN, details).await;
    drop(fake);
    let unavailable = app
        .scope(async || {
            client::fake()
                .with(
                    "https://api.mollie.com/v2/methods*",
                    json!({"_embedded":{"methods":[]}}),
                )
                .prevent_stray_requests()
        })
        .await;
    let original = html(&app, &buyer).await;
    assert_eq!(pay(&app, &original, json!({})).await["status"], "failed");
    let retry = html(&app, &buyer).await;
    assert!(text(&retry, "gateway-error").contains("unavailable"));
    assert!(retry.find_attr("value", "local").is_some());
    assert_eq!(
        pay(&app, &retry, json!({"gateway":"local"})).await["checkout_url"],
        "https://checkout.example.test/pay"
    );
    unavailable.assert_sent_count(1);
    assert_eq!(rows(&app, "commerce_orders").await, 1);
}

#[laravel::test]
async fn ac_mail_13_protected_payment_can_resume_wait_and_change_gateways_after_failure() {
    let (app, mollie) = custom(|c| {
        c.payment_provider(Local)
            .payment_gateways(EN, &["mollie", "local"]);
    })
    .await;
    let mut details = input();
    details["gateway"] = json!("mollie");
    let buyer = guest_with(&app, EN, details).await;
    let doc = html(&app, &buyer).await;
    assert_eq!(text(&doc, "pay"), "Continue payment");
    assert!(doc.find_attr("id", "gateway").is_none());
    assert_eq!(doc.all("script").len(), 1);
    let action = doc
        .find_attr("id", "payment")
        .unwrap()
        .attr("action")
        .unwrap();
    let denied = app
        .request("POST", &path(action))
        .host(&host(&app, EN))
        .header("accept", "application/json")
        .header("sec-fetch-site", "cross-site")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(denied.status, 403);
    assert_eq!(rows(&app, "commerce_payments").await, 0);

    let first = pay(&app, &doc, json!({})).await;
    assert!(first["checkout_url"].is_string());
    let open = html(&app, &buyer).await;
    assert!(open.find_attr("id", "gateway").is_none());
    assert_eq!(pay(&app, &open, json!({})).await, first);
    assert_eq!(mollie.creates().len(), 1);
    let (attempt, id) = (mollie.attempt(), mollie.id());
    mollie.status(&id, "pending");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    let waiting = html(&app, &buyer).await;
    no_payment(&waiting);
    assert_eq!(text(&waiting, "status"), "Payment processing");
    assert_eq!(
        waiting.find_attr("id", "refresh").unwrap().attr("href"),
        Some("")
    );
    assert_eq!(
        start(&app, action, json!({"gateway":"local"})).await.status,
        409
    );
    assert_eq!(rows(&app, "commerce_payments").await, 1);

    mollie.status(&id, "failed");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    let retry = html(&app, &buyer).await;
    let choices = retry.find_attr("id", "gateway").unwrap();
    assert_eq!(choices.attr("name"), Some("gateway"));
    for gateway in ["mollie", "local"] {
        assert!(
            retry
                .inside(choices)
                .iter()
                .any(|e| e.attr("value") == Some(gateway))
        );
    }
    let next = pay(&app, &retry, json!({"gateway":"local"})).await;
    assert_eq!(next["checkout_url"], "https://checkout.example.test/pay");
    assert_eq!(rows(&app, "commerce_orders").await, 1);
    assert_eq!(rows(&app, "commerce_payments").await, 2);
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
async fn ac_mail_14_only_payable_orders_within_the_original_window_show_payment() {
    let (app, mollie) = shop().await;
    let settled = paid(&app, &mollie).await;
    no_payment(&html(&app, &settled).await);
    transition(&app, &settled, "commerce_order_fulfill").await;
    let fulfilled = html(&app, &settled).await;
    assert_eq!(text(&fulfilled, "status"), "Fulfilled");
    no_payment(&fulfilled);
    let cancelled = guest(&app, EN).await;
    transition(&app, &cancelled, "commerce_order_cancel").await;
    let closed = html(&app, &cancelled).await;
    assert_eq!(text(&closed, "status"), "Cancelled");
    no_payment(&closed);

    let idle = guest(&app, EN).await;
    set_price(&app, 0).await;
    let mut pickup = input();
    pickup["shipping_method"] = json!("pickup");
    let free = guest_with(&app, EN, pickup).await;
    let receipt = html(&app, &free).await;
    assert_eq!(text(&receipt, "status"), "No payment required");
    no_payment(&receipt);

    app.clock().advance(Duration::from_secs(86_399));
    assert!(html(&app, &idle).await.find_attr("id", "pay").is_some());
    app.clock().advance(Duration::from_secs(1));
    no_payment(&html(&app, &idle).await);
    assert_eq!(current(&app, &idle).await["status"], "awaiting_payment");
    sync(&app).await;
    let expired = html(&app, &idle).await;
    assert_eq!(text(&expired, "status"), "Expired");
    assert_eq!(text(&expired, "total"), "EUR 24.90");
    no_payment(&expired);
}

#[laravel::test]
async fn a_verified_receipt_blocked_on_stock_never_shows_a_second_payment_action() {
    let (app, mollie) = shop().await;
    let buyer = opened(&app).await;
    let (attempt, id) = (mollie.attempt(), mollie.id());
    reach_stock_limit(&app, &mollie).await;
    mollie.status(&id, "paid");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    assert_eq!(
        detail(&app, &attempt).await["attention"],
        "stock_out_of_range"
    );
    assert_eq!(current(&app, &buyer).await["status"], "awaiting_payment");
    no_payment(&html(&app, &buyer).await);
    assert_eq!(start(&app, &buyer.link, json!({})).await.status, 409);
}

#[laravel::test]
async fn ac_mail_15_a_site_override_receives_only_authorized_guest_and_payment_data() {
    static RENDERS: AtomicUsize = AtomicUsize::new(0);
    fn replacement(data: &StatusPage) -> String {
        RENDERS.fetch_add(1, Ordering::Relaxed);
        let projection = json!(data);
        assert_eq!(projection.as_object().unwrap().len(), 6);
        assert_ne!(data.nonce.len(), 0);
        assert_eq!(projection["order"].as_object().unwrap().len(), 11);
        assert_eq!(
            projection["order"]["lines"][0].as_object().unwrap().len(),
            4
        );
        let projection = projection.to_string();
        for private in [
            "guest@example.test",
            "Robin Example",
            "Voorbeeldstraat",
            "vat_number",
            "provider_id",
            "confirmation",
            "token_digest",
            "attention",
        ] {
            assert!(!projection.contains(private));
        }
        let access = if data.action == PaymentAction::Pay {
            assert_ne!(data.payment_url.len(), 0);
            "pay"
        } else {
            assert_eq!(data.payment_url.len(), 0);
            assert_eq!(data.cart_url.len(), 0);
            assert_eq!(data.gateways.len(), 0);
            "read"
        };
        format!("<main>Custom {} {access}</main>", data.order.number)
    }

    let (app, mollie) = custom(|c| {
        c.order_status_view(EN, replacement);
    })
    .await;
    let buyer = guest(&app, EN).await;
    let other = guest(&app, NL).await;
    let link = url(&app, &buyer).await;
    let invalid = app
        .request("GET", &format!("{}x", path(&link)))
        .host(&host(&app, EN))
        .send()
        .await;
    assert!(matches!(invalid.status, 403 | 404));
    let dutch = html(&app, &other).await;
    assert_eq!(text(&dutch, "status"), "Wacht op betaling");
    assert_eq!(RENDERS.load(Ordering::Relaxed), 0);
    let number = buyer.order["number"].as_str().unwrap();
    assert_eq!(
        page(&app, &buyer).await.text(),
        format!("<main>Custom {number} pay</main>")
    );
    ok(&start(&app, &buyer.link, json!({})).await);
    for status in ["pending", "paid"] {
        mollie.status(&mollie.id(), status);
        assert_eq!(
            webhook(&app, &mollie.attempt(), &mollie.id()).await.status,
            200
        );
        assert_eq!(
            page(&app, &buyer).await.text(),
            format!("<main>Custom {number} read</main>")
        );
    }
    assert_eq!(RENDERS.load(Ordering::Relaxed), 3);
}
