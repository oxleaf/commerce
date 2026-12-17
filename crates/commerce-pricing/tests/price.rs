//! AC-PRICE-01..14, price resolution, on the in-memory `catalog` fixture.

mod common;

use common::*;
use oxleaf_commerce_pricing::{
    CurrencyMode, CurrencyOffer, MarketHandle, PriceError, PriceListAudience, PriceListId,
    PriceListKind, PriceListSnapshot, PriceListStatus, PriceQuery, PriceSource, RateSource,
    SkipReason, SkippedList, needs_rates, resolve_price,
};
use oxleaf_money::RoundingRule;
use uuid::Uuid;

#[test]
fn ac_price_01_anonymous_gets_the_stored_retail_price() {
    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1995, "EUR"));
    assert_eq!(price.price_list.handle, "retail");
    assert_eq!(price.price_list.id, RETAIL_ID);
    assert_eq!(price.price_list.kind, PriceListKind::Default);
    assert_eq!(price.tier.min_quantity.get(), 1);
    assert_eq!(price.source, PriceSource::Stored);
    assert_eq!(price.derivation, None);
    assert!(price.prices_include_tax);
}

#[test]
fn ac_price_02_quantity_12_takes_the_tier_of_10() {
    let price = resolve_price(
        &query(HO_RED, 12, "EUR", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1750, "EUR"));
    assert_eq!(price.tier.min_quantity.get(), 10);
}

#[test]
fn ac_price_03_the_dealers_group_gets_its_group_list() {
    let price = resolve_price(
        &query(HO_RED, 1, "EUR", DEALER),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1200, "EUR"));
    assert_eq!(price.price_list.handle, "dealers");
    assert_eq!(price.price_list.kind, PriceListKind::Group);
    assert!(!price.prices_include_tax);
}

#[test]
fn ac_price_04_acme_gets_its_company_list() {
    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ACME_CUSTOMER),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1100, "EUR"));
    assert_eq!(price.price_list.handle, "acme");
    assert_eq!(price.price_list.kind, PriceListKind::Company);
}

#[test]
fn ac_price_05_acme_after_its_list_ended_falls_back_to_dealers() {
    let query = PriceQuery {
        at: at("2027-01-02T00:00:00Z"),
        ..query(HO_RED, 1, "EUR", ACME_CUSTOMER)
    };

    let price = resolve_price(&query, &catalog(), &catalog_rates()).unwrap();

    assert_eq!(price.unit_price, money(1200, "EUR"));
    assert_eq!(price.price_list.handle, "dealers");
    assert!(price.skipped.contains(&SkippedList {
        handle: "acme".to_string(),
        kind: PriceListKind::Company,
        reason: SkipReason::NotInEffect,
    }));
}

#[test]
fn ac_price_12_a_company_list_without_the_variant_is_skipped_with_no_price() {
    let mut dealers = dealers();
    dealers.prices.push(row(HO_BLUE, 1, 1300, "EUR"));
    let lists = vec![retail(), dealers, acme()];

    let price = resolve_price(
        &query(HO_BLUE, 1, "EUR", ACME_CUSTOMER),
        &lists,
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1300, "EUR"));
    assert_eq!(price.price_list.handle, "dealers");
    assert!(price.skipped.contains(&SkippedList {
        handle: "acme".to_string(),
        kind: PriceListKind::Company,
        reason: SkipReason::NoPrice,
    }));
}

#[test]
fn ac_price_13_a_derived_currency_without_a_rate_gives_no_price() {
    let rates = rate_set(vec![provider_rate(
        "EUR",
        "GBP",
        "0.8412",
        "2026-12-08T00:00:00Z",
    )]);

    let Err(PriceError::NoPrice(no_price)) =
        resolve_price(&query(HO_RED, 1, "USD", ANONYMOUS), &catalog(), &rates)
    else {
        panic!("expected no price");
    };

    assert!(no_price.skipped.contains(&SkippedList {
        handle: "retail".to_string(),
        kind: PriceListKind::Default,
        reason: SkipReason::NoRate,
    }));
}

