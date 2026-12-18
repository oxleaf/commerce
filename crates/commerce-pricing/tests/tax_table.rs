//! The tax model: countries, regions and destinations, tax percentages, and the rate a
//! [`TaxTable`] finds for a destination, a category and a moment.

use oxleaf_commerce_pricing::{
    Country, Destination, InvalidTaxPercent, PlaceError, RatePeriod, Region, TaxPercent, TaxRate,
    TaxRates, TaxTable, TaxZone, Timestamp, ZoneRate, periods_overlap,
};
use oxleaf_money::Decimal;

fn country(code: &str) -> Country {
    code.parse().unwrap()
}

fn region(code: &str) -> Region {
    code.parse().unwrap()
}

#[test]
fn an_assigned_country_code_parses() {
    assert_eq!(country("NL").as_str(), "NL");
    assert_eq!(country("GB").as_str(), "GB");
    assert_eq!(country("ZW").as_str(), "ZW");
}

#[test]
fn a_code_that_is_not_an_assigned_country_is_refused() {
    for code in ["XK", "UK", "EL", "EU", "QQ", "nl", "N", "NLD", "", "N1"] {
        assert_eq!(
            code.parse::<Country>(),
            Err(PlaceError::UnknownCountry(code.to_owned())),
            "{code}"
        );
    }
}

#[test]
fn the_eu_holds_its_27_member_states() {
    let members = oxleaf_commerce_pricing::EU_MEMBER_STATES;

    assert_eq!(members.len(), 27);
    for code in ["NL", "DE", "BE", "GR", "HR", "CY", "MT", "IE"] {
        assert!(country(code).is_eu_member(), "{code}");
    }
    for code in ["GB", "NO", "CH", "US", "IS"] {
        assert!(!country(code).is_eu_member(), "{code}");
    }
}

#[test]
fn a_region_code_parses_with_its_country() {
    let canaries = region("ES-CN");

    assert_eq!(canaries.as_str(), "ES-CN");
    assert_eq!(canaries.country(), country("ES"));
    assert_eq!(region("US-CA").as_str(), "US-CA");
    assert_eq!(region("FR-971").as_str(), "FR-971");
    assert_eq!(region("GB-L").as_str(), "GB-L");
}

#[test]
fn a_region_of_the_wrong_shape_is_refused() {
    for code in [
        "ES", "ES-", "ES-CNXX", "es-cn", "ESCN", "ES_CN", "E-CN", "ES-C N",
    ] {
        assert_eq!(
            code.parse::<Region>(),
            Err(PlaceError::InvalidRegion(code.to_owned())),
            "{code}"
        );
    }
}

#[test]
fn a_region_whose_prefix_is_not_an_assigned_country_is_refused() {
    assert_eq!(
        "XK-01".parse::<Region>(),
        Err(PlaceError::UnknownCountry("XK".to_owned()))
    );
}

#[test]
fn a_destination_takes_a_region_of_its_own_country() {
    let canaries = Destination::new(country("ES"), Some(region("ES-CN"))).unwrap();
    let spain = Destination::in_country(country("ES"));

    assert_eq!(canaries.country(), country("ES"));
    assert_eq!(canaries.region(), Some(&region("ES-CN")));
    assert_eq!(spain.region(), None);
}

#[test]
fn a_destination_refuses_a_region_of_another_country() {
    assert_eq!(
        Destination::new(country("PT"), Some(region("ES-CN"))),
        Err(PlaceError::RegionOutsideCountry {
            country: "PT".to_owned(),
            region: "ES-CN".to_owned(),
        })
    );
}

#[test]
fn places_have_their_codes_as_wire_form() {
    let canaries = Destination::new(country("ES"), Some(region("ES-CN"))).unwrap();

    assert_eq!(
        serde_json::to_value(&canaries).unwrap(),
        serde_json::json!({ "country": "ES", "region": "ES-CN" })
    );
    assert_eq!(
        serde_json::to_value(Destination::in_country(country("NL"))).unwrap(),
        serde_json::json!({ "country": "NL", "region": null })
    );
    assert_eq!(
        serde_json::from_value::<Destination>(serde_json::json!({ "country": "NL" })).unwrap(),
        Destination::in_country(country("NL"))
    );
}

#[test]
fn reading_a_place_checks_it() {
    assert!(serde_json::from_value::<Country>(serde_json::json!("XK")).is_err());
    assert!(serde_json::from_value::<Region>(serde_json::json!("es-cn")).is_err());
    assert!(
        serde_json::from_value::<Destination>(
            serde_json::json!({ "country": "PT", "region": "ES-CN" })
        )
        .is_err()
    );
}

#[test]
fn a_destination_with_an_unknown_key_is_refused() {
    assert!(
        serde_json::from_value::<Destination>(
            serde_json::json!({ "country": "ES", "regoin": "ES-CN" })
        )
        .is_err()
    );
}

fn percent(value: &str) -> TaxPercent {
    value.parse().unwrap()
}

