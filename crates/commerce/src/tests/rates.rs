//! The exchange-rate writes and the rate list (spec `catalog.md` 8, 11 and 12), on the `catalog`
//! fixture.

use laravel::time::Timestamp;
use oxleaf::action::ErrorKind;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use oxleaf_money::Currency;

use super::fixture::{self, dispatch, run_op};
use crate::fx::{ObservedRate, ProviderError, RateProvider};
use crate::ops::decode::decode;
use crate::rates::actions::{ClearExchangeRate, SetExchangeRate};
use crate::rates::import::ImportExchangeRates;
use crate::rates::reads::ExchangeRateList;
use crate::rates::store_provider_rates;

fn json_of(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("serializes")
}

fn at(text: &str) -> Timestamp {
    text.parse().expect("a time")
}

/// The items of `commerce_exchange_rate_list` for `input`, without their observations unless
/// asked for.
async fn rates(app: &TestApp, input: Value) -> Value {
    let read: ExchangeRateList = decode(input).expect("the input decodes");
    let page = run_op(app, async move |cx| read.run(&cx).await)
        .await
        .expect("listed");
    json_of(&page)
}

#[laravel::test]
async fn a_manual_rate_is_stored_with_its_canonical_rate_and_audited_by_its_pair() {
    let app = fixture::catalog().await;

    let outcome = dispatch!(
        &app,
        SetExchangeRate,
        json!({
            "base": "EUR",
            "quote": "USD",
            "rate": "1.1000",
            "pinned": true,
            "observed_at": "2026-12-08T09:00:00Z",
        })
    )
    .expect("the rate is set");

    let view = json_of(&outcome.output);
    assert_eq!(view["base"], "EUR");
    assert_eq!(view["quote"], "USD");
    assert_eq!(view["rate"], "1.1");
    assert_eq!(view["source"], "manual");
    assert_eq!(view["pinned"], true);
    assert_eq!(view["observed_at"], "2026-12-08T09:00:00Z");
    let target = outcome.audit.target.expect("an audit target");
    assert_eq!(target.kind.as_str(), "commerce.exchange_rate");
    assert_eq!(target.label, "EUR/USD");
    assert_eq!(target.id, Some(outcome.output.id));
    assert_eq!(
        outcome.audit.details,
        json!({ "rate": "1.1", "pinned": true, "observed_at": "2026-12-08T09:00:00Z" })
    );
}

#[laravel::test]
async fn a_rate_observed_within_a_second_shows_three_fraction_digits() {
    let app = fixture::catalog().await;

    let outcome = dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "USD", "rate": "1.1", "observed_at": "2026-12-08T10:00:00.12+01:00" })
    )
    .expect("the rate is set");

    assert_eq!(
        json_of(&outcome.output)["observed_at"],
        "2026-12-08T09:00:00.120Z"
    );
    assert_eq!(
        outcome.audit.details["observed_at"],
        "2026-12-08T09:00:00.120Z"
    );
}

#[test]
fn a_rate_observed_at_a_time_outside_rfc_3339_is_refused_as_its_format() {
    let error = decode::<SetExchangeRate>(json!({
        "base": "EUR",
        "quote": "USD",
        "rate": "1.1",
        "observed_at": "2026-12-08 09:00:00Z",
    }))
    .expect_err("refused");

    assert_eq!(
        error.to_json()["error"]["issues"][0]["pointer"],
        "/observed_at"
    );
    assert_eq!(error.to_json()["error"]["issues"][0]["code"], "format");
}

#[laravel::test]
async fn the_rate_list_shows_a_pinned_manual_rate_as_its_pair_s_effective_rate() {
    let app = fixture::catalog().await;
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "USD", "rate": "1.10", "pinned": true, "observed_at": "2026-12-08T09:00:00Z" })
    )
    .expect("the rate is set");

    let page = rates(&app, json!({ "at": "2026-12-08T12:00:00Z" })).await;

    assert_eq!(
        page,
        json!({
            "items": [{
                "id": "EUR/USD",
                "base": "EUR",
                "quote": "USD",
                "rate": "1.1",
                "source": "manual",
                "observed_at": "2026-12-08T09:00:00Z",
                "pinned": true,
                "stale": false,
            }],
            "total": 1,
            "page": 1,
            "per_page": 50,
        })
    );
}

fn one_problem(error: &oxleaf::Error, path: &str, key: &str) {
    assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
    assert_eq!(
        error.to_json()["error"]["problems"],
        json!([{ "path": path, "key": key, "args": {}, "tier": "save" }])
    );
}