#[test]
fn ac_price_14_the_group_list_with_the_higher_priority_wins() {
    let low = PriceListSnapshot {
        priority: 0,
        prices: vec![row(HO_RED, 1, 1200, "EUR")],
        ..list(
            PriceListId(Uuid::from_u128(0x40)),
            "dealers-a",
            PriceListAudience::Group(DEALERS),
        )
    };
    let high = PriceListSnapshot {
        priority: 5,
        prices: vec![row(HO_RED, 1, 1150, "EUR")],
        ..list(
            PriceListId(Uuid::from_u128(0x41)),
            "dealers-b",
            PriceListAudience::Group(DEALERS),
        )
    };

    for lists in [
        vec![low.clone(), high.clone(), retail()],
        vec![high, low, retail()],
    ] {
        let price =
            resolve_price(&query(HO_RED, 1, "EUR", DEALER), &lists, &catalog_rates()).unwrap();

        assert_eq!(price.price_list.handle, "dealers-b");
        assert_eq!(price.unit_price, money(1150, "EUR"));
    }
}

#[test]
fn ac_price_06_usd_is_derived_from_eur_and_rounded_to_99() {
    let price = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(2199, "USD"));
    assert_eq!(price.source, PriceSource::Derived);
    let derivation = price.derivation.unwrap();
    assert_eq!(derivation.exact, decimal("2160.984"));
    assert_eq!(derivation.rate, rate("1.0832"));
    assert_eq!(derivation.base_amount, money(1995, "EUR"));
    assert_eq!(derivation.margin, None);
}

#[test]
fn ac_price_07_a_pinned_manual_rate_derives_the_price() {
    let mut rates = ecb_rates();
    rates.push(manual_rate(
        "EUR",
        "USD",
        "1.10",
        true,
        "2026-12-01T00:00:00Z",
    ));

    let price = resolve_price(
        &query(HO_RED, 10, "USD", ANONYMOUS),
        &catalog(),
        &rate_set(rates),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1999, "USD"));
    assert_eq!(price.derivation.unwrap().rate_source, RateSource::Manual);
}

#[test]
fn ac_price_08_gbp_is_derived_with_a_margin() {
    let price = resolve_price(
        &query(HO_RED, 1, "GBP", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1762, "GBP"));
    let derivation = price.derivation.unwrap();
    assert_eq!(derivation.margin, Some(rate("0.05")));
    assert_eq!(derivation.exact, decimal("1762.1037"));
}

#[test]
fn ac_price_09_chf_is_rounded_to_a_step_of_5() {
    let mut retail = retail();
    retail.currencies.push(CurrencyOffer {
        currency: currency("CHF"),
        mode: CurrencyMode::Derived {
            rounding: RoundingRule::Increment { step: 5 },
        },
    });
    let mut rates = ecb_rates();
    rates.push(manual_rate(
        "EUR",
        "CHF",
        "0.9354",
        false,
        "2026-12-08T00:00:00Z",
    ));

    let price = resolve_price(
        &query(HO_RED, 1, "CHF", ANONYMOUS),
        &[retail],
        &rate_set(rates),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1865, "CHF"));
}

#[test]
fn ac_price_10_jpy_is_derived_into_a_currency_without_minor_units() {
    let mut retail = retail();
    retail.currencies.push(CurrencyOffer {
        currency: currency("JPY"),
        mode: CurrencyMode::Derived {
            rounding: RoundingRule::Minor,
        },
    });
    let mut rates = ecb_rates();
    rates.push(manual_rate(
        "EUR",
        "JPY",
        "161.25",
        false,
        "2026-12-08T00:00:00Z",
    ));

    let price = resolve_price(
        &query(HO_RED, 1, "JPY", ANONYMOUS),
        &[retail],
        &rate_set(rates),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(3217, "JPY"));
}

