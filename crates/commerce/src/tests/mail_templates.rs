//! Customer order messages in both formats, including a shop's replacement views.

use laravel::mail::{self, Message};
use laravel::str::Uuid;
use oxleaf::site::SiteRegistry;
use oxleaf::testing::{HtmlPage, TestApp};
use serde_json::json;

use super::ac_orders::{EN, NL, ok};
use super::mail::{custom, fail_payment, shop};
use super::payment::{Guest, MollieFake, guest, paid, start, webhook};
use crate::markets::CommerceSettings;
use crate::models::Order;
use crate::order_mail::{self, MailContent, MailData, MailKind, OrderView, PaymentAction};
use crate::orders;

async fn purchase(app: &TestApp, buyer: &Guest) -> Order {
    let id = Uuid::parse_str(buyer.order["id"].as_str().unwrap()).unwrap();
    app.scope(async || orders::find(id).await).await.unwrap()
}

async fn dutch_purchase(app: &TestApp, mollie: &MollieFake) -> Order {
    let buyer = guest(app, NL).await;
    ok(&start(app, &buyer.link, json!({})).await);
    mollie.status(&mollie.id(), "paid");
    assert_eq!(
        webhook(app, &mollie.attempt(), &mollie.id()).await.status,
        200
    );
    purchase(app, &buyer).await
}

fn visible(content: &MailContent) -> String {
    let page = HtmlPage::parse(&content.html);
    page.text(page.all("body")[0])
}

#[laravel::test]
async fn ac_mail_06_both_messages_use_the_purchase_locale_even_if_the_site_language_changed() {
    let (app, mollie) = shop().await;
    let buyer = paid(&app, &mollie).await;
    let mut en = purchase(&app, &buyer).await;
    let mut nl = dutch_purchase(&app, &mollie).await;
    let sites = app.resolve::<SiteRegistry>();
    let settings = app.resolve::<CommerceSettings>();

    for (locale, lang, overview, receipt, status, amount) in [
        (
            "nl-BE",
            "nl",
            "Bestelling",
            "Betaling ontvangen voor bestelling",
            "Betaald",
            "EUR 24,90",
        ),
        (
            "en-GB",
            "en",
            "Order",
            "Payment received for order",
            "Paid",
            "EUR 24.90",
        ),
        (
            "fr-CA",
            "en",
            "Order",
            "Payment received for order",
            "Paid",
            "EUR 24.90",
        ),
    ] {
        // Model an original locale that differs from the worker's current site configuration.
        let order = if lang == "nl" { &mut en } else { &mut nl };
        assert_ne!(sites.site(&order.site).unwrap().locale(), lang);
        locale.clone_into(&mut order.locale);
        for (kind, prefix) in [(MailKind::Placed, overview), (MailKind::Paid, receipt)] {
            let content = app
                .scope(async || order_mail::content(order, kind, &settings, false).await)
                .await
                .unwrap();
            assert_eq!(content.subject, format!("{prefix} {}", order.number));
            let page = HtmlPage::parse(&content.html);
            assert_eq!(page.all("html")[0].attr("lang"), Some(lang));
            for body in [&content.text, &visible(&content)] {
                assert!(body.contains(&order.number));
                assert!(body.contains(status));
                assert!(body.contains(amount));
            }
        }
    }
}

