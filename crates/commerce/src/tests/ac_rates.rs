//! The import of the provider's exchange rates (spec `catalog.md` 8.2 and 11), on the `catalog`
//! fixture with the HTTP client faked: the fetch outside any transaction, then
//! `ImportExchangeRates` with what it gave.

use laravel::time::Timestamp;
use oxleaf::action::ErrorKind;
use oxleaf::testing::TestApp;
use serde_json::json;

use super::fixture::{self, dispatch};
use crate::fx::{ObservedRate, ProviderError, RateProvider};
use crate::models::ExchangeRate;
use crate::rates::import::ImportExchangeRates;

/// Every stored rate, oldest first.
async fn stored_rates(app: &TestApp) -> Vec<ExchangeRate> {
    app.scope(async || ExchangeRate::query().use_write_connection().get().await)
        .await
        .expect("the rates are read")
}

/// The rates of the fixture file `ecb-2026-12-08.xml`, in its order.
const ECB_2026_12_08: [(&str, &str); 29] = [
    ("USD", "1.0846"),
    ("JPY", "174.25"),
    ("CZK", "24.485"),
    ("DKK", "7.4739"),
    ("GBP", "0.8349"),
    ("HUF", "368.8"),
    ("PLN", "4.4483"),
    ("RON", "5.3502"),
    ("SEK", "11.2315"),
    ("CHF", "0.9278"),
    ("ISK", "137"),
    ("NOK", "10.6955"),
    ("TRY", "55.3539"),
    ("AUD", "1.6488"),
    ("BRL", "6.2513"),
    ("CAD", "1.5469"),
    ("CNY", "7.2381"),
    ("HKD", "8.4939"),
    ("IDR", "19955.01"),
    ("ILS", "3.5457"),
    ("INR", "100.369"),
    ("KRW", "1430.54"),
    ("MXN", "21.5791"),
    ("MYR", "4.493"),
    ("NZD", "2.0072"),
    ("PHP", "69.62"),
    ("SGD", "1.4028"),
    ("THB", "36.725"),
    ("ZAR", "18.8969"),
];

/// The audit code part of AC-FX-05 is verified in C-05, against the entry the dispatcher stores.
#[laravel::test]
async fn ac_fx_05_the_ecb_import_stores_a_row_per_quote_currency_and_audits_the_count() {
    let app = fixture::catalog().await;
    let _http = fixture::fake_ecb(&app, fixture::ECB_DAILY).await;

    let outcome = fixture::import_rates(&app).await.expect("the rates import");

    let midnight: Timestamp = "2026-12-08T00:00:00Z".parse().expect("a time");
    let rows = stored_rates(&app).await;
    let stored: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.quote.as_str(), row.rate.as_str()))
        .collect();
    assert_eq!(stored, ECB_2026_12_08);
    for row in &rows {
        assert_eq!(row.base, "EUR");
        assert_eq!(row.source, "provider:ecb");
        assert!(!row.pinned);
        assert_eq!(row.observed_at, midnight);
    }
    let target = outcome.audit.target.expect("an audit target");
    assert_eq!(target.kind.as_str(), "commerce.exchange_rate");
    assert_eq!(target.label, "ecb");
    assert_eq!(target.id, None);
    assert_eq!(
        outcome.audit.details,
        json!({ "provider": "ecb", "count": 29 })
    );
    assert_eq!(
        serde_json::to_value(&outcome.output).expect("the output serializes"),
        json!({
            "provider": "ecb",
            "base": "EUR",
            "observed_at": "2026-12-08T00:00:00Z",
            "count": 29,
        })
    );
}

#[laravel::test]
async fn ac_fx_06_a_503_from_the_ecb_stores_nothing_and_is_reported_once() {
    let (app, reports) = fixture::catalog_with_reports().await;
    let _http = fixture::fake_ecb(&app, 503).await;

    let error = fixture::import_rates(&app)
        .await
        .expect_err("the import fails");

    assert!(stored_rates(&app).await.is_empty());
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert_eq!(
        error.message,
        "The rate provider ecb could not give its rates."
    );
    assert_eq!(reports.provider_errors(), 1);
    assert_eq!(reports.total(), 1);
}