#[test]
fn ac_price_11_a_usd_list_derives_gbp_through_the_cross_rate() {
    let us_dealers = PriceListSnapshot {
        base_currency: currency("USD"),
        priority: 1,
        currencies: vec![CurrencyOffer {
            currency: currency("GBP"),
            mode: CurrencyMode::Derived {
                rounding: RoundingRule::Minor,
            },
        }],
        prices: vec![row(HO_RED, 1, 1500, "USD")],
        ..list(
            PriceListId(Uuid::from_u128(0x42)),
            "us-dealers",
            PriceListAudience::Group(DEALERS),
        )
    };
    let dealers = PriceListSnapshot {
        prices: vec![],
        ..dealers()
    };

    let price = resolve_price(
        &query(HO_RED, 1, "GBP", DEALER),
        &[retail(), dealers, us_dealers],
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1165, "GBP"));
    assert_eq!(price.price_list.handle, "us-dealers");
    let derivation = price.derivation.unwrap();
    assert_eq!(derivation.rate, rate("0.7765878877400295420974889217"));
    assert_eq!(derivation.base_amount, money(1500, "USD"));
}

#[test]
fn a_variant_that_is_sellable_where_asked_is_priced_as_sellable() {
    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1995, "EUR"));
    assert!(price.sellable);
}

#[test]
fn a_variant_that_is_not_sellable_is_still_priced() {
    let query = PriceQuery {
        sellable: false,
        ..query(HO_RED, 1, "EUR", ANONYMOUS)
    };

    let price = resolve_price(&query, &catalog(), &catalog_rates()).unwrap();

    assert_eq!(price.unit_price, money(1995, "EUR"));
    assert_eq!(price.price_list.handle, "retail");
    assert!(!price.sellable);
}

#[test]
fn only_a_derived_currency_of_a_list_in_play_needs_the_rates() {
    let needs = |lists: &[PriceListSnapshot], customer, codes: &[&str], moment: &str| {
        let currencies: Vec<_> = codes.iter().map(|code| currency(code)).collect();
        needs_rates(
            lists,
            customer,
            &MarketHandle::new("eu"),
            &currencies,
            at(moment),
        )
    };
    let fixed_usd = PriceListSnapshot {
        currencies: vec![CurrencyOffer {
            currency: currency("USD"),
            mode: CurrencyMode::Fixed,
        }],
        ..retail()
    };
    let dated = PriceListSnapshot {
        starts_at: Some(at("2026-12-01T00:00:00Z")),
        ends_at: Some(at("2027-01-01T00:00:00Z")),
        ..retail()
    };
    let derived_for_dealers = PriceListSnapshot {
        currencies: retail().currencies,
        ..dealers()
    };

    assert!(needs(&catalog(), ANONYMOUS, &["EUR", "USD"], AT));
    assert!(needs(&catalog(), ANONYMOUS, &["GBP"], AT));
    assert!(needs(
        std::slice::from_ref(&dated),
        ANONYMOUS,
        &["USD"],
        "2026-12-01T00:00:00Z"
    ));
    assert!(needs(
        std::slice::from_ref(&derived_for_dealers),
        DEALER,
        &["USD"],
        AT
    ));
    assert!(!needs(&[], ANONYMOUS, &["USD"], AT));
    assert!(!needs(&catalog(), ANONYMOUS, &["EUR"], AT));
    assert!(!needs(&catalog(), ANONYMOUS, &["JPY"], AT));
    assert!(!needs(&[fixed_usd], ANONYMOUS, &["USD"], AT));
    assert!(!needs(
        std::slice::from_ref(&dated),
        ANONYMOUS,
        &["USD"],
        "2027-01-01T00:00:00Z"
    ));
    assert!(!needs(
        &[dated],
        ANONYMOUS,
        &["USD"],
        "2026-11-30T23:59:59Z"
    ));
    assert!(!needs(&[derived_for_dealers], ANONYMOUS, &["USD"], AT));
    assert!(!needs(
        &[PriceListSnapshot {
            status: PriceListStatus::Inactive,
            ..retail()
        }],
        ANONYMOUS,
        &["USD"],
        AT
    ));
    assert!(!needs(
        &[PriceListSnapshot {
            markets: vec![MarketHandle::new("uk")],
            ..retail()
        }],
        ANONYMOUS,
        &["USD"],
        AT
    ));
}
