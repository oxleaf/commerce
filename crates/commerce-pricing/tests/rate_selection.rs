//! Effective-rate rules of spec `catalog.md` 8.1 beyond AC-FX-01..04.

mod common;

use common::*;
use oxleaf_commerce_pricing::{RateLookup, RateSource};

#[test]
fn a_manual_rate_wins_a_tie_with_the_provider_rate() {
    let mut rates = ecb_rates();
    rates.push(manual_rate(
        "EUR",
        "USD",
        "1.10",
        false,
        "2026-12-08T00:00:00Z",
    ));

    let effective = rate_set(rates)
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.10"));
    assert_eq!(effective.source, RateSource::Manual);
}

#[test]
fn a_rate_of_exactly_96_hours_is_not_stale() {
    let rates = catalog_rates();

    let at_limit = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-12T00:00:00Z"))
        .unwrap();
    let past_limit = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-12T00:00:01Z"))
        .unwrap();

    assert!(!at_limit.stale);
    assert!(past_limit.stale);
}

#[test]
fn a_rate_observed_after_the_moment_does_not_count() {
    let mut rates = ecb_rates();
    rates.push(manual_rate(
        "EUR",
        "USD",
        "1.10",
        true,
        "2026-12-09T00:00:00Z",
    ));
    rates.push(manual_rate(
        "EUR",
        "USD",
        "1.20",
        false,
        "2026-12-09T00:00:00Z",
    ));
    rates.push(provider_rate("EUR", "USD", "1.30", "2026-12-09T00:00:00Z"));
    let rates = rate_set(rates);

    let effective = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.0832"));
    assert_eq!(
        rates.effective_rate(currency("EUR"), currency("USD"), at("2026-12-07T12:00:00Z")),
        None
    );
}

#[test]
fn a_cross_rate_is_observed_at_its_older_leg() {
    let rates = rate_set(vec![
        provider_rate("EUR", "USD", "1.0832", "2026-12-07T00:00:00Z"),
        provider_rate("EUR", "GBP", "0.8412", "2026-12-08T00:00:00Z"),
    ]);

    let forward = rates
        .effective_rate(currency("USD"), currency("GBP"), at("2026-12-08T12:00:00Z"))
        .unwrap();
    let backward = rates
        .effective_rate(currency("GBP"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(forward.observed_at, at("2026-12-07T00:00:00Z"));
    assert_eq!(backward.observed_at, at("2026-12-07T00:00:00Z"));
}

#[test]
fn a_rate_into_the_provider_base_inverts_the_provider_rate() {
    let effective = rate_set(vec![provider_rate(
        "EUR",
        "USD",
        "1.25",
        "2026-12-08T00:00:00Z",
    )])
    .effective_rate(currency("USD"), currency("EUR"), at("2026-12-08T12:00:00Z"))
    .unwrap();

    assert_eq!(effective.rate, rate("0.8"));
    assert_eq!(effective.observed_at, at("2026-12-08T00:00:00Z"));
}

#[test]
fn a_manual_rate_counts_only_for_its_own_pair() {
    let mut rates = ecb_rates();
    rates.push(manual_rate(
        "EUR",
        "USD",
        "1.25",
        false,
        "2026-12-08T09:00:00Z",
    ));
    let rates = rate_set(rates);
    let at = at("2026-12-08T12:00:00Z");

    let inverse = rates
        .effective_rate(currency("USD"), currency("EUR"), at)
        .unwrap();
    let other_quote = rates
        .effective_rate(currency("EUR"), currency("GBP"), at)
        .unwrap();
    let other_base = rates
        .effective_rate(currency("GBP"), currency("USD"), at)
        .unwrap();

    assert_eq!(inverse.source, RateSource::Provider("ecb".to_string()));
    assert_eq!(other_quote.rate, rate("0.8412"));
    assert_eq!(other_base.source, RateSource::Provider("ecb".to_string()));
}

#[test]
fn only_the_configured_provider_from_its_base_gives_legs() {
    let mut other_provider = provider_rate("EUR", "USD", "1.50", "2026-12-08T06:00:00Z");
    other_provider.source = RateSource::Provider("other".to_string());
    let rates = rate_set(vec![
        provider_rate("EUR", "USD", "1.0832", "2026-12-08T00:00:00Z"),
        other_provider,
        provider_rate("GBP", "USD", "1.40", "2026-12-08T06:00:00Z"),
    ]);

    let effective = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.0832"));
    assert_eq!(
        rates.effective_rate(currency("GBP"), currency("USD"), at("2026-12-08T12:00:00Z")),
        None
    );
}

#[test]
fn of_rates_observed_at_the_same_moment_the_one_given_last_wins() {
    let first = provider_rate("EUR", "USD", "1.08", "2026-12-08T00:00:00Z");
    let second = provider_rate("EUR", "USD", "1.09", "2026-12-08T00:00:00Z");
    let at = at("2026-12-08T12:00:00Z");

    for (rates, expected) in [
        (vec![first.clone(), second.clone()], "1.09"),
        (vec![second, first], "1.08"),
    ] {
        let effective = rate_set(rates)
            .effective_rate(currency("EUR"), currency("USD"), at)
            .unwrap();

        assert_eq!(effective.rate, rate(expected));
    }
}

#[test]
fn of_pinned_manual_rates_observed_at_the_same_moment_the_one_given_last_wins() {
    let first = manual_rate("EUR", "USD", "1.10", true, "2026-12-08T00:00:00Z");
    let second = manual_rate("EUR", "USD", "1.11", true, "2026-12-08T00:00:00Z");
    let at = at("2026-12-08T12:00:00Z");

    for (rates, expected) in [
        (vec![first.clone(), second.clone()], "1.11"),
        (vec![second, first], "1.10"),
    ] {
        let effective = rate_set(rates)
            .effective_rate(currency("EUR"), currency("USD"), at)
            .unwrap();

        assert_eq!(effective.rate, rate(expected));
        assert_eq!(effective.source, RateSource::Manual);
    }
}