#[laravel::test]
async fn a_rate_of_zero_or_below_is_refused() {
    let app = fixture::catalog().await;

    for rate in ["0", "-1.08"] {
        let error = dispatch!(
            &app,
            SetExchangeRate,
            json!({ "base": "EUR", "quote": "USD", "rate": rate })
        )
        .expect_err(rate);

        one_problem(&error, "rate", "commerce.rate.invalid");
    }
    assert_eq!(rates(&app, json!({}).clone()).await["total"], 0);
}

#[laravel::test]
async fn a_rate_from_a_currency_to_itself_is_refused() {
    let app = fixture::catalog().await;

    let error = dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "EUR", "rate": "1" })
    )
    .expect_err("one currency");

    one_problem(&error, "quote", "commerce.rate.same_currency");
}

#[laravel::test]
async fn a_manual_rate_without_an_observation_is_observed_now() {
    let app = fixture::catalog().await;

    let outcome = dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "USD", "rate": "1.1" })
    )
    .expect("the rate is set");

    assert_eq!(outcome.output.observed_at, outcome.output.created_at);
    assert!(!outcome.output.pinned);
}

#[laravel::test]
async fn provider_rates_are_stored_unpinned_with_their_provider_as_source() {
    let app = fixture::catalog().await;

    let stored = fixture::ecb_rates(&app).await;

    assert_eq!(stored, 2);
    assert_eq!(
        rates(&app, json!({ "at": "2026-12-08T12:00:00Z" })).await["items"],
        json!([
            {
                "id": "EUR/GBP", "base": "EUR", "quote": "GBP", "rate": "0.8412",
                "source": "provider:ecb", "observed_at": "2026-12-08T00:00:00Z",
                "pinned": false, "stale": false,
            },
            {
                "id": "EUR/USD", "base": "EUR", "quote": "USD", "rate": "1.0832",
                "source": "provider:ecb", "observed_at": "2026-12-08T00:00:00Z",
                "pinned": false, "stale": false,
            },
        ])
    );
}

#[laravel::test]
async fn an_invalid_provider_rate_stores_none_of_the_import() {
    let app = fixture::catalog().await;
    let eur = Currency::from_code("EUR").expect("EUR");
    let observed_at = at("2026-12-08T00:00:00Z");
    let import = |quote: &str, rate: &str| ObservedRate {
        quote: Currency::from_code(quote).expect("a currency"),
        rate: rate.parse().expect("a rate"),
        observed_at,
    };

    for bad in [import("GBP", "0"), import("EUR", "1")] {
        let rates_given = [import("USD", "1.0832"), bad];
        let error = run_op(&app, async |cx| {
            store_provider_rates(&cx, "ecb", eur, &rates_given).await
        })
        .await
        .expect_err("refused");

        assert_eq!(error.kind, ErrorKind::Internal, "{bad:?}");
    }
    assert_eq!(rates(&app, json!({})).await["total"], 0);
}

/// Sets a manual rate for EUR→USD.
async fn manual_usd(app: &TestApp, rate: &str, pinned: bool, observed_at: &str) {
    dispatch!(
        app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "USD", "rate": rate, "pinned": pinned, "observed_at": observed_at })
    )
    .expect("the rate is set");
}

/// The effective rate of EUR→USD at `at` as the list read gives it.
async fn usd_at(app: &TestApp, at: &str) -> Value {
    let page = rates(app, json!({ "base": "EUR", "quote": "USD", "at": at })).await;
    page["items"][0].clone()
}

#[laravel::test]
async fn clearing_a_pair_returns_it_to_the_provider_rate() {
    let app = fixture::catalog().await;
    manual_usd(&app, "1.10", true, "2026-12-08T09:00:00Z").await;
    manual_usd(&app, "1.12", false, "2026-12-08T10:00:00Z").await;
    fixture::ecb_rates(&app).await;
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "GBP", "quote": "USD", "rate": "1.29", "pinned": true, "observed_at": "2026-12-08T09:00:00Z" })
    )
    .expect("a pinned rate of another pair");

    let outcome = dispatch!(
        &app,
        ClearExchangeRate,
        json!({ "base": "EUR", "quote": "USD" })
    )
    .expect("cleared");

    assert_eq!(
        json_of(&outcome.output),
        json!({ "id": "EUR/USD", "base": "EUR", "quote": "USD", "removed": 2 })
    );
    let target = outcome.audit.target.expect("an audit target");
    assert_eq!(target.kind.as_str(), "commerce.exchange_rate");
    assert_eq!((target.id, target.label.as_str()), (None, "EUR/USD"));
    assert_eq!(outcome.audit.details, json!({ "removed": 2 }));
    let usd = usd_at(&app, "2026-12-08T12:00:00Z").await;
    assert_eq!(
        (&usd["rate"], &usd["source"], &usd["pinned"]),
        (&json!("1.0832"), &json!("provider:ecb"), &json!(false))
    );
}

