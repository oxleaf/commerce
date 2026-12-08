//! Boundaries of spec `catalog.md` 7.2, 8.1 and 9 that the ACs do not pin, tested against
//! the spec's rules with independently computed values.

mod common;

use common::*;
use oxleaf_commerce_pricing::{
    CompanyId, CurrencyMode, CurrencyOffer, CustomerContext, CustomerGroupId, InvalidQuantity,
    MarketHandle, NoPrice, PriceError, PriceListAudience, PriceListId, PriceListKind,
    PriceListSnapshot, PriceListStatus, PriceSource, Quantity, RateLookup, RateSource, SkipReason,
    resolve_price,
};
use oxleaf_money::{Decimal, MoneyError, Rate, RoundingRule};
use uuid::Uuid;

/// `retail` with one more offered currency.
fn retail_offering(code: &str, mode: CurrencyMode) -> PriceListSnapshot {
    let mut retail = retail();
    retail.currencies.push(CurrencyOffer {
        currency: currency(code),
        mode,
    });
    retail
}

fn ecb_with(extra: Vec<oxleaf_commerce_pricing::ExchangeRate>) -> oxleaf_commerce_pricing::RateSet {
    let mut rates = ecb_rates();
    rates.extend(extra);
    rate_set(rates)
}

// ---------------------------------------------------------------------------------
// Effective rate (8.1)
// ---------------------------------------------------------------------------------

#[test]
fn a_rate_observed_exactly_at_the_moment_counts() {
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "USD",
        "1.10",
        false,
        "2026-12-10T12:00:00Z",
    )]);

    let effective = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-10T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.10"));
    assert_eq!(effective.source, RateSource::Manual);
    assert_eq!(effective.observed_at, at("2026-12-10T12:00:00Z"));
    assert!(!effective.stale);
}

#[test]
fn a_pair_whose_rates_are_all_observed_after_the_moment_has_none() {
    let rates = catalog_rates();

    let effective =
        rates.effective_rate(currency("EUR"), currency("USD"), at("2026-12-07T23:59:59Z"));

    assert_eq!(effective, None);
}

#[test]
fn a_cross_rate_is_stale_when_its_older_leg_is_older_than_96_hours() {
    let rates = rate_set(vec![
        provider_rate("EUR", "USD", "1.05", "2026-12-04T00:00:00Z"),
        provider_rate("EUR", "GBP", "0.8412", "2026-12-08T00:00:00Z"),
    ]);

    let effective = rates
        .effective_rate(currency("USD"), currency("GBP"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("0.8011428571428571428571428571"));
    assert_eq!(effective.source, RateSource::Provider("ecb".to_string()));
    assert_eq!(effective.observed_at, at("2026-12-04T00:00:00Z"));
    assert!(effective.stale);
}

#[test]
fn a_cross_rate_leg_observed_after_the_moment_is_ignored() {
    let rates = rate_set(vec![
        provider_rate("EUR", "USD", "1.05", "2026-12-04T00:00:00Z"),
        provider_rate("EUR", "USD", "1.09", "2026-12-09T00:00:00Z"),
        provider_rate("EUR", "GBP", "0.8412", "2026-12-08T00:00:00Z"),
    ]);

    let effective = rates
        .effective_rate(currency("USD"), currency("GBP"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("0.8011428571428571428571428571"));
    assert_eq!(effective.observed_at, at("2026-12-04T00:00:00Z"));
}

#[test]
fn a_manual_cross_rate_newer_than_the_older_provider_leg_wins() {
    // The provider's cross rate is observed at its older leg, 2026-12-04, so a manual
    // rate of 2026-12-05 is newer even though one leg is of 2026-12-08.
    let legs = vec![
        provider_rate("EUR", "USD", "1.05", "2026-12-04T00:00:00Z"),
        provider_rate("EUR", "GBP", "0.8412", "2026-12-08T00:00:00Z"),
    ];
    let mut newer = legs.clone();
    newer.push(manual_rate(
        "USD",
        "GBP",
        "0.80",
        false,
        "2026-12-05T00:00:00Z",
    ));
    let mut older = legs;
    older.push(manual_rate(
        "USD",
        "GBP",
        "0.80",
        false,
        "2026-12-03T00:00:00Z",
    ));
    let moment = at("2026-12-08T12:00:00Z");

    let with_newer = rate_set(newer)
        .effective_rate(currency("USD"), currency("GBP"), moment)
        .unwrap();
    let with_older = rate_set(older)
        .effective_rate(currency("USD"), currency("GBP"), moment)
        .unwrap();

    assert_eq!(with_newer.rate, rate("0.80"));
    assert_eq!(with_newer.source, RateSource::Manual);
    assert_eq!(with_older.rate, rate("0.8011428571428571428571428571"));
    assert_eq!(with_older.source, RateSource::Provider("ecb".to_string()));
}

#[test]
fn an_unpinned_manual_rate_older_than_the_provider_rate_loses() {
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "USD",
        "1.10",
        false,
        "2026-12-07T00:00:00Z",
    )]);

    let effective = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.0832"));
    assert_eq!(effective.source, RateSource::Provider("ecb".to_string()));
}