#[laravel::test]
async fn changing_the_site_language_after_checkout_keeps_the_resent_email_and_page_in_dutch() {
    let (app, mollie) = shop().await;
    let buyer = guest(&app, NL).await;
    let checkout_requests = mollie.http.sent().len();
    assert_eq!(buyer.order["locale"], "nl");
    let original = app.resolve::<SiteRegistry>();
    let site = original.site(NL).unwrap();
    assert_eq!(site.locale(), "nl");

    let changed = TestApp::builder()
        .configure(|ox| {
            oxleaf::testing::ux::roles(ox);
            ox.site_group("demo", |group| {
                group.site(EN, |site| site.locale("en"));
                group.site(NL, |site| {
                    site.name("New storefront").locale("en-GB").prefix("/nl")
                });
            });
        })
        .env("OXLEAF_SITE_DEMO_NL_URL", site.origin())
        .build()
        .await;
    app.app().swap_as(changed.resolve::<SiteRegistry>());
    assert_eq!(
        app.resolve::<SiteRegistry>().site(NL).unwrap().locale(),
        "en-GB"
    );
    let order = purchase(&app, &buyer).await;
    assert_eq!(order.locale, "nl");

    let inbox = app.scope(async || mail::fake()).await;
    app.as_user("ada")
        .dispatch_json(
            "commerce_order_mail_resend",
            json!({"order":order.id, "kind":"placed", "request_id":Uuid::new_v4()}),
        )
        .await
        .expect("resend the original order");
    let sent = inbox.sent::<Message>();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].subject(), format!("Bestelling {}", order.number));
    let email = HtmlPage::parse(sent[0].html().unwrap());
    assert_eq!(email.all("html")[0].attr("lang"), Some("nl"));
    let link = email.all("a")[0].attr("href").unwrap();
    let response = app
        .request("GET", link.strip_prefix(site.origin()).unwrap())
        .host(site.host_key())
        .header("accept", "text/html")
        .send()
        .await;
    assert_eq!(response.status, 200);
    let page = HtmlPage::parse(&response.text());
    assert_eq!(page.all("html")[0].attr("lang"), Some("nl"));
    for body in [
        sent[0].text().unwrap(),
        &email.text(email.all("body")[0]),
        &page.text(page.all("body")[0]),
    ] {
        for value in [
            "New storefront",
            "Wacht op betaling",
            "Trui",
            "EUR 24,90",
            "Verder met betalen",
        ] {
            assert!(body.contains(value), "missing {value}");
        }
    }
    mollie.http.assert_sent_count(checkout_requests);
}

#[laravel::test]
async fn ac_mail_08_both_formats_preserve_amounts_status_and_link_and_keep_markup_as_text() {
    let (app, _mollie) = shop().await;
    let buyer = guest(&app, NL).await;
    let mut order = purchase(&app, &buyer).await;
    let settings = app.resolve::<CommerceSettings>();
    let title = r#"<img src="red"> Café & Co's <b>Trui</b>"#;
    let link = "https://shop.test/commerce/demo-nl/order-status?access=a%2Bb&lang=nl";
    for (currency, amounts) in [
        ("EUR", ["EUR 19,95", "EUR 4,95", "EUR 4,32", "EUR 24,90"]),
        ("JPY", ["JPY 1995", "JPY 495", "JPY 432", "JPY 2490"]),
    ] {
        currency.clone_into(&mut order.currency);
        let mut view = OrderView::from_order(&order, "Kleding & <Mode>").unwrap();
        view.lines[0].title = Some(title.to_owned());
        "A&B<9>".clone_into(&mut view.lines[0].sku);
        "Post & <Pakket>".clone_into(&mut view.shipping_method);
        let content = settings.render_mail(
            NL,
            &MailData {
                order: view,
                kind: MailKind::Placed,
                action: PaymentAction::Pay,
                link: Some(link.to_owned()),
            },
            false,
        );

        let page = HtmlPage::parse(&content.html);
        assert_eq!(page.all("img").len(), 0);
        assert_eq!(page.all("a").len(), 1);
        assert_eq!(page.all("a")[0].attr("href"), Some(link));
        assert!(content.text.contains(link));
        assert!(content.html.contains("&amp;lang=nl"));
        for body in [&content.text, &visible(&content)] {
            for value in [
                "Kleding & <Mode>",
                title,
                "A&B<9>",
                "Post & <Pakket>",
                "Wacht op betaling",
                "Verder met betalen",
            ]
            .into_iter()
            .chain(amounts)
            {
                assert!(body.contains(value), "missing {value}");
            }
            assert!(!body.contains("JPY 2490,") && !body.contains("JPY 2490."));
        }
    }
}

fn replacement(data: &MailData, subject: &str) -> MailContent {
    let MailData {
        order,
        kind,
        link,
        action,
    } = data;
    assert!(matches!(
        (kind, action),
        (MailKind::Placed, PaymentAction::Pay) | (MailKind::Paid, PaymentAction::None)
    ));
    assert_eq!(
        json!(order),
        json!({
            "number":order.number, "shop":order.shop, "locale":order.locale,
            "status":order.status, "no_payment_required":false, "currency":"EUR",
            "lines":[{"title":"Hoodie", "sku":"HO-RED", "quantity":1, "amount":"EUR 19.95"}],
            "shipping_method":order.shipping_method, "shipping":"EUR 4.95",
            "tax":"EUR 4.32", "total":"EUR 24.90"
        })
    );
    assert!(link.as_deref().unwrap().contains("/order-status?access="));
    MailContent {
        subject: format!("{subject} {}", order.number),
        text: format!("{subject} · {}", order.total),
        html: format!("<p>{subject} · {}</p>", order.total),
    }
}