#[laravel::test]
async fn clearing_a_pair_keeps_the_provider_rates_and_other_pairs() {
    let app = fixture::catalog().await;
    fixture::ecb_rates(&app).await;
    manual_usd(&app, "1.10", true, "2026-12-08T09:00:00Z").await;
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "CHF", "rate": "0.9354", "observed_at": "2026-12-08T09:00:00Z" })
    )
    .expect("the CHF rate");
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "GBP", "quote": "USD", "rate": "1.29", "observed_at": "2026-12-08T09:00:00Z" })
    )
    .expect("the GBP rate");

    dispatch!(
        &app,
        ClearExchangeRate,
        json!({ "base": "EUR", "quote": "USD" })
    )
    .expect("cleared");

    let ids: Vec<Value> = rates(&app, json!({ "at": "2026-12-08T12:00:00Z" })).await["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| json!([item["id"], item["source"]]))
        .collect();
    assert_eq!(
        ids,
        [
            json!(["EUR/CHF", "manual"]),
            json!(["EUR/GBP", "provider:ecb"]),
            json!(["EUR/USD", "provider:ecb"]),
            json!(["GBP/USD", "manual"]),
        ]
    );
}

#[laravel::test]
async fn clearing_a_pair_without_a_manual_rate_is_not_found() {
    let app = fixture::catalog().await;
    fixture::ecb_rates(&app).await;

    let error = dispatch!(
        &app,
        ClearExchangeRate,
        json!({ "base": "EUR", "quote": "USD" })
    )
    .expect_err("nothing to clear");

    assert_eq!(
        error.to_json(),
        json!({ "error": {
            "kind": "not_found",
            "message": "There is no exchange_rate EUR/USD.",
            "resource": "exchange_rate",
            "id": "EUR/USD",
        }})
    );
}

#[laravel::test]
async fn of_two_rates_observed_at_once_the_one_stored_last_wins() {
    let app = fixture::catalog().await;
    manual_usd(&app, "1.10", false, "2026-12-08T09:00:00Z").await;
    manual_usd(&app, "1.20", false, "2026-12-08T09:00:00Z").await;
    manual_usd(&app, "1.15", false, "2026-12-08T08:00:00Z").await;

    assert_eq!(usd_at(&app, "2026-12-08T12:00:00Z").await["rate"], "1.2");
}

#[laravel::test]
async fn the_rate_list_reads_a_cross_pair_through_the_provider_base() {
    let app = fixture::catalog().await;
    fixture::ecb_rates(&app).await;

    let page = rates(
        &app,
        json!({ "base": "USD", "quote": "GBP", "at": "2026-12-08T12:00:00Z" }),
    )
    .await;

    assert_eq!(
        page["items"],
        json!([{
            "id": "USD/GBP", "base": "USD", "quote": "GBP",
            "rate": "0.7765878877400295420974889217",
            "source": "provider:ecb", "observed_at": "2026-12-08T00:00:00Z",
            "pinned": false, "stale": false,
        }])
    );
}

#[laravel::test]
async fn the_rate_list_leaves_out_rates_observed_after_its_moment_and_marks_old_ones_stale() {
    let app = fixture::catalog().await;
    fixture::ecb_rates(&app).await;
    manual_usd(&app, "1.10", true, "2026-12-14T09:00:00Z").await;

    let before = usd_at(&app, "2026-12-08T12:00:00Z").await;
    let later = rates(&app, json!({ "at": "2026-12-15T12:00:00Z" })).await;

    assert_eq!(
        (&before["rate"], &before["pinned"]),
        (&json!("1.0832"), &json!(false))
    );
    let stale: Vec<Value> = later["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| json!([item["id"], item["stale"]]))
        .collect();
    assert_eq!(stale, [json!(["EUR/GBP", true]), json!(["EUR/USD", false])]);
    assert_eq!(
        rates(&app, json!({ "at": "2026-12-07T12:00:00Z" })).await["total"],
        0
    );
}

#[laravel::test]
async fn the_rate_list_filters_by_base_quote_and_the_start_of_the_pair_and_pages() {
    let app = fixture::catalog().await;
    fixture::ecb_rates(&app).await;
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "GBP", "quote": "USD", "rate": "1.29", "observed_at": "2026-12-08T09:00:00Z" })
    )
    .expect("the GBP rate");
    let ids = async |input: Value| -> Vec<Value> {
        let mut input = input;
        input["at"] = json!("2026-12-08T12:00:00Z");
        rates(&app, input).await["items"]
            .as_array()
            .expect("items")
            .iter()
            .map(|item| item["id"].clone())
            .collect()
    };

    assert_eq!(
        ids(json!({ "quote": "USD" })).await,
        [json!("EUR/USD"), json!("GBP/USD")]
    );
    assert_eq!(ids(json!({ "base": "GBP" })).await, [json!("GBP/USD")]);
    assert_eq!(ids(json!({ "q": "EUR/G" })).await, [json!("EUR/GBP")]);
    assert_eq!(
        ids(json!({ "page": 2, "per_page": 2 })).await,
        [json!("GBP/USD")]
    );
    let paged = rates(
        &app,
        json!({ "page": 2, "per_page": 2, "at": "2026-12-08T12:00:00Z" }),
    )
    .await;
    assert_eq!(paged["total"], 3);
    let gbp = rates(&app, json!({ "base": "GBP", "at": "2026-12-08T12:00:00Z" })).await;
    assert_eq!(
        (&gbp["items"][0]["source"], &gbp["items"][0]["pinned"]),
        (&json!("manual"), &json!(false))
    );
}

