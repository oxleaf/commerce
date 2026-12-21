//! Checkout addresses, the VIES boundary and the effect of a check on the order.

use laravel::http::{Method, client};
use oxleaf::testing::{TestApp, TestResponse};
use serde_json::{Value, json};

use super::ac_cart::rows;
use super::ac_orders::{EN, add, input, ok, order, place, review, seed_hoodie, shop};
use super::fixture;

const VIES: &str = "https://ec.europa.eu/taxation_customs/vies/rest-api/check-vat-number";

async fn fake(app: &TestApp, response: impl Into<client::FakeHandler>) -> client::HttpFake {
    app.scope(async || client::fake().with(VIES, response).prevent_stray_requests())
        .await
}

/// A successful VIES check of the number in the request, with provider-only details.
pub(crate) async fn fake_valid(app: &TestApp) -> client::HttpFake {
    fake(app, |request: &client::Request| {
        let data = request.data();
        json!({
            "countryCode":data["countryCode"],"vatNumber":data["vatNumber"],"valid":true,
            "name":"Name from the register","address":"Address from the register"
        })
    })
    .await
}

/// The same shipping and billing address in Germany, with a VAT number.
pub(crate) fn german() -> Value {
    let mut details = input();
    details["billing"]["country"] = json!("DE");
    details["billing"]["company"] = json!("Example GmbH");
    details["billing"]["postal_code"] = json!("01234");
    details["billing"]["city"] = json!("Dresden");
    details["billing"]["region"] = Value::Null;
    details["shipping_method"] = json!("dhl-eu");
    details["vat_number"] = json!("DE123456789");
    details
}

fn problem(response: &TestResponse, path: &str) -> Value {
    assert_eq!(response.status, 422, "{}", response.text());
    let body = response.json();
    body["error"]["problems"]
        .as_array()
        .expect("problems")
        .iter()
        .find(|problem| problem["path"] == path)
        .unwrap_or_else(|| panic!("missing problem at {path}: {body}"))["key"]
        .clone()
}

async fn placed_detail(app: &TestApp, cookie: &str, checked: &Value) -> Value {
    let confirmation = checked["confirmation"]
        .as_str()
        .expect("checkout confirmation");
    let placed = ok(&place(app, EN, cookie, confirmation).await);
    order(app, placed["number"].as_str().expect("order number")).await
}

#[laravel::test]
async fn ac_order_02_required_contact_fields_and_optional_text_are_checked_before_placement() {
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    let mut missing = input();
    missing.as_object_mut().unwrap().remove("email");
    assert_eq!(
        problem(&review(&app, EN, &cookie, missing).await, "email"),
        "validation.required"
    );
    let mut invalid = input();
    invalid["email"] = json!("no-address");
    assert_eq!(
        problem(&review(&app, EN, &cookie, invalid).await, "email"),
        "validation.email"
    );
    for field in ["name", "line1", "postal_code"] {
        let mut details = input();
        if field == "name" {
            details["billing"][field] = json!("    ");
        } else {
            details["billing"].as_object_mut().unwrap().remove(field);
        }
        let failure = review(&app, EN, &cookie, details).await;
        assert_eq!(
            problem(&failure, &format!("billing.{field}")),
            "validation.required"
        );
    }
    assert_eq!(rows(&app, "commerce_orders").await, 0);
    let mut details = input();
    details.as_object_mut().unwrap().remove("phone");
    details["billing"].as_object_mut().unwrap().remove("line2");
    ok(&review(&app, EN, &cookie, details.clone()).await);
    details["phone"] = json!(" +31 06 00123456 ");
    details["billing"]["postal_code"] = json!(" 0123 AB ");
    let checked = ok(&review(&app, EN, &cookie, details).await);
    let detail = placed_detail(&app, &cookie, &checked).await;
    assert_eq!(detail["billing"]["postal_code"], "0123 AB");
    assert_eq!(detail["shipping"]["postal_code"], "0123 AB");
    assert_eq!(detail["phone"], "+31 06 00123456");
}