#[test]
fn the_newest_of_two_pinned_rates_wins_over_newer_unpinned_and_provider_rates() {
    let rates = ecb_with(vec![
        manual_rate("EUR", "USD", "1.10", true, "2026-12-01T00:00:00Z"),
        manual_rate("EUR", "USD", "1.20", true, "2026-12-03T00:00:00Z"),
        manual_rate("EUR", "USD", "1.30", false, "2026-12-07T00:00:00Z"),
    ]);

    let effective = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();

    assert_eq!(effective.rate, rate("1.20"));
    assert_eq!(effective.source, RateSource::Manual);
    assert_eq!(effective.observed_at, at("2026-12-03T00:00:00Z"));
    assert!(effective.stale);
}

#[test]
fn a_pinned_rate_observed_after_the_moment_does_not_hold_yet() {
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "USD",
        "1.10",
        true,
        "2026-12-09T00:00:00Z",
    )]);

    let before = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-08T12:00:00Z"))
        .unwrap();
    let after = rates
        .effective_rate(currency("EUR"), currency("USD"), at("2026-12-09T00:00:00Z"))
        .unwrap();

    assert_eq!(before.rate, rate("1.0832"));
    assert_eq!(after.rate, rate("1.10"));
}

#[test]
fn a_manual_rate_does_not_give_its_inverse() {
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "CHF",
        "0.9354",
        true,
        "2026-12-08T00:00:00Z",
    )]);

    let inverse =
        rates.effective_rate(currency("CHF"), currency("EUR"), at("2026-12-08T12:00:00Z"));

    assert_eq!(inverse, None);
}

#[test]
fn a_manual_rate_is_not_a_leg_of_a_provider_cross_rate() {
    // EUR→CHF is manual only, so (USD, CHF) has no provider cross rate.
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "CHF",
        "0.9354",
        false,
        "2026-12-08T00:00:00Z",
    )]);

    let cross = rates.effective_rate(currency("USD"), currency("CHF"), at("2026-12-08T12:00:00Z"));

    assert_eq!(cross, None);
}

// ---------------------------------------------------------------------------------
// Precedence and candidates (9.1)
// ---------------------------------------------------------------------------------

#[test]
fn a_company_list_wins_over_its_group_list_and_the_default_list() {
    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ACME_CUSTOMER),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1100, "EUR"));
    assert_eq!(price.price_list.kind, PriceListKind::Company);
    assert_eq!(price.skipped, vec![]);
}

#[test]
fn an_anonymous_customer_never_gets_a_group_or_company_list() {
    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.price_list.handle, "retail");
    assert_eq!(
        price.skipped,
        vec![
            skipped("acme", PriceListKind::Company, SkipReason::OtherCustomer),
            skipped("dealers", PriceListKind::Group, SkipReason::OtherCustomer),
        ]
    );
}

#[test]
fn a_group_customer_never_gets_a_company_list() {
    let price = resolve_price(
        &query(HO_RED, 1, "EUR", DEALER),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1200, "EUR"));
    assert_eq!(
        price.skipped,
        vec![skipped(
            "acme",
            PriceListKind::Company,
            SkipReason::OtherCustomer
        )]
    );
}