#[test]
fn a_tax_percent_is_kept_canonical() {
    assert_eq!(percent("21.0").to_string(), "21");
    assert_eq!(percent("5.5000").to_string(), "5.5");
    assert_eq!(percent("0.00").to_string(), "0");
    assert_eq!(percent("99.9999").to_string(), "99.9999");
    assert_eq!(percent("21.0"), percent("21"));
}

#[test]
fn a_tax_percent_from_0_up_to_but_not_including_100_is_accepted() {
    assert_eq!(percent("0").value(), Decimal::ZERO);
    assert_eq!(percent("12.3456").value(), Decimal::new(123_456, 4));
}

#[test]
fn a_tax_percent_out_of_range_is_refused() {
    for value in ["100", "100.0", "250"] {
        assert_eq!(
            value.parse::<TaxPercent>(),
            Err(InvalidTaxPercent::OutOfRange),
            "{value}"
        );
    }
}

#[test]
fn a_tax_percent_with_more_than_four_decimals_is_refused() {
    for value in ["1.00001", "5.50000", "0.00000"] {
        assert_eq!(
            value.parse::<TaxPercent>(),
            Err(InvalidTaxPercent::TooManyDecimals),
            "{value}"
        );
    }
    assert_eq!(
        TaxPercent::new(Decimal::new(123_456_789, 7)),
        Err(InvalidTaxPercent::TooManyDecimals)
    );
}

#[test]
fn a_tax_percent_that_is_not_a_decimal_is_refused() {
    for value in [
        "", "abc", "21%", "1e2", " 21", "-1", "-0", "-0.0001", "+5", "2_1", "21.", ".5",
    ] {
        assert_eq!(
            value.parse::<TaxPercent>(),
            Err(InvalidTaxPercent::NotADecimal),
            "{value}"
        );
    }
}

#[test]
fn a_tax_percent_has_its_canonical_decimal_string_as_wire_form() {
    assert_eq!(
        serde_json::to_value(percent("21.0")).unwrap(),
        serde_json::json!("21")
    );
    assert_eq!(
        serde_json::from_value::<TaxPercent>(serde_json::json!("5.50")).unwrap(),
        percent("5.5")
    );
    assert!(serde_json::from_value::<TaxPercent>(serde_json::json!("100")).is_err());
    assert!(serde_json::from_value::<TaxPercent>(serde_json::json!(21)).is_err());
}

fn at(instant: &str) -> Timestamp {
    instant.parse().unwrap()
}

fn open_rate(category: &str, rate: &str) -> ZoneRate {
    ZoneRate {
        category: category.to_owned(),
        rate: percent(rate),
        period: RatePeriod::OPEN,
    }
}

fn zone(handle: &str, members: &[(&str, Option<&str>)], rates: Vec<ZoneRate>) -> TaxZone {
    TaxZone {
        handle: handle.to_owned(),
        members: members
            .iter()
            .map(|(code, subdivision)| {
                Destination::new(country(code), subdivision.map(region)).unwrap()
            })
            .collect(),
        rates,
    }
}

/// The zones of the `taxes` fixture: NL 21 / 9, DE 19 / 7, BE 21 / 6, US 0 / 0, ES 21 /
/// 10 and ES-CN 0 / 0, for the categories standard / reduced.
fn fixture_table() -> TaxTable {
    let pair = |standard: &str, reduced: &str| {
        vec![
            open_rate("standard", standard),
            open_rate("reduced", reduced),
        ]
    };
    TaxTable::new([
        zone("nl", &[("NL", None)], pair("21", "9")),
        zone("de", &[("DE", None)], pair("19", "7")),
        zone("be", &[("BE", None)], pair("21", "6")),
        zone("es", &[("ES", None)], pair("21", "10")),
        zone("es-canarias", &[("ES", Some("ES-CN"))], pair("0", "0")),
        zone("export", &[("US", None)], pair("0", "0")),
    ])
}

fn destination(code: &str, subdivision: Option<&str>) -> Destination {
    Destination::new(country(code), subdivision.map(region)).unwrap()
}

fn tax_rate(rate: &str, zone: &str) -> TaxRate {
    TaxRate {
        rate: percent(rate),
        zone: zone.to_owned(),
    }
}

const NOW: &str = "2026-12-15T12:00:00Z";

#[test]
fn a_destination_gets_the_rate_of_its_countrys_zone() {
    let table = fixture_table();

    assert_eq!(
        table.rate(&destination("NL", None), "standard", at(NOW)),
        Some(tax_rate("21", "nl"))
    );
    assert_eq!(
        table.rate(&destination("BE", None), "reduced", at(NOW)),
        Some(tax_rate("6", "be"))
    );
}

#[test]
fn a_region_zone_beats_its_countrys_zone() {
    let table = fixture_table();

    assert_eq!(
        table.rate(&destination("ES", Some("ES-CN")), "standard", at(NOW)),
        Some(tax_rate("0", "es-canarias"))
    );
    assert_eq!(
        table.rate(&destination("ES", None), "standard", at(NOW)),
        Some(tax_rate("21", "es"))
    );
}