#[laravel::test]
async fn ac_order_03_separate_delivery_drives_shipping_and_tax_and_must_be_complete() {
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    for invalid in [
        json!({"extra":true}),
        json!(["Name", "Street", "Code", "City", "NL"]),
    ] {
        let mut malformed = input();
        malformed["billing"] = invalid;
        assert_eq!(review(&app, EN, &cookie, malformed).await.status, 400);
    }
    let mut details = input();
    details["shipping"] = german()["billing"].clone();
    problem(
        &review(&app, EN, &cookie, details.clone()).await,
        "shipping",
    );
    details["same_as_billing"] = json!(false);
    details["shipping_method"] = json!("dhl-eu");
    let mut incomplete = details.clone();
    incomplete["shipping"] = Value::Null;
    problem(&review(&app, EN, &cookie, incomplete).await, "shipping");
    let mut other = details.clone();
    other["shipping"]["city"] = json!(" ");
    problem(&review(&app, EN, &cookie, other).await, "shipping.city");
    let mut region = details.clone();
    region["shipping"]["region"] = json!("NL-OV");
    problem(&review(&app, EN, &cookie, region).await, "shipping.region");
    assert_eq!(rows(&app, "commerce_orders").await, 0);
    let checked = ok(&review(&app, EN, &cookie, details).await);
    assert_eq!(
        json!([checked["net"], checked["tax"], checked["gross"]]),
        json!([2389, 454, 2843])
    );
    let detail = placed_detail(&app, &cookie, &checked).await;
    assert_eq!(detail["billing"]["country"], "NL");
    assert_eq!(detail["shipping"]["country"], "DE");
}

#[laravel::test]
async fn ac_order_07_vies_receives_only_the_number_and_cross_border_vat_awaits_review() {
    let app = shop().await;
    let http = fake_valid(&app).await;
    let cookie = add(&app, EN, 1).await;
    let consumer = ok(&review(&app, EN, &cookie, input()).await);
    assert_eq!(consumer["vat_unverified"], false);
    assert_eq!(consumer["vat_review"], Value::Null);
    http.assert_nothing_sent();
    let mut details = german();
    details["vat_number"] = json!(" de012345678 ");
    let checked = ok(&review(&app, EN, &cookie, details).await);
    http.assert_sent_count(1);
    http.assert_sent(|request| {
        request.method() == Method::POST
            && request.url() == VIES
            && request.data() == json!({"countryCode":"DE","vatNumber":"012345678"})
    });
    assert_eq!(
        json!([checked["net"], checked["tax"], checked["gross"]]),
        json!([2389, 454, 2843])
    );
    assert_eq!(checked["vat_review"], "pending");
    assert_eq!(checked["vat_unverified"], false);
    let detail = placed_detail(&app, &cookie, &checked).await;
    http.assert_sent_count(1);
    assert_eq!(detail["vat_number"], "DE012345678");
    assert_eq!(detail["vat_status"], "valid");
    assert_eq!(detail["vat_review"], "pending");
    for data in [checked, detail] {
        assert!(!data.to_string().contains("from the register"));
    }
}

#[laravel::test]
async fn ac_order_08_a_domestic_number_keeps_vat_and_invalid_input_does_not_call_vies() {
    let app = shop().await;
    let http = fake(
        &app,
        client::sequence()
            .push(json!({"countryCode":"NL","vatNumber":"123456789B01","valid":true}))
            .push(json!({"countryCode":"NL","vatNumber":"123456789B02","valid":false})),
    )
    .await;
    let cookie = add(&app, EN, 1).await;
    let mut details = input();
    for invalid in [
        "1234",
        "XX123456789",
        "NL12!3",
        "DE123",
        "DE12345678X",
        "XI1A",
        "XI12345678A",
        "XIGD1234",
    ] {
        details["vat_number"] = json!(invalid);
        let failure = review(&app, EN, &cookie, details.clone()).await;
        problem(&failure, "vat_number");
    }
    http.assert_nothing_sent();
    details["vat_number"] = json!("NL123456789B01");
    let domestic = ok(&review(&app, EN, &cookie, details.clone()).await);
    assert_eq!(domestic["tax"], 432);
    assert_eq!(domestic["gross"], 2490);
    assert_eq!(domestic["vat_review"], Value::Null);
    assert_eq!(domestic["vat_unverified"], false);
    details["vat_number"] = json!("NL123456789B02");
    let failure = review(&app, EN, &cookie, details).await;
    assert_eq!(
        problem(&failure, "vat_number"),
        "commerce.checkout.vatInvalid"
    );
    http.assert_sent_count(2);
    assert_eq!(rows(&app, "commerce_orders").await, 0);
}