#[laravel::test]
async fn ac_mail_10_each_site_can_replace_each_message_but_cannot_choose_the_recipient() {
    let (app, mollie) = custom(|c| {
        c.order_mail_view(EN, MailKind::Placed, |data| replacement(data, "Placed"))
            .order_mail_view(EN, MailKind::Paid, |data| replacement(data, "Received"));
    })
    .await;
    let inbox = app.scope(async || mail::fake()).await;
    let english = guest(&app, EN).await;
    fail_payment(&app, &mollie, &english).await;
    ok(&start(&app, &english.link, json!({})).await);
    mollie.status(&mollie.id(), "paid");
    assert_eq!(
        webhook(&app, &mollie.attempt(), &mollie.id()).await.status,
        200
    );
    let dutch = dutch_purchase(&app, &mollie).await;

    let sent = inbox.sent::<Message>();
    assert_eq!(sent.len(), 3);
    for email in &sent {
        assert_eq!(email.to().len(), 1);
        assert!(email.has_to("guest@example.test"));
        assert!(email.cc().is_empty() && email.bcc().is_empty());
    }
    let number = english.order["number"].as_str().unwrap();
    for (email, label) in sent[..2].iter().zip(["Placed", "Received"]) {
        assert_eq!(email.subject(), format!("{label} {number}"));
        assert_eq!(email.text().unwrap(), format!("{label} · EUR 24.90"));
        assert_eq!(email.html().unwrap(), format!("<p>{label} · EUR 24.90</p>"));
    }
    let number = dutch.number;
    assert_eq!(sent[2].subject(), format!("Bestelling {number}"));
    assert!(sent[2].text().unwrap().contains("Betaald"));
    for email in &sent[2..] {
        assert!(email.text().unwrap().contains("EUR 24,90"));
        assert!(email.html().unwrap().contains("EUR 24,90"));
    }
}

#[laravel::test]
async fn immediate_settlement_uses_the_sites_overview_override_with_no_payment_action() {
    let (app, mollie) = custom(|c| {
        c.order_mail_view(EN, MailKind::Placed, |data| {
            assert_eq!(data.kind, MailKind::Placed);
            assert_eq!(data.order.status, "paid");
            assert_eq!(data.action, PaymentAction::None);
            assert_eq!(data.order.lines[0].sku, "HO-RED");
            assert!(data.link.is_some());
            MailContent {
                subject: format!("Paid order {}", data.order.number),
                text: data.order.total.clone(),
                html: format!("<p>{}</p>", data.order.total),
            }
        });
    })
    .await;
    let buyer = paid(&app, &mollie).await;
    let messages = app.mailbox();
    assert_eq!(messages.len(), 1);
    assert_eq!(
        messages[0].subject,
        format!("Paid order {}", buyer.order["number"].as_str().unwrap())
    );
}

#[laravel::test]
async fn an_in_flight_payment_or_missing_link_never_invites_another_payment() {
    let (app, _mollie) = shop().await;
    let buyer = guest(&app, EN).await;
    let order = purchase(&app, &buyer).await;
    let settings = app.resolve::<CommerceSettings>();
    let mut data = MailData {
        order: OrderView::from_order(&order, "Shop").unwrap(),
        kind: MailKind::Placed,
        link: Some("https://shop.test/order-status?access=private".to_owned()),
        action: PaymentAction::Wait,
    };

    let waiting = settings.render_mail(EN, &data, false);
    for body in [&waiting.text, &visible(&waiting)] {
        assert!(body.contains("Payment processing"));
        assert!(body.contains("View order"));
        assert!(!body.contains("Continue payment"));
    }
    data.link = None;
    data.action = PaymentAction::Pay;
    let expired = settings.render_mail(EN, &data, false);
    assert_eq!(HtmlPage::parse(&expired.html).all("a").len(), 0);
    for body in [&expired.text, &visible(&expired)] {
        assert!(!body.contains("Continue payment"));
        assert!(!body.contains("View order"));
        assert!(!body.contains("https://"));
    }
}