#[test]
fn a_company_without_a_group_gets_its_company_list_but_no_group_list() {
    let customer = CustomerContext::Company {
        id: ACME,
        group: None,
    };
    let lists = vec![retail(), dealers()];

    let price =
        resolve_price(&query(HO_RED, 1, "EUR", customer), &lists, &catalog_rates()).unwrap();

    assert_eq!(price.price_list.handle, "retail");
    assert_eq!(
        price.skipped,
        vec![skipped(
            "dealers",
            PriceListKind::Group,
            SkipReason::OtherCustomer
        )]
    );
}

#[test]
fn priority_goes_before_handle_and_handles_compare_by_bytes() {
    // "B" (0x42) sorts before "a" (0x61) in byte order; "z" has the higher priority.
    let lists = vec![
        default_list(0x60, "a", 0, 100),
        default_list(0x61, "B", 0, 200),
        default_list(0x62, "z", 1, 300),
        default_list(0x63, "neg", -1, 400),
    ];

    let first = resolve_price(
        &query(HO_RED, 1, "EUR", ANONYMOUS),
        &lists,
        &catalog_rates(),
    )
    .unwrap();
    let without_z = resolve_price(
        &query(HO_RED, 1, "EUR", ANONYMOUS),
        &lists[..2],
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(first.price_list.handle, "z");
    assert_eq!(without_z.price_list.handle, "B");
}

#[test]
fn skipped_lists_follow_precedence_and_leave_out_candidates_after_the_winner() {
    let empty = PriceListSnapshot {
        prices: vec![],
        ..default_list(0x70, "a-empty", 5, 0)
    };
    let inactive_after = PriceListSnapshot {
        status: PriceListStatus::Inactive,
        ..default_list(0x71, "c-inactive", 0, 300)
    };
    let lists = vec![
        default_list(0x72, "d-after", 0, 400),
        inactive_after,
        default_list(0x73, "b-win", 5, 200),
        empty,
        dealers(),
        acme(),
    ];

    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ANONYMOUS),
        &lists,
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.price_list.handle, "b-win");
    assert_eq!(
        price.skipped,
        vec![
            skipped("acme", PriceListKind::Company, SkipReason::OtherCustomer),
            skipped("dealers", PriceListKind::Group, SkipReason::OtherCustomer),
            skipped("a-empty", PriceListKind::Default, SkipReason::NoPrice),
            skipped(
                "c-inactive",
                PriceListKind::Default,
                SkipReason::NotInEffect
            ),
        ]
    );
}

#[test]
fn a_list_failing_several_conditions_is_skipped_with_the_first_reason_of_the_spec() {
    let inactive_elsewhere = PriceListSnapshot {
        status: PriceListStatus::Inactive,
        markets: vec![MarketHandle::new("us")],
        ..default_list(0x80, "x-inactive", 0, 100)
    };
    let elsewhere_no_usd = PriceListSnapshot {
        markets: vec![MarketHandle::new("us")],
        ..default_list(0x81, "y-elsewhere", 0, 100)
    };
    let no_usd_other_group = PriceListSnapshot {
        prices: vec![row(HO_RED, 1, 100, "EUR")],
        ..list(
            PriceListId(Uuid::from_u128(0x82)),
            "z-group",
            PriceListAudience::Group(CustomerGroupId(Uuid::from_u128(0x99))),
        )
    };
    let lists = vec![inactive_elsewhere, elsewhere_no_usd, no_usd_other_group];

    let result = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &lists,
        &catalog_rates(),
    );

    assert_eq!(
        result,
        Err(PriceError::NoPrice(NoPrice {
            skipped: vec![
                skipped(
                    "z-group",
                    PriceListKind::Group,
                    SkipReason::CurrencyNotOffered
                ),
                skipped(
                    "x-inactive",
                    PriceListKind::Default,
                    SkipReason::NotInEffect
                ),
                skipped(
                    "y-elsewhere",
                    PriceListKind::Default,
                    SkipReason::NotInMarket
                ),
            ]
        }))
    );
}