#[laravel::test]
async fn ac_order_09_failed_or_mismatched_checks_keep_the_warning_and_tax_on_the_order() {
    let app = shop().await;
    let responses = client::sequence()
        .push(client::failed_connection())
        .push(json!({"actionSucceed": false, "errorWrappers": [{"error": "TIMEOUT"}]}))
        .push(503)
        .push(json!({"countryCode": "DE", "vatNumber": "987654321", "valid": true}))
        .push(json!({
            "countryCode": "DE", "vatNumber": "123456789", "valid": true, "actionSucceed": false
        }))
        .push(json!(["DE", "123456789", true, true, []]))
        .push("not JSON");
    let http = fake(&app, responses).await;
    for _ in 0..7 {
        let cookie = add(&app, EN, 1).await;
        let checked = ok(&review(&app, EN, &cookie, german()).await);
        assert_eq!(checked["vat_unverified"], true);
        assert_eq!(checked["vat_review"], "pending");
        assert_eq!(checked["tax"], 454);
        assert_eq!(checked["gross"], 2843);
        let detail = placed_detail(&app, &cookie, &checked).await;
        assert_eq!(detail["vat_unverified"], true);
        assert_eq!(detail["vat_status"], "unverified");
        assert_eq!(detail["vat_review"], "pending");
        assert_eq!(detail["vat_checked_at"], fixture::STOREFRONT_NOW);
        assert_eq!(detail["tax"], 454);
        assert_eq!(detail["gross"], 2843);
    }
    http.assert_sent_count(7);
}

#[laravel::test]
async fn ac_order_22_a_third_member_state_number_triggers_review_and_a_domestic_number_does_not() {
    let app = shop().await;
    let http = fake(
        &app,
        client::sequence()
            .push(json!({"countryCode":"BE","vatNumber":"0123456789","valid":true}))
            .push(json!({"countryCode":"NL","vatNumber":"123456789B01","valid":true}))
            .push(json!({"countryCode":"BE","vatNumber":"0123456789","valid":false})),
    )
    .await;
    let cookie = add(&app, EN, 1).await;
    let mut details = german();
    details["vat_number"] = json!("BE0123456789");
    let third = ok(&review(&app, EN, &cookie, details.clone()).await);
    assert_eq!(third["vat_review"], "pending");
    assert_eq!(third["tax"], 454);
    details["vat_number"] = json!("NL123456789B01");
    let origin = ok(&review(&app, EN, &cookie, details.clone()).await);
    assert_eq!(origin["vat_review"], Value::Null);
    assert_eq!(origin["tax"], 454);
    details["vat_number"] = json!("BE0123456789");
    let invalid = review(&app, EN, &cookie, details).await;
    problem(&invalid, "vat_number");
    http.assert_sent_count(3);
    assert_eq!(rows(&app, "commerce_orders").await, 0);
}

#[laravel::test]
async fn ac_order_25_both_countries_and_tax_origin_are_checked_before_vies() {
    let app = shop().await;
    let http = fake_valid(&app).await;
    let cookie = add(&app, EN, 1).await;
    let mut details = german();
    details["billing"]["country"] = json!("FR");
    details["same_as_billing"] = json!(false);
    details["shipping"] = input()["billing"].clone();
    details["shipping_method"] = json!("postnl");
    let failure = review(&app, EN, &cookie, details).await;
    problem(&failure, "billing.country");
    http.assert_nothing_sent();
    assert_eq!(rows(&app, "commerce_orders").await, 0);

    let unconfigured = fixture::storefront_booted(fixture::builder(|c| {
        fixture::configure_taxes_with(c, fixture::eu().countries(&["NL", "BE", "DE", "US"]));
    }))
    .await;
    seed_hoodie(&unconfigured).await;
    fixture::tax_zones(&unconfigured).await;
    fixture::create_shipping_methods(&unconfigured).await;
    let no_origin = fake_valid(&unconfigured).await;
    let cookie = add(&unconfigured, EN, 1).await;
    let mut details = input();
    details["vat_number"] = json!("NL123456789B01");
    let failure = review(&unconfigured, EN, &cookie, details).await;
    assert_eq!(problem(&failure, "market"), "commerce.tax.noOrigin");
    no_origin.assert_nothing_sent();
    assert_eq!(rows(&unconfigured, "commerce_orders").await, 0);
}

