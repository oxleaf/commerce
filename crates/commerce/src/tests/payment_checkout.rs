//! Checkout offers only the gateways available on the order site for this exact total.

use std::collections::BTreeMap;

use laravel::http::client;
use oxleaf::action::ContentEvent as _;
use oxleaf::testing::{TestApp, TestResponse};
use serde_json::{Value, json};

use super::ac_cart::rows;
use super::ac_orders::{
    EN, NL, add, confirmation, input, ok, order, place, place_on, post, request, review, set_price,
    set_stock, shop, shop_with_key, shop_with_payments,
};
use super::{fixture, payment};
use crate::markets::CommerceSettings;
use crate::payments::{
    Amount, Mode, Payment, PaymentProvider, PaymentRequest, PaymentStatus, ProviderError, Refund,
    RefundRequest,
};

// A site can implement its own gateway without any dependency on the bundled provider.
pub(super) struct Local;

#[async_trait::async_trait]
impl PaymentProvider for Local {
    fn name(&self) -> &'static str {
        "local"
    }

    fn mode(&self) -> Mode {
        Mode::Test
    }

    fn credential_id(&self) -> String {
        "shop".to_owned()
    }

    async fn available(&self, amount: Amount) -> Result<bool, ProviderError> {
        assert!(!laravel::db::in_transaction().expect("connection"));
        Ok(amount.minor > 0)
    }

    async fn create(&self, request: &PaymentRequest) -> Result<Payment, ProviderError> {
        assert!(!laravel::db::in_transaction().expect("connection"));
        Ok(Payment {
            id: format!("local_{}", request.request_id),
            status: PaymentStatus::Open,
            amount: request.amount,
            reference: request.request_id,
            mode: self.mode(),
            checkout_url: Some("https://checkout.example.test/pay".to_owned()),
            cancelable: false,
            refundable: None,
            charged_back: 0,
            refunds: vec![],
        })
    }

    async fn get(&self, _: &str) -> Result<Payment, ProviderError> {
        Err(ProviderError::Unavailable)
    }

    async fn cancel(&self, _: &str) -> Result<Payment, ProviderError> {
        Err(ProviderError::Rejected)
    }

    async fn refund(&self, _: &RefundRequest) -> Result<Refund, ProviderError> {
        Err(ProviderError::Rejected)
    }
}

fn choose(handle: &str) -> Value {
    let mut details = input();
    details["gateway"] = json!(handle);
    details
}

fn conflict(response: &TestResponse, reason: &str) {
    assert_eq!(response.status, 409, "{}", response.text());
    assert_eq!(response.json()["error"]["reason"], reason);
    assert!(response.json().get("confirmation").is_none());
}

async fn editable(app: &TestApp, cookie: &str) {
    assert_eq!(rows(app, "commerce_orders").await, 0);
    assert_eq!(rows(app, "commerce_order_sequences").await, 0);
    let cart = ok(&request(app, EN, cookie, "GET", "", Value::Null).await);
    assert_eq!(cart["locked"], false);
    assert_eq!(cart["lines"][0]["quantity"], 1);
}

#[laravel::test]
async fn a_positive_total_requires_an_eligible_gateway_before_placement() {
    let app = shop_with_payments(|_| {}).await;
    let http = app
        .scope(async || client::fake().prevent_stray_requests())
        .await;
    let cookie = add(&app, EN, 1).await;
    conflict(
        &review(&app, EN, &cookie, input()).await,
        "payment_unavailable",
    );
    editable(&app, &cookie).await;
    http.assert_nothing_sent();
}

#[laravel::test]
async fn a_missing_key_disables_only_mollie() {
    let app = shop_with_key("", |c| {
        c.payment_provider(Local)
            .payment_gateways(EN, &["mollie"])
            .payment_gateways(NL, &["mollie", "local"]);
    })
    .await;
    let http = app
        .scope(async || client::fake().prevent_stray_requests())
        .await;
    let cookie = add(&app, EN, 1).await;
    conflict(
        &review(&app, EN, &cookie, input()).await,
        "payment_unavailable",
    );
    editable(&app, &cookie).await;
    let alternative = ok(&review(&app, NL, &cookie, input()).await);
    assert_eq!(alternative["gateway"], "local");
    http.assert_nothing_sent();
}

