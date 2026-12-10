//! The European Central Bank's daily reference rates (spec `catalog.md` 8.2).

use super::{ObservedRate, ProviderError, RateProvider};
use laravel::http::client;
use laravel::time::{Timestamp, civil, tz};
use oxleaf_money::{Currency, Rate};
use quick_xml::XmlVersion;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use rust_decimal::Decimal;
use serde::Deserialize;
use serde::de::value::StrDeserializer;
use std::time::Duration;

/// The European Central Bank's daily reference rates, with base EUR: commerce's provider unless a
/// site picks another (spec 8.2, TC-CAT-04).
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct EcbProvider {}

impl EcbProvider {
    /// The ECB's daily file: the rates of the latest working day, in its `gesmes` envelope.
    pub const URL: &str = "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml";
}

#[async_trait::async_trait]
impl RateProvider for EcbProvider {
    fn name(&self) -> &'static str {
        "ecb"
    }

    fn base(&self) -> Currency {
        eur()
    }

    /// 16:00 UTC: the ECB publishes its rates at about 16:00 CET.
    fn import_at(&self) -> &'static str {
        "16:00"
    }

    /// One `GET` of [`EcbProvider::URL`] with a 10-second timeout and no retry; a failed day is
    /// fetched again by the next day's import.
    async fn fetch(&self) -> Result<Vec<ObservedRate>, ProviderError> {
        let response = client::get(Self::URL)
            .timeout(Duration::from_secs(10))
            .ensure_successful()
            .await?;
        parse(&response.text())
    }
}

/// EUR, the ECB's base.
fn eur() -> Currency {
    Currency::from_code("EUR").expect("EUR is an ISO 4217 currency")
}