#[laravel::test]
async fn the_rate_list_reads_now_when_no_moment_is_given() {
    let app = fixture::catalog().await;
    manual_usd(&app, "1.10", false, "2000-01-01T00:00:00Z").await;
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "GBP", "rate": "0.84", "observed_at": "2999-01-01T00:00:00Z" })
    )
    .expect("a rate of the future");

    let ids: Vec<Value> = rates(&app, json!({})).await["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["id"].clone())
        .collect();

    assert_eq!(ids, [json!("EUR/USD")]);
}

#[laravel::test]
async fn provider_rates_are_stored_as_canonical_decimals() {
    let app = fixture::catalog().await;
    let rates_given = [ObservedRate {
        quote: Currency::from_code("USD").expect("USD"),
        rate: "1.08320".parse().expect("a rate"),
        observed_at: at("2026-12-08T00:00:00Z"),
    }];
    let eur = Currency::from_code("EUR").expect("EUR");

    run_op(&app, async |cx| {
        store_provider_rates(&cx, "ecb", eur, &rates_given).await
    })
    .await
    .expect("stored");

    let stored: Vec<String> = app
        .scope(async || {
            crate::models::ExchangeRate::query()
                .use_write_connection()
                .get()
                .await
        })
        .await
        .expect("read")
        .into_iter()
        .map(|rate| rate.rate)
        .collect();
    assert_eq!(stored, ["1.0832"]);
}

#[laravel::test]
async fn the_rate_list_reads_a_cross_pair_through_the_configured_provider_s_base() {
    let app = fixture::with_test_provider().await;
    fixture::test_rates(&app).await;
    fixture::ecb_rates(&app).await;

    let page = rates(
        &app,
        json!({ "base": "EUR", "quote": "GBP", "at": "2026-12-08T12:00:00Z" }),
    )
    .await;

    assert_eq!(
        (&page["items"][0]["rate"], &page["items"][0]["source"]),
        (
            &json!("0.8412045060658578856152512998"),
            &json!("provider:test")
        )
    );
}

/// A site's own provider `daily` from USD, publishing EUR observed 2026-12-07 and GBP observed
/// 2026-12-08.
struct DailyProvider;

#[async_trait::async_trait]
impl RateProvider for DailyProvider {
    fn name(&self) -> &'static str {
        "daily"
    }

    fn base(&self) -> Currency {
        Currency::from_code("USD").expect("USD")
    }

    async fn fetch(&self) -> Result<Vec<ObservedRate>, ProviderError> {
        let rate = |quote: &str, rate: &str, observed_at: &str| ObservedRate {
            quote: Currency::from_code(quote).expect("a currency"),
            rate: rate.parse().expect("a rate"),
            observed_at: at(observed_at),
        };
        Ok(vec![
            rate("EUR", "0.9232", "2026-12-07T00:00:00Z"),
            rate("GBP", "0.7766", "2026-12-08T00:00:00Z"),
        ])
    }
}

#[laravel::test]
async fn the_import_of_a_site_s_own_provider_is_audited_by_its_name_and_its_newest_rate() {
    let app = fixture::builder(|c| {
        fixture::configure(c);
        c.rate_provider(DailyProvider);
    })
    .build()
    .await;

    let outcome = dispatch!(&app, ImportExchangeRates, json!({})).expect("the rates import");

    assert_eq!(
        json_of(&outcome.output),
        json!({
            "provider": "daily",
            "base": "USD",
            "observed_at": "2026-12-08T00:00:00Z",
            "count": 2,
        })
    );
    let target = outcome.audit.target.expect("an audit target");
    assert_eq!(target.label, "daily");
    assert_eq!(
        outcome.audit.details,
        json!({ "provider": "daily", "count": 2 })
    );
    let page = rates(
        &app,
        json!({ "base": "USD", "quote": "GBP", "at": "2026-12-08T12:00:00Z" }),
    )
    .await;
    assert_eq!(page["items"][0]["source"], "provider:daily");
}
