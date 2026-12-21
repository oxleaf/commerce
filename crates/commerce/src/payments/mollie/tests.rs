use super::*;
use crate::tests::fixture;
use laravel::http::client;
use oxleaf_money::Currency;
use serde_json::json;

#[test]
fn ac_pay_02_currency_exponents_preserve_exact_minor_units_both_ways() {
    for (code, minor, value) in [
        ("EUR", 2490, "24.90"),
        ("EUR", 1, "0.01"),
        ("JPY", 2490, "2490"),
        ("KWD", 1, "0.001"),
        ("EUR", i64::MAX, "92233720368547758.07"),
    ] {
        let amount = Amount::new(minor, Currency::from_code(code).expect("a currency"));
        let wire = json!({"currency": code, "value": value});
        assert_eq!(json!(WireAmount::from(amount)), wire);
        let received: WireAmount = serde_json::from_value(wire).expect("an amount");
        assert_eq!(received.amount(), Ok(amount));
    }
}

#[test]
fn an_invalid_charge_cannot_be_read_as_whole_minor_units() {
    for value in [
        "24.901",
        "24.900",
        "24,90",
        "24_90",
        "2.49e1",
        "+24.90",
        "-24.90",
        "24.",
        ".90",
        " 24.90",
        "92233720368547758.08",
        "9999999999999999999999",
        "",
    ] {
        let wire = WireAmount {
            currency: Currency::from_code("EUR").expect("EUR"),
            value: value.to_owned(),
        };
        assert_eq!(
            wire.amount(),
            Err(ProviderError::InvalidResponse),
            "{value}"
        );
    }
}

#[test]
fn a_profile_identifies_its_mode_and_credential_without_revealing_the_key() {
    for key in ["", "test_", "live_", "other_example", "test_example\n"] {
        assert!(Mollie::new(key).is_none());
    }
    let test = Mollie::new("test_example").expect("test profile");
    let live = Mollie::new("live_example").expect("live prefix only");
    assert_eq!(test.mode(), Mode::Test);
    assert_eq!(live.mode(), Mode::Live);
    assert_eq!(test.credential_id(), digest("test_example"));
    assert_ne!(test.credential_id(), live.credential_id());
    assert!(!format!("{:?}", test.api).contains("test_example"));
}

fn payment_request() -> PaymentRequest {
    PaymentRequest {
        request_id: Uuid::new_v4(),
        number: "SHOP-101".into(),
        amount: Amount::new(2490, Currency::from_code("EUR").expect("EUR")),
        return_url: "https://shop.example/nl/thanks".into(),
        webhook_url: "https://shop.example/commerce/payments/mollie/webhook".into(),
    }
}

fn payment(reference: Uuid) -> serde_json::Value {
    json!({
        "id": "tr_example",
        "mode": "test",
        "status": "open",
        "amount": {"currency":"EUR","value":"24.90"},
        "metadata": {"attempt":reference},
        "_links": {"checkout":{"href":"https://www.mollie.com/checkout/example"}}
    })
}

#[laravel::test]
async fn a_response_must_match_the_requested_charge_and_attempt() {
    let app = fixture::catalog().await;
    app.scope(async || {
        let request = payment_request();
        let mollie = Mollie::new("test_example").expect("test profile");
        for (field, invalid) in [
            ("amount", json!({"currency":"USD","value":"24.90"})),
            ("amount", json!({"currency":"EUR","value":"24.91"})),
            ("amount", json!({"currency":"EUR","value":24.90})),
            ("mode", json!("live")),
            ("metadata", json!({"attempt":Uuid::new_v4()})),
            ("_links", json!({"checkout":{"href":"javascript:alert(1)"}})),
            (
                "_links",
                json!({"checkout":{"href":"https://www.mollie.com@other.example/"}}),
            ),
            (
                "_links",
                json!({"checkout":{"href":"https://www.mollie.com.other.example/"}}),
            ),
        ] {
            let mut response = payment(request.request_id);
            response[field] = invalid;
            let http = client::fake()
                .with("https://api.mollie.com/v2/payments", response)
                .prevent_stray_requests();
            assert_eq!(
                mollie.create(&request).await,
                Err(ProviderError::InvalidResponse)
            );
            http.assert_sent_count(1);
        }
    })
    .await;
}