/// Reads the rates of the daily file: the date of its `<Cube time="..">` and every
/// `<Cube currency=".." rate="..">`, by local name, so the namespace does not matter. Each rate is
/// observed at that date's midnight UTC.
///
/// # Errors
///
/// [`ProviderError::Malformed`] when the body is not XML, has no date or no rate, or holds a
/// currency that is unknown or EUR, or a rate that is not a decimal above zero.
fn parse(body: &str) -> Result<Vec<ObservedRate>, ProviderError> {
    let mut reader = Reader::from_str(body);
    let mut date = None;
    let mut quotes = Vec::new();
    loop {
        match reader.read_event().map_err(malformed)? {
            Event::Start(element) | Event::Empty(element)
                if element.local_name().as_ref() == "Cube" =>
            {
                let cube = cube(&element)?;
                if let Some(time) = cube.time {
                    date = Some(time);
                }
                match (cube.currency, cube.rate) {
                    (Some(currency), Some(rate)) => quotes.push(quote(&currency, &rate)?),
                    (None, None) => {}
                    _ => return Err(malformed("a Cube with a currency or a rate alone")),
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    let date = date.ok_or_else(|| malformed("no Cube with a time"))?;
    if quotes.is_empty() {
        return Err(malformed("no rates"));
    }
    let observed_at = midnight_utc(&date)?;
    Ok(quotes
        .into_iter()
        .map(|(quote, rate)| ObservedRate {
            quote,
            rate,
            observed_at,
        })
        .collect())
}

/// The attributes of one `Cube` element the parser reads.
#[derive(Default)]
struct Cube {
    time: Option<String>,
    currency: Option<String>,
    rate: Option<String>,
}

/// Reads `time`, `currency` and `rate` of a `Cube`, by local name.
fn cube(element: &BytesStart<'_>) -> Result<Cube, ProviderError> {
    let mut cube = Cube::default();
    for attribute in element.attributes() {
        let attribute = attribute.map_err(malformed)?;
        let value = || {
            attribute
                .normalized_value(XmlVersion::Explicit1_0)
                .map(std::borrow::Cow::into_owned)
                .map_err(malformed)
        };
        match attribute.key.local_name().as_ref() {
            "time" => cube.time = Some(value()?),
            "currency" => cube.currency = Some(value()?),
            "rate" => cube.rate = Some(value()?),
            _ => {}
        }
    }
    Ok(cube)
}

/// A quote currency and its rate from EUR: a known currency other than EUR, and a decimal above
/// zero, read as strictly as [`Rate`]'s wire form, so `1_0846` is refused rather than read as
/// `10846`.
fn quote(currency: &str, rate: &str) -> Result<(Currency, Rate), ProviderError> {
    let quote = Currency::from_code(currency)
        .map_err(|_| malformed(format!("unknown currency {currency:?}")))?;
    if quote == eur() {
        return Err(malformed("a rate from EUR to EUR"));
    }
    let rate = Rate::deserialize(StrDeserializer::<serde::de::value::Error>::new(rate))
        .map_err(|_| malformed(format!("rate {rate:?} of {currency} is not a decimal")))?;
    if rate.value() <= Decimal::ZERO {
        return Err(malformed(format!(
            "rate {rate:?} of {currency} is not above zero"
        )));
    }
    Ok((quote, rate))
}

/// The start of `date` (`YYYY-MM-DD`) in UTC.
fn midnight_utc(date: &str) -> Result<Timestamp, ProviderError> {
    let date: civil::Date = date
        .parse()
        .map_err(|_| malformed(format!("time {date:?} is not a date")))?;
    date.to_zoned_datetime(tz::TimeZone::UTC)
        .map(|zoned| zoned.timestamp())
        .map_err(malformed)
}

/// A [`ProviderError::Malformed`] that says why.
fn malformed(reason: impl std::fmt::Display) -> ProviderError {
    ProviderError::Malformed(format!("the ECB daily file: {reason}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::fixture;

    /// The fixture's rate for `code`.
    fn rate_of(rates: &[ObservedRate], code: &str) -> String {
        let quote = Currency::from_code(code).expect("a currency");
        let found: Vec<_> = rates.iter().filter(|r| r.quote == quote).collect();
        assert_eq!(found.len(), 1, "one rate for {code}");
        found[0].rate.value().to_string()
    }

    /// Runs `fetch` in the app, with the ECB answering `response` and stray requests refused.
    async fn fetch_with(
        response: impl Into<client::FakeHandler>,
    ) -> (Result<Vec<ObservedRate>, ProviderError>, client::HttpFake) {
        let app = fixture::catalog().await;
        app.scope(async || {
            let http = client::fake()
                .with("ecb.europa.eu/*", response)
                .prevent_stray_requests();
            let result = EcbProvider::default().fetch().await;
            (result, http)
        })
        .await
    }

    #[laravel::test]
    async fn the_daily_file_gives_one_rate_per_currency_observed_at_midnight_utc() {
        let (result, http) = fetch_with(fixture::ECB_DAILY).await;
        let rates = result.expect("the rates");

        assert_eq!(rates.len(), 29);
        let midnight: Timestamp = "2026-12-08T00:00:00Z".parse().expect("a time");
        assert!(rates.iter().all(|r| r.observed_at == midnight));
        assert_eq!(rate_of(&rates, "USD"), "1.0846");
        assert_eq!(rate_of(&rates, "GBP"), "0.8349");
        assert_eq!(rate_of(&rates, "JPY"), "174.25");
        assert_eq!(rate_of(&rates, "ISK"), "137");
        assert_eq!(rate_of(&rates, "ZAR"), "18.8969");
        http.assert_sent_count(1);
        http.assert_sent(|request| {
            request.method() == "GET"
                && request.url() == "https://www.ecb.europa.eu/stats/eurofxref/eurofxref-daily.xml"
        });
    }

    #[laravel::test]
    async fn a_503_from_the_ecb_is_a_request_error() {
        let (result, _http) = fetch_with(503).await;

        assert!(matches!(
            result,
            Err(ProviderError::Request(client::Error::Status(_)))
        ));
    }

    #[laravel::test]
    async fn no_connection_to_the_ecb_is_a_request_error() {
        let (result, _http) = fetch_with(client::failed_connection()).await;

        assert!(matches!(
            result,
            Err(ProviderError::Request(client::Error::Connection(_)))
        ));
    }

    #[laravel::test]
    async fn a_body_that_is_not_the_daily_file_is_malformed() {
        let (result, _http) = fetch_with("Service temporarily unavailable").await;

        assert!(matches!(result, Err(ProviderError::Malformed(_))));
    }

    /// A daily file of 2026-12-08 whose date cube holds `cubes`.
    fn daily(cubes: &str) -> String {
        format!(
            "<gesmes:Envelope xmlns:gesmes='http://www.gesmes.org/xml/2002-08-01' \
             xmlns='http://www.ecb.int/vocabulary/2002-08-01/eurofxref'>\
             <Cube><Cube time='2026-12-08'>{cubes}</Cube></Cube></gesmes:Envelope>"
        )
    }

    /// Whether `body` parses to [`ProviderError::Malformed`].
    fn is_malformed(body: &str) -> bool {
        matches!(parse(body), Err(ProviderError::Malformed(_)))
    }

    #[test]
    fn the_namespace_of_the_cubes_does_not_matter() {
        let body = "<ecb:Cube xmlns:ecb='urn:other'><ecb:Cube ecb:time='2026-12-08'>\
                    <ecb:Cube ecb:currency='USD' ecb:rate='1.0846'/></ecb:Cube></ecb:Cube>";

        let rates = parse(body).expect("the rates");

        assert_eq!(rate_of(&rates, "USD"), "1.0846");
    }

    #[test]
    fn an_unknown_currency_is_malformed() {
        assert!(is_malformed(&daily("<Cube currency='XYZ' rate='1.5'/>")));
    }

    #[test]
    fn a_lower_case_currency_is_malformed() {
        assert!(is_malformed(&daily("<Cube currency='usd' rate='1.0846'/>")));
    }

    #[test]
    fn a_rate_that_is_not_a_decimal_is_malformed() {
        assert!(is_malformed(&daily("<Cube currency='USD' rate='1,0846'/>")));
    }

    #[test]
    fn a_rate_with_separators_is_malformed() {
        assert!(is_malformed(&daily("<Cube currency='USD' rate='1_0846'/>")));
    }

    #[test]
    fn a_rate_of_zero_is_malformed() {
        assert!(is_malformed(&daily("<Cube currency='USD' rate='0'/>")));
    }

    #[test]
    fn a_negative_rate_is_malformed() {
        assert!(is_malformed(&daily(
            "<Cube currency='USD' rate='-1.0846'/>"
        )));
    }

    #[test]
    fn a_rate_to_eur_is_malformed() {
        assert!(is_malformed(&daily("<Cube currency='EUR' rate='1'/>")));
    }

    #[test]
    fn a_currency_without_a_rate_is_malformed() {
        assert!(is_malformed(&daily(
            "<Cube currency='USD'/><Cube currency='GBP' rate='0.8349'/>"
        )));
    }

    #[test]
    fn a_rate_without_a_currency_is_malformed() {
        assert!(is_malformed(&daily(
            "<Cube rate='1.0846'/><Cube currency='GBP' rate='0.8349'/>"
        )));
    }

    #[test]
    fn a_file_without_a_time_is_malformed() {
        assert!(is_malformed(
            "<Cube><Cube><Cube currency='USD' rate='1.0846'/></Cube></Cube>"
        ));
    }

    #[test]
    fn a_time_that_is_not_a_date_is_malformed() {
        assert!(is_malformed(
            "<Cube><Cube time='08-12-2026'><Cube currency='USD' rate='1.0846'/></Cube></Cube>"
        ));
    }

    #[test]
    fn a_file_without_rates_is_malformed() {
        assert!(is_malformed(&daily("")));
    }

    #[test]
    fn a_body_that_is_not_xml_is_malformed() {
        assert!(is_malformed(&daily(
            "<Cube currency='USD' rate='1.0846'></Cube2>"
        )));
    }
}
