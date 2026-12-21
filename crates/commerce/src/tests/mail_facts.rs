//! A later delivery must describe the purchase as it was made on the order site.

use laravel::mail::{self, Message};
use oxleaf::testing::TestApp;
use oxleaf::testing::seed::By;
use serde_json::json;

use super::ac_orders::{NL, add, confirmation, input, ok, order, place, publish, review};
use super::fixture;
use super::mail::{fail_payment, shop};
use super::order_quote::change_catalog;
use super::payment::{Guest, guest};
use crate::cart::checkout::FrozenLine;

async fn draft(app: &TestApp, title: &str) {
    app.seed()
        .save(
            "product.hoodie",
            NL,
            json!({"title":title}),
            By::User("user.ada"),
        )
        .await;
}

#[laravel::test]
async fn ac_mail_07_resends_keep_the_published_local_title_and_gross_line_at_placement() {
    let (app, mollie) = shop().await;
    let inbox = app.scope(async || mail::fake()).await;
    let ada = app.as_user("ada");
    let lists = ada
        .read_json("commerce_price_list_list", json!({"q":"retail"}))
        .await
        .expect("price lists");
    let retail = &lists["items"][0];
    ada.dispatch_json(
        "commerce_price_list_update",
        json!({
            "price_list":retail["id"], "base_version":retail["version"], "prices_include_tax":false
        }),
    )
    .await
    .expect("retail prices exclude VAT");

    let cookie = add(&app, NL, 2).await;
    let checked = ok(&review(&app, NL, &cookie, input()).await);
    draft(&app, "Warme trui").await;
    publish(&app, "leaf_publish", NL).await;
    draft(&app, "Geheim ontwerp").await;
    let receipt = ok(&place(&app, NL, &cookie, confirmation(&checked)).await);
    let number = receipt["number"].as_str().expect("number");
    let placed = order(&app, number).await;
    let line = &placed["lines"][0];
    assert_eq!(line["title"], "Warme trui");
    assert!(line.get("leaf_id").is_none());
    assert_eq!(line["quantity"], 2);
    assert_eq!(line["amount"], 3990);
    assert_eq!(placed["taxes"]["lines"][0]["gross"], 4828);

    draft(&app, "Nieuwe collectie").await;
    publish(&app, "leaf_publish", NL).await;
    change_catalog(&app).await;
    let buyer = Guest {
        order: placed.clone(),
        cookie,
        link: receipt["link"].as_str().unwrap().to_owned(),
    };
    fail_payment(&app, &mollie, &buyer).await;
    ada.dispatch_json(
        "commerce_order_mail_resend",
        json!({
            "order":placed["id"], "kind":"placed",
            "request_id":"f5996a39-01fd-439f-a35c-44f6410d82ac"
        }),
    )
    .await
    .expect("resend overview");

    let mails = inbox.sent::<Message>();
    assert_eq!(mails.len(), 2);
    for mail in mails {
        assert!(mail.has_to("guest@example.test"));
        assert_eq!(mail.subject(), format!("Bestelling {number}"));
        for body in [mail.text().expect("plain text"), mail.html().expect("HTML")] {
            for expected in [
                "2 × Warme trui",
                "HO-RED",
                "EUR 48,28",
                "PostNL",
                "EUR 4,95",
                "EUR 9,24",
                "EUR 53,23",
            ] {
                assert!(body.contains(expected), "missing {expected}");
            }
            for excluded in [
                "Hoodie",
                "Geheim ontwerp",
                "Nieuwe collectie",
                "CHANGED",
                "Changed delivery",
                "EUR 39,90",
            ] {
                assert!(!body.contains(excluded), "unexpected {excluded}");
            }
        }
    }
}

#[laravel::test]
async fn a_blank_published_title_leaves_only_the_sku_even_with_a_named_draft() {
    let (app, mollie) = shop().await;
    draft(&app, "   ").await;
    fixture::publish(&app, "product.hoodie", NL).await;
    draft(&app, "Geheim ontwerp").await;
    let purchase = guest(&app, NL).await;
    fail_payment(&app, &mollie, &purchase).await;
    assert!(purchase.order["lines"][0]["title"].is_null());
    let mails = app.mailbox();
    assert_eq!(mails.len(), 1);
    assert_eq!(mails[0].text.matches("HO-RED").count(), 1);
    for excluded in ["Geheim ontwerp", "Hoodie", "Trui"] {
        assert!(!mails[0].text.contains(excluded), "unexpected {excluded}");
    }
}

#[test]
fn lines_saved_before_titles_were_captured_remain_readable() {
    let saved = json!({
        "variant":"40dff22c-46c6-4e8c-82f6-587fbdf079ab", "sku":"HO-RED", "quantity":1,
        "unit_price":1995, "amount":1995, "prices_include_tax":true, "tax_category":"standard",
        "derivation":null
    });
    let line: FrozenLine = serde_json::from_value(saved.clone()).expect("legacy order line");
    assert_eq!(json!(line), saved);
}