#[laravel::test]
async fn only_a_definitive_rejection_releases_a_request_and_errors_stay_private() {
    let app = fixture::catalog().await;
    app.scope(async || {
        let request = payment_request();
        let mollie = Mollie::new("test_secret").expect("test profile");
        let http = client::fake()
            .with(
                "https://api.mollie.com/v2/payments",
                client::sequence()
                    .push(
                        client::response()
                            .status(422)
                            .body("secret from the provider"),
                    )
                    .push(client::failed_connection())
                    .push(409)
                    .push(503)
                    .push(
                        client::response()
                            .status(307)
                            .header("Location", "https://other.example/"),
                    )
                    .push("unreadable secret response"),
            )
            .prevent_stray_requests();
        for expected in [
            ProviderError::Rejected,
            ProviderError::Unavailable,
            ProviderError::Unavailable,
            ProviderError::Unavailable,
            ProviderError::Unavailable,
            ProviderError::InvalidResponse,
        ] {
            let error = mollie
                .create(&request)
                .await
                .expect_err("the request failed");
            assert_eq!(error, expected);
            assert!(!format!("{error} {error:?}").contains("secret"));
        }
        http.assert_sent_count(6);
    })
    .await;
}

#[laravel::test]
async fn an_id_cannot_change_the_authenticated_endpoint() {
    let app = fixture::catalog().await;
    app.scope(async || {
        let http = client::fake().prevent_stray_requests();
        let mollie = Mollie::new("test_example").expect("test profile");
        for id in [
            "",
            "tr_",
            "tr_/../../../",
            "tr_a?x",
            "tr_a%2fb",
            "https://evil.example/",
        ] {
            assert!(mollie.get(id).await.is_err());
            assert!(mollie.cancel(id).await.is_err());
        }
        http.assert_nothing_sent();
    })
    .await;
}

#[laravel::test]
async fn the_methods_query_uses_the_exact_charge_and_requires_a_usable_method() {
    let app = fixture::catalog().await;
    app.scope(async || {
        let amount = payment_request().amount;
        let mollie = Mollie::new("test_example").expect("test profile");
        let http = client::fake()
            .with("https://api.mollie.com/v2/methods?*", client::sequence()
                .push(json!({"_embedded":{"methods":[{"id":"ideal"}]}}))
                .push(json!({"_embedded":{"methods":[]}}))
                .push(json!({"_embedded":{"methods":[{}]}})))
            .prevent_stray_requests();
        assert_eq!(mollie.available(amount).await, Ok(true));
        assert_eq!(mollie.available(amount).await, Ok(false));
        assert_eq!(mollie.available(amount).await, Err(ProviderError::InvalidResponse));
        http.assert_sent_count(3);
        http.assert_sent(|request| {
            request.method() == "GET"
                && request.has_header("authorization", "Bearer test_example")
                && request.url() == "https://api.mollie.com/v2/methods?amount%5Bcurrency%5D=EUR&amount%5Bvalue%5D=24.90"
        });
    })
    .await;
}

#[laravel::test]
async fn refunded_amounts_must_belong_to_the_same_payment_and_currency() {
    let app = fixture::catalog().await;
    app.scope(async || {
        let reference = Uuid::new_v4();
        let mollie = Mollie::new("test_example").expect("test profile");
        let mut response = payment(reference);
        response["status"] = json!("paid");
        response["amountRemaining"] = json!({"currency":"EUR","value":"19.95"});
        response["amountChargedBack"] = json!({"currency":"EUR","value":"0.40"});
        response["_embedded"] = json!({"refunds":[{
            "id":"re_example","paymentId":"tr_example","status":"refunded",
            "amount":{"currency":"EUR","value":"4.95"},"metadata":{"dashboard":true}
        }]});
        let mut wrong_payment = response.clone();
        wrong_payment["_embedded"]["refunds"][0]["paymentId"] = json!("tr_another");
        let mut wrong_currency = response.clone();
        wrong_currency["_embedded"]["refunds"][0]["amount"]["currency"] = json!("USD");
        let mut wrong_limit = response.clone();
        wrong_limit["amountRemaining"]["currency"] = json!("USD");
        let mut wrong_mode = response.clone();
        wrong_mode["_embedded"]["refunds"][0]["mode"] = json!("live");
        let http = client::fake()
            .with(
                "https://api.mollie.com/v2/payments/tr_example?embed=refunds",
                client::sequence()
                    .push(response)
                    .push(wrong_payment)
                    .push(wrong_currency)
                    .push(wrong_mode)
                    .push(wrong_limit),
            )
            .prevent_stray_requests();
        let value = mollie.get("tr_example").await.expect("verified payment");
        assert_eq!(value.refundable, Some(1995));
        assert_eq!(value.charged_back, 40);
        assert_eq!(value.refunds.len(), 1);
        assert_eq!(value.refunds[0].reference, None);
        assert_eq!(value.refunds[0].amount.minor, 495);
        assert_eq!(value.checkout_url, None);
        for _ in 0..4 {
            assert_eq!(
                mollie.get("tr_example").await,
                Err(ProviderError::InvalidResponse)
            );
        }
        http.assert_sent_count(5);
    })
    .await;
}
