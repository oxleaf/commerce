//! AC-FX-01..04, the effective rate of a currency pair, on an in-memory rate set.

mod common;

use common::*;
use oxleaf_commerce_pricing::{RateLookup, RateSource};

#[test]
fn ac_fx_01_a_cross_rate_goes_through_the_provider_base() {
    let effective = catalog_rates()
        .effective_rate(currency("USD"), currency("GBP"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("0.7765878877400295420974889217"));
    assert_eq!(effective.source, RateSource::Provider("ecb".to_string()));
    assert_eq!(effective.observed_at, at("2026-12-08T00:00:00Z"));
    assert!(!effective.stale);
}

#[test]
fn ac_fx_02_the_newest_of_the_manual_and_the_provider_rate_wins() {
    let mut rates = ecb_rates();
    rates.push(manual_rate(
        "EUR",
        "USD",
        "1.10",
        false,
        "2026-12-08T09:00:00Z",
    ));

    let effective = rate_set(rates.clone())
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.10"));
    assert_eq!(effective.source, RateSource::Manual);

    rates.push(provider_rate(
        "EUR",
        "USD",
        "1.0840",
        "2026-12-09T00:00:00Z",
    ));
    let effective = rate_set(rates)
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-09T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.0840"));
    assert_eq!(effective.source, RateSource::Provider("ecb".to_string()));
}

#[test]
fn ac_fx_03_a_pinned_manual_rate_holds_until_it_is_cleared() {
    let provider = provider_rate("EUR", "USD", "1.0840", "2026-12-09T00:00:00Z");
    let pinned = manual_rate("EUR", "USD", "1.10", true, "2026-12-08T09:00:00Z");
    let at = at("2026-12-09T12:00:00Z");

    let effective = rate_set(vec![pinned, provider.clone()])
        .effective_rate(currency("EUR"), currency("USD"), at)
        .unwrap();

    assert_eq!(effective.rate, rate("1.10"));
    assert_eq!(effective.source, RateSource::Manual);

    let effective = rate_set(vec![provider])
        .effective_rate(currency("EUR"), currency("USD"), at)
        .unwrap();

    assert_eq!(effective.rate, rate("1.0840"));
}

#[test]
fn ac_fx_04_a_rate_older_than_96_hours_is_marked_stale() {
    let rates = rate_set(vec![provider_rate(
        "EUR",
        "USD",
        "1.0832",
        "2026-12-01T00:00:00Z",
    )]);

    let effective = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.0832"));
    assert!(effective.stale);
}