#[laravel::test]
async fn the_import_takes_its_rates_as_input() {
    let app = fixture::catalog().await;

    let outcome = dispatch!(
        &app,
        ImportExchangeRates,
        json!({ "rates": [
            { "quote": "USD", "rate": "1.0832", "observed_at": "2026-12-08T00:00:00.120+01:00" },
        ]})
    )
    .expect("the rates import");

    assert_eq!(outcome.output.count, 1);
    let rows = stored_rates(&app).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].source, "provider:ecb");
    assert_eq!(
        rows[0].observed_at,
        "2026-12-07T23:00:00.120Z"
            .parse::<Timestamp>()
            .expect("a time")
    );
}

#[laravel::test]
async fn an_import_refuses_rates_of_zero_or_below_and_rates_of_the_provider_s_base() {
    let app = fixture::catalog().await;

    let error = dispatch!(
        &app,
        ImportExchangeRates,
        json!({ "rates": [
            { "quote": "USD", "rate": "1.0832", "observed_at": "2026-12-08T00:00:00Z" },
            { "quote": "GBP", "rate": "0", "observed_at": "2026-12-08T00:00:00Z" },
            { "quote": "EUR", "rate": "1", "observed_at": "2026-12-08T00:00:00Z" },
        ]})
    )
    .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::ValidationFailed);
    let problems: Vec<(String, String)> = error.to_json()["error"]["problems"]
        .as_array()
        .expect("problems")
        .iter()
        .map(|problem| {
            (
                problem["path"].as_str().expect("a path").to_owned(),
                problem["key"].as_str().expect("a key").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        problems,
        [
            (
                "rates.1.rate".to_owned(),
                "commerce.rate.invalid".to_owned()
            ),
            (
                "rates.2.quote".to_owned(),
                "commerce.rate.same_currency".to_owned()
            ),
        ]
    );
    assert!(stored_rates(&app).await.is_empty());
}

#[laravel::test]
async fn an_import_of_more_than_500_rates_is_refused_as_out_of_range() {
    let app = fixture::catalog().await;
    let rate = json!({ "quote": "USD", "rate": "1.0832", "observed_at": "2026-12-08T00:00:00Z" });

    let error = dispatch_decode_error(json!({ "rates": vec![rate; 501] }));

    assert_eq!(error["pointer"], "/rates");
    assert_eq!(error["code"], "range");
    assert!(stored_rates(&app).await.is_empty());
}

/// The first input issue of decoding `input` as an `ImportExchangeRates`.
fn dispatch_decode_error(input: serde_json::Value) -> serde_json::Value {
    let error = crate::ops::decode::decode::<ImportExchangeRates>(input).expect_err("refused");
    error.to_json()["error"]["issues"][0].clone()
}

/// A provider that publishes no rates.
struct EmptyProvider;

#[async_trait::async_trait]
impl RateProvider for EmptyProvider {
    fn name(&self) -> &'static str {
        "empty"
    }

    fn base(&self) -> oxleaf_money::Currency {
        oxleaf_money::Currency::from_code("EUR").expect("EUR")
    }

    fn import_at(&self) -> &'static str {
        "16:00"
    }

    async fn fetch(&self) -> Result<Vec<ObservedRate>, ProviderError> {
        Ok(Vec::new())
    }
}

#[laravel::test]
async fn an_import_of_a_provider_that_publishes_no_rates_changes_nothing() {
    let app = fixture::builder(|c| {
        fixture::configure(c);
        c.rate_provider(EmptyProvider);
    })
    .build()
    .await;

    let outcome = fixture::import_rates(&app).await.expect("the import runs");

    assert!(!outcome.changed);
    assert_eq!(outcome.audit.target, None);
    assert_eq!(outcome.output.count, 0);
    assert_eq!(outcome.output.observed_at, None);
    assert!(stored_rates(&app).await.is_empty());
}