#[laravel::test]
async fn ac_pay_20_the_methods_lookup_needs_a_valid_cart_and_the_exact_amount() {
    let app = shop_with_payments(|c| {
        c.payment_provider(Local)
            .payment_gateways(EN, &["mollie"])
            .payment_gateways(NL, &["mollie", "local"]);
    })
    .await;
    let http = app
        .scope(async || {
            client::fake()
                .with(
                    "api.mollie.com/v2/methods*",
                    client::sequence()
                        .push(json!({"_embedded":{"methods":[]}}))
                        .push(client::failed_connection())
                        .push(503)
                        .push(json!({"_embedded":{"methods":[]}})),
                )
                .prevent_stray_requests()
        })
        .await;
    let cookie = add(&app, EN, 1).await;
    let mut invalid = input();
    invalid["email"] = json!("not-an-email");
    assert_eq!(review(&app, EN, &cookie, invalid).await.status, 422);
    assert_eq!(review(&app, EN, "", input()).await.status, 404);
    http.assert_nothing_sent();
    for _ in 0..2 {
        conflict(
            &review(&app, EN, &cookie, input()).await,
            "payment_unavailable",
        );
        editable(&app, &cookie).await;
    }
    let alternative = ok(&review(&app, NL, &cookie, input()).await);
    assert_eq!(alternative["gateway"], "local");
    conflict(
        &review(&app, NL, &cookie, choose("mollie")).await,
        "payment_unavailable",
    );
    http.assert_sent_count(4);
    for request in http.sent() {
        assert!(request.has_header("authorization", "Bearer test_checkout"));
        let url = client::reqwest::Url::parse(request.url()).expect("methods URL");
        let query: BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(query["amount[currency]"], "EUR");
        assert_eq!(query["amount[value]"], "24.90");
    }
    let red = fixture::variant_id(&app, "HO-RED").await;
    let edited = ok(&request(
        &app,
        EN,
        &cookie,
        "PATCH",
        &format!("/lines/{red}"),
        json!({"quantity": 2}),
    )
    .await);
    assert_eq!(edited["lines"][0]["quantity"], 2);
}

#[laravel::test]
async fn disabling_a_reviewed_gateway_preserves_the_cart_and_prior_notifications() {
    let app = shop_with_payments(|c| {
        c.payment_provider(Local).payment_gateways(EN, &["mollie"]);
    })
    .await;
    let mollie = payment::fake(&app).await;
    let cookie = add(&app, EN, 1).await;
    let reviewed = ok(&review(&app, EN, &cookie, input()).await);
    let earlier = payment::guest(&app, EN).await;
    ok(&payment::start(&app, &earlier.link, json!({})).await);
    let mut disabled = (*app.resolve::<CommerceSettings>()).clone();
    disabled
        .gateways
        .sites
        .insert(EN.to_owned(), vec!["local".to_owned()]);
    app.app().swap(disabled);
    let sent = mollie.http.sent().len();
    conflict(
        &place(&app, EN, &cookie, confirmation(&reviewed)).await,
        "payment_unavailable",
    );
    conflict(
        &review(&app, EN, &cookie, choose("mollie")).await,
        "payment_unavailable",
    );
    assert_eq!(mollie.http.sent().len(), sent);
    let current = ok(&request(&app, EN, &cookie, "GET", "", Value::Null).await);
    assert_eq!(current["locked"], false);
    assert_eq!(current["lines"][0]["quantity"], 1);
    let second = place_on(&app, EN, &cookie, input()).await;
    assert_eq!(second["number"], "ORD-2612002");

    mollie.status(&mollie.id(), "paid");
    assert_eq!(
        payment::webhook(&app, &mollie.attempt(), &mollie.id())
            .await
            .status,
        200
    );
    assert_eq!(order(&app, "ORD-2612001").await["status"], "paid");
}

#[laravel::test]
async fn a_single_gateway_is_automatic_and_an_unknown_one_cannot_replace_it() {
    let app = shop().await;
    let cookie = add(&app, EN, 1).await;
    let checked = ok(&review(&app, EN, &cookie, input()).await);
    assert_eq!(checked["gateway"], "local");
    let details = choose("absent");
    conflict(
        &review(&app, EN, &cookie, details).await,
        "payment_unavailable",
    );
    editable(&app, &cookie).await;
}

