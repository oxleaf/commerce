//! The import of the provider's exchange rates (spec `catalog.md` 8.2 and 11), on the `catalog`
//! fixture with the HTTP client faked.

use std::collections::BTreeSet;

use laravel::event;
use laravel::schedule::events::ScheduledTaskFailed;
use laravel::time::Timestamp;
use oxleaf::action::ErrorKind;
use oxleaf::testing::TestApp;
use serde_json::json;

use super::fixture::{self, dispatch};
use crate::fx::{ObservedRate, ProviderError, RateProvider};
use crate::markets::CommerceSettings;
use crate::models::ExchangeRate;
use crate::rates::import::{ImportExchangeRates, run_scheduled};

/// Every stored rate, oldest first.
async fn stored_rates(app: &TestApp) -> Vec<ExchangeRate> {
    app.scope(async || ExchangeRate::query().use_write_connection().get().await)
        .await
        .expect("the rates are read")
}

#[laravel::test]
async fn ac_fx_05_the_ecb_import_stores_a_row_per_quote_currency_and_audits_the_count() {
    let app = fixture::catalog().await;
    let _http = fixture::fake_ecb(&app, fixture::ECB_DAILY).await;

    let outcome = dispatch!(&app, ImportExchangeRates, json!({})).expect("the rates import");

    let rows = stored_rates(&app).await;
    assert_eq!(rows.len(), 29);
    let quotes: BTreeSet<&str> = rows.iter().map(|row| row.quote.as_str()).collect();
    assert_eq!(quotes.len(), 29);
    let midnight: Timestamp = "2026-12-08T00:00:00Z".parse().expect("a time");
    for row in &rows {
        assert_eq!(row.base, "EUR");
        assert_eq!(row.source, "provider:ecb");
        assert!(!row.pinned);
        assert_eq!(row.observed_at, midnight);
    }
    let usd = rows.iter().find(|row| row.quote == "USD").expect("USD");
    assert_eq!(usd.rate, "1.0846");
    assert_eq!(
        ImportExchangeRates::AUDIT_CODE,
        "commerce.exchange_rates_imported"
    );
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

    let error = dispatch!(&app, ImportExchangeRates, json!({})).expect_err("the import fails");

    assert!(stored_rates(&app).await.is_empty());
    assert_eq!(error.kind, ErrorKind::Unavailable);
    assert_eq!(
        error.message,
        "The rate provider ecb could not give its rates."
    );
    assert_eq!(reports.provider_errors(), 1);
    assert_eq!(reports.total(), 1);
}

/// Runs the scheduled import of `app` as the scheduler does, inside the app's scope.
async fn run_the_scheduled_import(app: &TestApp) -> laravel::Result<()> {
    let storage = app.storage();
    let settings = app.resolve::<CommerceSettings>();
    app.scope(async || run_scheduled(storage, settings).await)
        .await
}

#[laravel::test]
async fn the_scheduler_runs_the_import_daily_at_16_00_utc() {
    let app = fixture::catalog().await;

    let listing = app.command(&["schedule:list"]).await;

    assert_eq!(listing.exit_code, 0, "{}", listing.stderr);
    let task = listing
        .stdout
        .lines()
        .find(|line| line.contains("commerce:exchange-rates-import"))
        .unwrap_or_else(|| panic!("no import task in:\n{}", listing.stdout));
    assert!(task.contains("0 16 * * *"), "{task}");
}

#[laravel::test]
async fn the_scheduler_imports_the_ecb_rates_at_16_00_utc() {
    let app = fixture::catalog().await;
    let _http = fixture::fake_ecb(&app, fixture::ECB_DAILY).await;
    app.clock()
        .set("2026-12-08T16:00:00Z".parse().expect("a time"));

    let run = app.command(&["schedule:run"]).await;

    assert_eq!(run.exit_code, 0, "{}", run.stderr);
    assert_eq!(stored_rates(&app).await.len(), 29);
}