#[test]
fn a_company_list_of_another_company_in_the_same_group_is_other_customer() {
    let customer = CustomerContext::Company {
        id: CompanyId(Uuid::from_u128(0x21)),
        group: Some(DEALERS),
    };

    let price = resolve_price(
        &query(HO_RED, 1, "EUR", customer),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1200, "EUR"));
    assert_eq!(
        price.skipped,
        vec![skipped(
            "acme",
            PriceListKind::Company,
            SkipReason::OtherCustomer
        )]
    );
}

// ---------------------------------------------------------------------------------
// Candidates and order (7.2, 9.1)
// ---------------------------------------------------------------------------------

#[test]
fn lists_of_equal_kind_and_priority_are_walked_by_handle_in_byte_order() {
    let lists = vec![
        default_list(0x50, "b", 0, 1000),
        default_list(0x51, "B", 0, 2000),
    ];

    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ANONYMOUS),
        &lists,
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.price_list.handle, "B");
}

#[test]
fn every_list_that_is_no_candidate_is_skipped_with_its_reason() {
    let other_market = PriceListSnapshot {
        markets: vec![MarketHandle::new("us")],
        ..default_list(0x50, "a-us", 0, 900)
    };
    let other_group = PriceListSnapshot {
        prices: vec![row(HO_RED, 1, 800, "EUR")],
        ..list(
            PriceListId(Uuid::from_u128(0x51)),
            "other-group",
            PriceListAudience::Group(CustomerGroupId(Uuid::from_u128(0x99))),
        )
    };
    let other_company = PriceListSnapshot {
        prices: vec![row(HO_RED, 1, 700, "EUR")],
        ..list(
            PriceListId(Uuid::from_u128(0x52)),
            "other-company",
            PriceListAudience::Company(CompanyId(Uuid::from_u128(0x98))),
        )
    };
    let lists = vec![
        retail(),
        dealers(),
        other_market,
        other_group,
        other_company,
        default_list(0x53, "z-after", 0, 600),
    ];

    let price = resolve_price(&query(HO_RED, 1, "EUR", DEALER), &lists, &catalog_rates()).unwrap();

    assert_eq!(price.price_list.handle, "dealers");
    assert_eq!(
        price.skipped,
        vec![
            skipped(
                "other-company",
                PriceListKind::Company,
                SkipReason::OtherCustomer
            ),
            skipped(
                "other-group",
                PriceListKind::Group,
                SkipReason::OtherCustomer
            ),
            skipped("a-us", PriceListKind::Default, SkipReason::NotInMarket),
        ]
    );
}

#[test]
fn a_fixed_currency_uses_its_stored_prices() {
    let mut retail = retail();
    retail.currencies[0].mode = CurrencyMode::Fixed;
    retail.prices = vec![row(HO_RED, 1, 2100, "USD"), row(HO_RED, 1, 1995, "EUR")];

    let price = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &[retail],
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(2100, "USD"));
    assert_eq!(price.source, PriceSource::Stored);
    assert_eq!(price.derivation, None);
}

#[test]
fn ac_price_16_a_derivation_that_cannot_be_calculated_stops_resolution() {
    let mut broken = retail();
    broken.currencies = vec![CurrencyOffer {
        currency: currency("USD"),
        mode: CurrencyMode::Derived {
            rounding: RoundingRule::Increment { step: 0 },
        },
    }];
    // A list of lower precedence that would give a price must not be reached.
    let fallback = PriceListSnapshot {
        handle: "zz-fallback".to_string(),
        priority: -1,
        currencies: vec![CurrencyOffer {
            currency: currency("USD"),
            mode: CurrencyMode::Fixed,
        }],
        prices: vec![row(HO_RED, 1, 2500, "USD")],
        ..default_list(0xa0, "zz-fallback", -1, 100)
    };

    let result = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &[broken, fallback],
        &catalog_rates(),
    );

    assert_eq!(
        result,
        Err(PriceError::CalculationFailed {
            handle: "retail".to_string(),
            kind: PriceListKind::Default,
            cause: MoneyError::InvalidRule,
        })
    );
}

// ---------------------------------------------------------------------------------
// In effect (7.2 rule 6)
// ---------------------------------------------------------------------------------