#[laravel::test]
async fn ac_pay_21_a_choice_is_site_bound_until_the_attempt_definitively_fails() {
    let app = shop_with_payments(|c| {
        c.payment_provider(Local)
            .payment_gateways(EN, &["mollie", "local"])
            .payment_gateways(NL, &["mollie"]);
    })
    .await;
    let mollie = payment::fake(&app).await;
    let cookie = add(&app, EN, 1).await;
    let dutch = ok(&review(&app, NL, &cookie, input()).await);
    assert_eq!(dutch["gateway"], "mollie");
    conflict(
        &review(&app, NL, &cookie, choose("local")).await,
        "payment_unavailable",
    );
    let options = review(&app, EN, &cookie, input()).await;
    conflict(&options, "gateway_required");
    assert_eq!(
        options.json()["error"]["details"]["gateways"],
        json!(["mollie", "local"])
    );
    let checked = ok(&review(&app, EN, &cookie, choose("mollie")).await);
    assert_eq!(checked["gateway"], "mollie");
    let substitution = post(
        &app,
        EN,
        &cookie,
        "orders",
        json!({
            "confirmation":confirmation(&checked),"gateway":"local"
        }),
    )
    .await;
    assert_eq!(substitution.status, 400);
    editable(&app, &cookie).await;
    let placed = ok(&place(&app, EN, &cookie, confirmation(&checked)).await);
    let link = placed["link"].as_str().expect("signed order");
    assert_eq!(
        payment::start(&app, link, json!({"gateway":"local"}))
            .await
            .status,
        409
    );
    assert_eq!(rows(&app, "commerce_payments").await, 0);
    ok(&payment::start(&app, link, json!({})).await);
    mollie.status(&mollie.id(), "failed");
    assert_eq!(
        payment::webhook(&app, &mollie.attempt(), &mollie.id())
            .await
            .status,
        200
    );
    let switched = ok(&payment::start(&app, link, json!({"gateway":"local"})).await);
    assert_eq!(
        switched["checkout_url"],
        "https://checkout.example.test/pay"
    );
    let original = order(&app, "ORD-2612001").await;
    assert_eq!(original["gateway"], "mollie");
    let payments = app
        .as_user("ada")
        .read_json("commerce_payment_list", json!({"order":original["id"]}))
        .await
        .expect("attempts");
    assert_eq!(payments["total"], 2);
    let attempts = payments["items"].as_array().expect("items");
    for (handle, status) in [("mollie", "failed"), ("local", "open")] {
        assert!(attempts.iter().any(|attempt| attempt["gateway"] == handle
            && attempt["status"] == status
            && attempt["amount"] == 2490
            && attempt["currency"] == "EUR"));
    }
    assert_eq!(rows(&app, "commerce_orders").await, 1);
}

#[laravel::test]
async fn ac_pay_23_free_pickup_settles_once_without_a_gateway_even_on_concurrent_replay() {
    let app = shop_with_payments(|_| {}).await;
    let http = app
        .scope(async || client::fake().prevent_stray_requests())
        .await;
    set_price(&app, 0).await;
    set_stock(&app, json!(3)).await;
    let cookie = add(&app, EN, 1).await;
    let mut details = input();
    details["shipping_method"] = json!("pickup");
    let checked = ok(&review(&app, EN, &cookie, details).await);
    assert_eq!(checked["gross"], 0);
    assert!(checked["gateway"].is_null());
    let confirmation = confirmation(&checked);
    let submit = || Box::pin(place(&app, EN, &cookie, confirmation));
    let (first, retry) = laravel::task::join!(submit(), submit());
    let placed = ok(&first);
    assert_eq!(ok(&retry), placed);
    assert_eq!(ok(&submit().await), placed);
    assert_eq!(placed["status"], "paid");
    assert_eq!(placed["no_payment_required"], true);
    let link = placed["link"].as_str().expect("receipt");
    assert_eq!(payment::start(&app, link, json!({})).await.status, 409);
    assert_eq!(placed["number"], "ORD-2612001");
    let detail = order(&app, "ORD-2612001").await;
    assert_eq!(detail["no_payment_required"], true);
    assert!(detail["gateway"].is_null());
    assert!(detail["payment_id"].is_null());
    assert_eq!(rows(&app, "commerce_orders").await, 1);
    assert_eq!(rows(&app, "commerce_payments").await, 0);
    assert_eq!(rows(&app, "commerce_refunds").await, 0);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
    assert_eq!(payment::stock(&app).await, 2);
    let events: Vec<_> = app
        .events()
        .into_iter()
        .filter(|event| matches!(event.name(), "OrderPlaced" | "OrderPaid"))
        .map(|event| (event.name(), event.to_json()["order"].clone()))
        .collect();
    assert_eq!(
        events,
        [
            ("OrderPlaced", detail["id"].clone()),
            ("OrderPaid", detail["id"].clone())
        ]
    );
    http.assert_nothing_sent();
}