#[laravel::test]
async fn the_scheduled_import_stores_the_ecb_rates() {
    let (app, reports) = fixture::catalog_with_reports().await;
    let _http = fixture::fake_ecb(&app, fixture::ECB_DAILY).await;

    run_the_scheduled_import(&app)
        .await
        .expect("the scheduled import succeeds");

    let rows = stored_rates(&app).await;
    assert_eq!(rows.len(), 29);
    assert!(rows.iter().all(|row| row.source == "provider:ecb"));
    assert_eq!(reports.total(), 0);
}

#[laravel::test]
async fn a_scheduled_import_the_ecb_answers_503_stores_nothing_and_is_reported_once() {
    let (app, reports) = fixture::catalog_with_reports().await;
    let _http = fixture::fake_ecb(&app, 503).await;

    let error = run_the_scheduled_import(&app)
        .await
        .expect_err("the scheduled import fails");

    assert_eq!(
        error
            .downcast_ref::<oxleaf::Error>()
            .map(|error| error.kind),
        Some(ErrorKind::Unavailable)
    );
    assert!(stored_rates(&app).await.is_empty());
    assert_eq!(reports.provider_errors(), 1);
    assert_eq!(reports.total(), 1);
}

/// A provider whose data is wrong: it quotes its own base, which storing refuses as `Internal`.
struct SelfQuotingProvider;

#[async_trait::async_trait]
impl RateProvider for SelfQuotingProvider {
    fn name(&self) -> &'static str {
        "self_quoting"
    }

    fn base(&self) -> oxleaf_money::Currency {
        oxleaf_money::Currency::from_code("EUR").expect("EUR")
    }

    async fn fetch(&self) -> Result<Vec<ObservedRate>, ProviderError> {
        Ok(vec![ObservedRate {
            quote: self.base(),
            rate: "1".parse().expect("a rate"),
            observed_at: "2026-12-08T00:00:00Z".parse().expect("a time"),
        }])
    }
}

#[laravel::test]
async fn a_scheduled_import_that_fails_internally_stores_nothing_and_reports_the_error_once() {
    let (app, reports) = fixture::with_reports(fixture::builder(|c| {
        fixture::configure(c);
        c.rate_provider(SelfQuotingProvider);
    }))
    .await;

    let error = run_the_scheduled_import(&app)
        .await
        .expect_err("the scheduled import fails");

    assert_eq!(
        error
            .downcast_ref::<oxleaf::Error>()
            .map(|error| error.kind),
        Some(ErrorKind::Internal)
    );
    assert!(stored_rates(&app).await.is_empty());
    assert_eq!(reports.total(), 1);
    assert_eq!(reports.provider_errors(), 0);
}

#[laravel::test]
async fn a_failed_import_through_the_scheduler_fails_the_task_and_is_reported_once() {
    let (app, reports) = fixture::catalog_with_reports().await;
    let _http = fixture::fake_ecb(&app, 503).await;
    let events = app
        .scope(async || event::fake().only::<ScheduledTaskFailed>())
        .await;
    app.clock()
        .set("2026-12-08T16:00:00Z".parse().expect("a time"));

    let run = app.command(&["schedule:run"]).await;

    assert_eq!(run.exit_code, 1, "{}", run.stderr);
    assert!(
        run.stderr.contains("commerce:exchange-rates-import failed"),
        "{}",
        run.stderr
    );
    events.assert_dispatched_where::<ScheduledTaskFailed>(|failed| {
        failed.result.task.name == "commerce:exchange-rates-import"
    });
    assert!(stored_rates(&app).await.is_empty());
    assert_eq!(reports.provider_errors(), 1);
    assert_eq!(reports.total(), 1);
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

    let outcome = dispatch!(&app, ImportExchangeRates, json!({})).expect("the import runs");

    assert!(!outcome.changed);
    assert_eq!(outcome.audit.target, None);
    assert_eq!(outcome.output.count, 0);
    assert_eq!(outcome.output.observed_at, None);
    assert!(stored_rates(&app).await.is_empty());
}