#[test]
fn a_list_is_in_effect_at_its_start() {
    let mut q = query(HO_RED, 1, "EUR", ACME_CUSTOMER);
    q.at = at("2026-12-01T00:00:00Z");

    let price = resolve_price(&q, &catalog(), &catalog_rates()).unwrap();

    assert_eq!(price.unit_price, money(1100, "EUR"));
}

#[test]
fn a_list_is_not_in_effect_at_its_end() {
    let mut q = query(HO_RED, 1, "EUR", ACME_CUSTOMER);
    q.at = at("2027-01-01T00:00:00Z");

    let price = resolve_price(&q, &catalog(), &catalog_rates()).unwrap();

    assert_eq!(price.unit_price, money(1200, "EUR"));
    assert_eq!(
        price.skipped,
        vec![skipped(
            "acme",
            PriceListKind::Company,
            SkipReason::NotInEffect
        )]
    );
}

#[test]
fn an_inactive_list_within_its_dates_is_not_in_effect() {
    let lists = vec![
        PriceListSnapshot {
            status: PriceListStatus::Inactive,
            ..acme()
        },
        dealers(),
    ];

    let price = resolve_price(
        &query(HO_RED, 1, "EUR", ACME_CUSTOMER),
        &lists,
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1200, "EUR"));
    assert_eq!(
        price.skipped,
        vec![skipped(
            "acme",
            PriceListKind::Company,
            SkipReason::NotInEffect
        )]
    );
}

// ---------------------------------------------------------------------------------
// Tiers (7.2 rule 4, 9.1 rule 3)
// ---------------------------------------------------------------------------------

#[test]
fn a_quantity_just_below_a_tier_uses_the_tier_below() {
    let price = resolve_price(
        &query(HO_RED, 9, "EUR", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1995, "EUR"));
    assert_eq!(price.tier.min_quantity.get(), 1);
}

#[test]
fn a_quantity_exactly_on_a_tier_uses_that_tier() {
    let price = resolve_price(
        &query(HO_RED, 10, "EUR", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1750, "EUR"));
    assert_eq!(price.tier.min_quantity.get(), 10);
}

#[test]
fn the_largest_quantity_uses_the_highest_tier() {
    let price = resolve_price(
        &query(HO_RED, i64::MAX, "EUR", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();

    assert_eq!(price.unit_price, money(1750, "EUR"));
    assert_eq!(price.tier.min_quantity.get(), 10);
}

#[test]
fn a_quantity_below_every_tier_gives_no_price_from_that_list() {
    let only_ten = PriceListSnapshot {
        prices: vec![row(HO_RED, 10, 1750, "EUR")],
        ..retail()
    };

    let result = resolve_price(
        &query(HO_RED, 5, "EUR", ANONYMOUS),
        &[only_ten],
        &catalog_rates(),
    );

    assert_eq!(
        result,
        Err(PriceError::NoPrice(NoPrice {
            skipped: vec![skipped(
                "retail",
                PriceListKind::Default,
                SkipReason::NoPrice
            )]
        }))
    );
}

#[test]
fn ac_price_17_a_quantity_of_zero_or_below_cannot_be_made() {
    for units in [0, -1, i64::MIN] {
        assert_eq!(Quantity::new(units), Err(InvalidQuantity(units)));
        assert!(serde_json::from_str::<Quantity>(&units.to_string()).is_err());
    }
    assert_eq!(Quantity::new(1).map(Quantity::get), Ok(1));
}

// ---------------------------------------------------------------------------------
// Derived currencies (7.2 rule 2, 9.1 rule 4)
// ---------------------------------------------------------------------------------

#[test]
fn a_derived_currency_without_a_base_tier_gives_no_price() {
    let result = resolve_price(
        &query(HO_BLUE, 1, "USD", ANONYMOUS),
        &[retail()],
        &catalog_rates(),
    );

    assert_eq!(
        result,
        Err(PriceError::NoPrice(NoPrice {
            skipped: vec![skipped(
                "retail",
                PriceListKind::Default,
                SkipReason::NoPrice
            )]
        }))
    );
}

#[test]
fn a_derived_currency_uses_the_base_tier_of_the_quantity() {
    let price = resolve_price(
        &query(HO_RED, 12, "USD", ANONYMOUS),
        &catalog(),
        &catalog_rates(),
    )
    .unwrap();
    let derivation = price.derivation.unwrap();

    assert_eq!(price.unit_price, money(1899, "USD"));
    assert_eq!(price.tier.min_quantity.get(), 10);
    assert_eq!(derivation.base_amount, money(1750, "EUR"));
    assert_eq!(derivation.exact, decimal("1895.6"));
}

#[test]
fn an_ending_rule_keeps_an_exact_amount_that_already_ends_on_the_remainder() {
    let lists = vec![PriceListSnapshot {
        prices: vec![row(HO_RED, 1, 2000, "EUR")],
        ..retail()
    }];
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "USD",
        "1.0995",
        false,
        "2026-12-14T00:00:00Z",
    )]);

    let price = resolve_price(&query(HO_RED, 1, "USD", ANONYMOUS), &lists, &rates).unwrap();

    assert_eq!(price.unit_price, money(2199, "USD"));
}