#[laravel::test]
async fn zero_totals_skip_even_an_enabled_provider() {
    let (app, mollie) = payment::shop().await;
    set_price(&app, 0).await;
    let cookie = add(&app, EN, 1).await;
    let mut details = input();
    details["shipping_method"] = json!("pickup");
    let placed = place_on(&app, EN, &cookie, details).await;
    assert_eq!(placed["no_payment_required"], true);
    mollie.http.assert_nothing_sent();
}

#[laravel::test]
async fn free_goods_still_require_a_gateway_for_paid_shipping() {
    let app = shop_with_payments(|_| {}).await;
    let http = app
        .scope(async || client::fake().prevent_stray_requests())
        .await;
    set_price(&app, 0).await;
    let cookie = add(&app, EN, 1).await;
    conflict(
        &review(&app, EN, &cookie, input()).await,
        "payment_unavailable",
    );
    editable(&app, &cookie).await;
    http.assert_nothing_sent();
}

#[laravel::test]
async fn shipping_alone_is_a_real_charge() {
    let (app, mollie) = payment::shop().await;
    set_price(&app, 0).await;
    let guest = payment::guest(&app, EN).await;
    assert_eq!(guest.order["gross"], 495);
    assert_eq!(guest.order["status"], "awaiting_payment");
    ok(&payment::start(&app, &guest.link, json!({})).await);
    mollie.http.assert_sent(|request| {
        request.data()["amount"] == json!({"currency":"EUR","value":"4.95"})
    });
}

#[test]
fn a_site_can_enable_only_registered_gateways_once_each() {
    let checked = |handles: &[&str]| {
        let mut builder = crate::CommerceBuilder::default();
        builder
            .market(fixture::eu())
            .payment_provider(Local)
            .payment_gateways(EN, handles);
        crate::markets::check(&builder, &[], &[EN, NL])
    };
    assert!(checked(&["mollie", "local"]).is_ok());
    assert_eq!(
        checked(&["local", "local"])
            .expect_err("duplicate gateway")
            .to_string(),
        "oxleaf-commerce: site demo-en names the payment gateway local twice"
    );
    assert_eq!(
        checked(&["other"])
            .expect_err("unregistered gateway")
            .to_string(),
        "oxleaf-commerce: site demo-en names the unknown payment gateway other"
    );
    let mut builder = crate::CommerceBuilder::default();
    builder.payment_provider(Local).payment_provider(Local);
    assert!(crate::markets::check(&builder, &[], &[]).is_err());
    let mut unknown_site = crate::CommerceBuilder::default();
    unknown_site.payment_gateways("absent", &["mollie"]);
    assert!(crate::markets::check(&unknown_site, &[], &[EN, NL]).is_err());
}

#[test]
fn return_paths_are_local_to_each_configured_site() {
    let mut builder = crate::CommerceBuilder::default();
    builder
        .market(fixture::eu())
        .payment_return_path(NL, "/bestelling/bedankt/");
    let settings = crate::markets::check(&builder, &[], &[EN, NL]).expect("safe return path");
    assert_eq!(settings.payment_return_path(EN), "/");
    assert_eq!(settings.payment_return_path(NL), "/bestelling/bedankt/");
    builder.payment_return_path(EN, "/");
    assert!(crate::markets::check(&builder, &[], &[EN, NL]).is_ok());
    builder.payment_return_path("absent", "/");
    assert!(crate::markets::check(&builder, &[], &[EN, NL]).is_err());
}