fn origin(app: &TestApp, country: &str) {
    let mut builder = crate::CommerceBuilder::default();
    fixture::configure_taxes_with(
        &mut builder,
        fixture::eu().tax_origin(country).countries(&["NL", "DE"]),
    );
    super::ac_orders::local_payments(&mut builder);
    let settings = crate::markets::check(&builder, &["product"], &[EN, "demo-nl"])
        .expect("a new dispatch country");
    app.app().swap(settings);
}

#[laravel::test]
async fn placement_rechecks_vat_review_after_the_tax_origin_changes_without_a_second_vies_call() {
    for (before, after, number, was_pending, pending) in [
        ("NL", "DE", "DE123456789", json!("pending"), Value::Null),
        ("DE", "NL", "DE123456789", Value::Null, json!("pending")),
        // NL and BE both have a 21% standard rate. The review flag changes on its own.
        ("BE", "NL", "BE0123456789", Value::Null, json!("pending")),
    ] {
        let app = shop().await;
        let http = fake_valid(&app).await;
        let cookie = add(&app, EN, 1).await;
        origin(&app, before);
        let mut details = german();
        details["vat_number"] = json!(number);
        let checked = ok(&review(&app, EN, &cookie, details.clone()).await);
        assert_eq!(checked.get("vat_review"), Some(&was_pending));
        origin(&app, after);
        let changed = place(
            &app,
            EN,
            &cookie,
            checked["confirmation"].as_str().expect("confirmation"),
        )
        .await;
        assert_eq!(changed.status, 409, "{}", changed.text());
        let next = &changed.json()["error"]["details"]["after"];
        assert_eq!(
            next.get("vat_review"),
            Some(&pending),
            "{before} to {after}"
        );
        assert!(next.get("confirmation").is_none());
        assert_eq!(rows(&app, "commerce_orders").await, 0);
        http.assert_sent_count(1);
        if before == "BE" {
            assert_eq!(next["gross"], checked["gross"]);
        }
        let fresh = ok(&review(&app, EN, &cookie, details).await);
        assert_eq!(fresh.get("vat_review"), Some(&pending));
        let stored = placed_detail(&app, &cookie, &fresh).await;
        assert_eq!(
            stored.get("vat_review"),
            Some(&pending),
            "{before} to {after}"
        );
        assert_eq!(stored["vat_status"], "valid");
        assert_eq!(stored["vat_checked_at"], fixture::STOREFRONT_NOW);
        http.assert_sent_count(2);
    }
}

#[laravel::test]
async fn the_delivery_region_distinguishes_eu_vat_exceptions_for_goods() {
    let app = shop().await;
    let http = fake_valid(&app).await;
    let mut builder = crate::CommerceBuilder::default();
    builder.market(
        fixture::eu()
            .tax_origin("NL")
            .countries(&["ES", "FI", "GB", "DE", "FR", "GR"]),
    );
    let settings =
        crate::markets::check(&builder, &[], &[EN, "demo-nl"]).expect("served countries");
    let market = settings.market("eu").expect("market");
    for (country, region, pending) in [
        ("ES", Some("ES-CN"), false),
        ("ES", Some("ES-GC"), false),
        ("ES", Some("ES-TF"), false),
        ("FR", Some("FR-971"), false),
        ("FR", Some("FR-GP"), false),
        ("FR", Some("FR-75"), true),
        ("GR", Some("GR-69"), false),
        ("GB", Some("GB-BFS"), true),
        ("GB", Some("GB-ENG"), false),
        ("ES", Some("ES-CE"), false),
        ("ES", Some("ES-ML"), false),
        ("FI", Some("FI-01"), false),
        ("ES", Some("ES-MD"), true),
        ("FI", Some("FI-18"), true),
        ("GB", Some("GB-NIR"), true),
        ("GB", None, true),
    ] {
        let mut details = german();
        details["same_as_billing"] = json!(false);
        details["shipping"] = input()["billing"].clone();
        details["shipping"]["country"] = json!(country);
        details["shipping"]["region"] = json!(region);
        let checkout: crate::orders::input::CheckoutInput =
            serde_json::from_value(details).expect("checkout");
        checkout.validate(market).expect("a delivery address");
        let vat = app
            .scope(async || checkout.verify(market).await)
            .await
            .expect("verified");
        assert_eq!(vat.status, crate::orders::vies::VatStatus::Valid);
        assert_eq!(vat.pending, pending, "destination {country} {region:?}");
    }
    http.assert_sent_count(16);
}