#[test]
fn a_margin_is_applied_before_increment_rounding() {
    let lists = vec![retail_offering(
        "CHF",
        CurrencyMode::DerivedMargin {
            margin: rate("0.10"),
            rounding: RoundingRule::Increment { step: 5 },
        },
    )];
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "CHF",
        "0.9354",
        false,
        "2026-12-14T00:00:00Z",
    )]);

    let price = resolve_price(&query(HO_RED, 1, "CHF", ANONYMOUS), &lists, &rates).unwrap();
    let derivation = price.derivation.unwrap();

    assert_eq!(price.unit_price, money(2055, "CHF"));
    assert_eq!(price.source, PriceSource::Derived);
    assert_eq!(derivation.exact, decimal("2052.7353"));
    assert_eq!(derivation.margin, Some(rate("0.10")));
    assert_eq!(derivation.rounding, RoundingRule::Increment { step: 5 });
}

#[test]
fn the_lowest_margin_shrinks_the_price_to_one_hundredth() {
    let lists = vec![retail_offering(
        "CHF",
        CurrencyMode::DerivedMargin {
            margin: rate("-0.99"),
            rounding: RoundingRule::Minor,
        },
    )];
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "CHF",
        "1.0832",
        false,
        "2026-12-14T00:00:00Z",
    )]);

    let price = resolve_price(&query(HO_RED, 1, "CHF", ANONYMOUS), &lists, &rates).unwrap();

    assert_eq!(price.unit_price, money(22, "CHF"));
    assert_eq!(price.derivation.unwrap().exact, decimal("21.60984"));
}

#[test]
fn a_derived_currency_with_three_decimals_scales_by_its_exponent() {
    let lists = vec![retail_offering(
        "KWD",
        CurrencyMode::Derived {
            rounding: RoundingRule::Minor,
        },
    )];
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "KWD",
        "0.3312",
        false,
        "2026-12-14T00:00:00Z",
    )]);

    let price = resolve_price(&query(HO_RED, 1, "KWD", ANONYMOUS), &lists, &rates).unwrap();

    assert_eq!(price.unit_price, money(6607, "KWD"));
    assert_eq!(price.derivation.unwrap().exact, decimal("6607.44"));
}

#[test]
fn a_list_with_a_zero_decimal_base_derives_into_a_two_decimal_currency() {
    let jpy_list = PriceListSnapshot {
        base_currency: currency("JPY"),
        currencies: vec![CurrencyOffer {
            currency: currency("EUR"),
            mode: CurrencyMode::Derived {
                rounding: RoundingRule::Minor,
            },
        }],
        prices: vec![row(HO_RED, 1, 1000, "JPY")],
        ..list(
            PriceListId(Uuid::from_u128(0x90)),
            "japan",
            PriceListAudience::Default,
        )
    };
    let rates = ecb_with(vec![manual_rate(
        "JPY",
        "EUR",
        "0.0062",
        false,
        "2026-12-14T00:00:00Z",
    )]);

    let price = resolve_price(&query(HO_RED, 1, "EUR", ANONYMOUS), &[jpy_list], &rates).unwrap();

    assert_eq!(price.unit_price, money(620, "EUR"));
    assert_eq!(price.derivation.unwrap().base_amount, money(1000, "JPY"));
}