#[test]
fn a_region_in_no_zone_falls_back_to_its_countrys_zone() {
    assert_eq!(
        fixture_table().rate(&destination("ES", Some("ES-AN")), "reduced", at(NOW)),
        Some(tax_rate("10", "es"))
    );
}

#[test]
fn a_destination_without_a_region_is_not_in_a_region_zone() {
    let table = TaxTable::new([zone(
        "es-canarias",
        &[("ES", Some("ES-CN"))],
        vec![open_rate("standard", "0")],
    )]);

    assert_eq!(
        table.rate(&destination("ES", None), "standard", at(NOW)),
        None
    );
}

#[test]
fn a_region_zone_without_a_rate_for_the_category_gives_no_rate() {
    let table = TaxTable::new([
        zone("es", &[("ES", None)], vec![open_rate("zero", "0")]),
        zone(
            "es-canarias",
            &[("ES", Some("ES-CN"))],
            vec![open_rate("standard", "0")],
        ),
    ]);

    assert_eq!(
        table.rate(&destination("ES", Some("ES-CN")), "zero", at(NOW)),
        None
    );
}

#[test]
fn a_country_in_no_zone_or_a_category_without_a_rate_gives_no_rate() {
    let table = fixture_table();

    assert_eq!(
        table.rate(&destination("FR", None), "standard", at(NOW)),
        None
    );
    assert_eq!(table.rate(&destination("NL", None), "zero", at(NOW)), None);
}

#[test]
fn the_rate_in_effect_starts_inclusive_and_ends_exclusive() {
    let new_year = at("2027-01-01T00:00:00Z");
    let table = TaxTable::new([zone(
        "nl",
        &[("NL", None)],
        vec![
            ZoneRate {
                category: "standard".to_owned(),
                rate: percent("21"),
                period: RatePeriod {
                    starts_at: None,
                    ends_at: Some(new_year),
                },
            },
            ZoneRate {
                category: "standard".to_owned(),
                rate: percent("22"),
                period: RatePeriod {
                    starts_at: Some(new_year),
                    ends_at: None,
                },
            },
        ],
    )]);
    let nl = destination("NL", None);

    assert_eq!(
        table.rate(&nl, "standard", at("2026-12-31T23:59:00Z")),
        Some(tax_rate("21", "nl"))
    );
    assert_eq!(
        table.rate(&nl, "standard", new_year),
        Some(tax_rate("22", "nl"))
    );
}

#[test]
fn a_rate_that_has_not_started_or_has_ended_is_not_in_effect() {
    let table = TaxTable::new([zone(
        "nl",
        &[("NL", None)],
        vec![ZoneRate {
            category: "standard".to_owned(),
            rate: percent("21"),
            period: RatePeriod {
                starts_at: Some(at("2026-01-01T00:00:00Z")),
                ends_at: Some(at("2027-01-01T00:00:00Z")),
            },
        }],
    )]);
    let nl = destination("NL", None);

    assert_eq!(
        table.rate(&nl, "standard", at("2025-12-31T23:59:59Z")),
        None
    );
    assert_eq!(
        table.rate(&nl, "standard", at("2027-01-01T00:00:00Z")),
        None
    );
}

fn period(starts_at: Option<&str>, ends_at: Option<&str>) -> RatePeriod {
    RatePeriod {
        starts_at: starts_at.map(at),
        ends_at: ends_at.map(at),
    }
}

#[test]
fn periods_that_share_a_moment_overlap() {
    let until_new_year = period(None, Some("2027-01-01T00:00:00Z"));

    assert!(periods_overlap(
        &until_new_year,
        &period(Some("2026-12-30T00:00:00Z"), None)
    ));
    assert!(periods_overlap(&RatePeriod::OPEN, &until_new_year));
    assert!(periods_overlap(&RatePeriod::OPEN, &RatePeriod::OPEN));
    assert!(periods_overlap(
        &period(Some("2026-01-01T00:00:00Z"), Some("2026-12-01T00:00:00Z")),
        &period(Some("2026-06-01T00:00:00Z"), Some("2026-07-01T00:00:00Z"))
    ));
}

#[test]
fn a_period_that_ends_where_another_starts_does_not_overlap_it() {
    let until_new_year = period(None, Some("2027-01-01T00:00:00Z"));
    let from_new_year = period(Some("2027-01-01T00:00:00Z"), None);

    assert!(!periods_overlap(&until_new_year, &from_new_year));
    assert!(!periods_overlap(&from_new_year, &until_new_year));
}

#[test]
fn an_empty_period_overlaps_nothing() {
    let empty = period(Some("2026-06-01T00:00:00Z"), Some("2026-06-01T00:00:00Z"));
    let reversed = period(Some("2026-07-01T00:00:00Z"), Some("2026-06-01T00:00:00Z"));

    assert!(!periods_overlap(&empty, &RatePeriod::OPEN));
    assert!(!periods_overlap(&RatePeriod::OPEN, &reversed));
}