#[test]
fn a_three_decimal_base_derives_into_a_zero_decimal_currency_rounded_up_to_an_ending() {
    let kwd_list = PriceListSnapshot {
        base_currency: currency("KWD"),
        currencies: vec![CurrencyOffer {
            currency: currency("JPY"),
            mode: CurrencyMode::Derived {
                rounding: RoundingRule::Ending {
                    modulus: 10,
                    remainder: 0,
                },
            },
        }],
        prices: vec![row(HO_RED, 1, 12345, "KWD")],
        ..list(
            PriceListId(Uuid::from_u128(0x91)),
            "kuwait",
            PriceListAudience::Default,
        )
    };
    let rates = ecb_with(vec![manual_rate(
        "KWD",
        "JPY",
        "487.5",
        false,
        "2026-12-14T00:00:00Z",
    )]);

    let price = resolve_price(&query(HO_RED, 1, "JPY", ANONYMOUS), &[kwd_list], &rates).unwrap();

    assert_eq!(price.unit_price, money(6020, "JPY"));
    assert_eq!(price.derivation.unwrap().exact, decimal("6018.1875"));
}

#[test]
fn the_base_currency_is_offered_without_being_listed_among_the_currencies() {
    let bare = PriceListSnapshot {
        currencies: vec![],
        ..retail()
    };

    let eur = resolve_price(
        &query(HO_RED, 1, "EUR", ANONYMOUS),
        std::slice::from_ref(&bare),
        &catalog_rates(),
    );
    let usd = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &[bare],
        &catalog_rates(),
    );

    assert_eq!(eur.unwrap().unit_price, money(1995, "EUR"));
    assert_eq!(
        usd,
        Err(PriceError::NoPrice(NoPrice {
            skipped: vec![skipped(
                "retail",
                PriceListKind::Default,
                SkipReason::CurrencyNotOffered
            )]
        }))
    );
}

// ---------------------------------------------------------------------------------
// Overflow (spec 3 rule 1: an error, never a panic)
// ---------------------------------------------------------------------------------

fn huge_retail() -> PriceListSnapshot {
    PriceListSnapshot {
        prices: vec![row(HO_RED, 1, i64::MAX, "EUR")],
        ..retail()
    }
}

#[test]
fn a_derived_price_beyond_the_range_of_money_stops_with_an_error_instead_of_panicking() {
    // i64::MAX EUR × 1.0832 fits a decimal but not an i64 of USD minor units.
    let lists = vec![huge_retail(), default_list(0xa0, "zz-fallback", -1, 100)];

    let result = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &lists,
        &catalog_rates(),
    );

    assert_eq!(
        result,
        Err(calculation_failed("retail", MoneyError::Overflow))
    );
}

#[test]
fn a_conversion_beyond_the_range_of_a_decimal_stops_with_an_error_instead_of_panicking() {
    let rates = ecb_with(vec![manual_rate(
        "EUR",
        "USD",
        "100000000000000000000",
        true,
        "2026-12-14T00:00:00Z",
    )]);

    let result = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &[huge_retail()],
        &rates,
    );

    assert_eq!(
        result,
        Err(calculation_failed("retail", MoneyError::Overflow))
    );
}

#[test]
fn a_margin_beyond_the_range_of_a_decimal_stops_with_an_error_instead_of_panicking() {
    let lists = vec![PriceListSnapshot {
        currencies: vec![CurrencyOffer {
            currency: currency("USD"),
            mode: CurrencyMode::DerivedMargin {
                margin: Rate::new(Decimal::MAX),
                rounding: RoundingRule::Minor,
            },
        }],
        ..retail()
    }];

    let result = resolve_price(
        &query(HO_RED, 1, "USD", ANONYMOUS),
        &lists,
        &catalog_rates(),
    );

    assert_eq!(
        result,
        Err(calculation_failed("retail", MoneyError::Overflow))
    );
}

fn calculation_failed(handle: &str, cause: MoneyError) -> PriceError {
    PriceError::CalculationFailed {
        handle: handle.to_string(),
        kind: PriceListKind::Default,
        cause,
    }
}
