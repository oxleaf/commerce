//! The shipping quote on the `shipping` fixture's methods of market `eu`: `HO-RED` weighs
//! 450 g and costs 1995 EUR (10 or more: 1750) and 2199 USD.

mod common;

use std::collections::BTreeMap;

use common::currency;
use oxleaf_commerce_pricing::{
    Country, MarketHandle, ShipmentWeight, ShippingMethodSnapshot, ShippingMethodStatus,
    ShippingOption, ShippingQuoteInput, UnavailableReason, WeightTier, quote_shipping,
};
use serde_json::json;

fn country(code: &str) -> Country {
    code.parse().expect("an assigned country")
}

fn tiers(tiers: &[(i64, i64)]) -> Vec<WeightTier> {
    tiers
        .iter()
        .map(|&(min_weight_g, amount)| WeightTier {
            min_weight_g,
            amount,
        })
        .collect()
}

fn method(handle: &str, name: &str, position: i32) -> ShippingMethodSnapshot {
    ShippingMethodSnapshot {
        handle: handle.to_owned(),
        market: MarketHandle::new("eu"),
        name: name.to_owned(),
        carrier: None,
        status: ShippingMethodStatus::Active,
        position,
        prices_include_tax: true,
        max_weight_g: None,
        countries: Vec::new(),
        rates: BTreeMap::new(),
        free_from: BTreeMap::new(),
    }
}

/// The four methods of the `shipping` fixture, at the positions 0 to 3.
fn methods() -> Vec<ShippingMethodSnapshot> {
    let postnl = ShippingMethodSnapshot {
        carrier: Some("PostNL".to_owned()),
        max_weight_g: Some(10_000),
        countries: vec![country("NL")],
        rates: BTreeMap::from([
            (currency("EUR"), tiers(&[(0, 495), (2000, 695)])),
            (currency("USD"), tiers(&[(0, 595)])),
        ]),
        free_from: BTreeMap::from([(currency("EUR"), 10_000)]),
        ..method("postnl", "PostNL", 0)
    };
    let pickup = ShippingMethodSnapshot {
        countries: vec![country("NL")],
        rates: BTreeMap::from([(currency("EUR"), tiers(&[(0, 0)]))]),
        ..method("pickup", "Pick up in store", 1)
    };
    let dhl = ShippingMethodSnapshot {
        carrier: Some("DHL".to_owned()),
        countries: vec![country("BE"), country("DE")],
        rates: BTreeMap::from([(currency("EUR"), tiers(&[(0, 895), (5000, 1295)]))]),
        ..method("dhl-eu", "DHL Europe", 2)
    };
    let world = ShippingMethodSnapshot {
        status: ShippingMethodStatus::Inactive,
        countries: vec![country("US")],
        rates: BTreeMap::from([(currency("EUR"), tiers(&[(0, 2495)]))]),
        ..method("world", "Worldwide", 3)
    };
    vec![postnl, pickup, dhl, world]
}

fn input(to: &str, code: &str, goods_total: i64, weight: ShipmentWeight) -> ShippingQuoteInput {
    ShippingQuoteInput {
        market: MarketHandle::new("eu"),
        currency: currency(code),
        country: country(to),
        goods_total,
        weight,
    }
}

/// The quote for `quantity` × `HO-RED` in EUR to NL, at 1995 each below 10 and 1750 from 10.
fn ho_red_eur(quantity: i64) -> ShippingQuoteInput {
    let each = if quantity >= 10 { 1750 } else { 1995 };
    input(
        "NL",
        "EUR",
        each * quantity,
        ShipmentWeight::Known(450 * quantity),
    )
}

fn option<'a>(options: &'a [ShippingOption], handle: &str) -> &'a ShippingOption {
    options
        .iter()
        .find(|option| option.method == handle)
        .expect("an option for the method")
}

/// The handle, availability, amount and reason of each option, in order.
fn summary(
    options: &[ShippingOption],
) -> Vec<(&str, bool, Option<i64>, Option<UnavailableReason>)> {
    options
        .iter()
        .map(|option| {
            (
                option.method.as_str(),
                option.available,
                option.amount,
                option.reason,
            )
        })
        .collect()
}

#[test]
fn ac_ship_01_each_method_of_the_market_gives_an_option_in_position_order() {
    let options = quote_shipping(&ho_red_eur(1), &methods());

    assert_eq!(
        summary(&options),
        vec![
            ("postnl", true, Some(495), None),
            ("pickup", true, Some(0), None),
            (
                "dhl-eu",
                false,
                None,
                Some(UnavailableReason::CountryNotServed)
            ),
            ("world", false, None, Some(UnavailableReason::Inactive)),
        ]
    );
}

#[test]
fn ac_ship_02_the_rate_is_the_heaviest_tier_at_or_below_the_weight() {
    let options = quote_shipping(&ho_red_eur(5), &methods());

    let postnl = option(&options, "postnl");
    assert_eq!((postnl.amount, postnl.free), (Some(695), false));
}

#[test]
fn ac_ship_03_a_goods_total_at_the_free_from_amount_ships_free() {
    let options = quote_shipping(&ho_red_eur(6), &methods());

    let postnl = option(&options, "postnl");
    assert_eq!(
        (postnl.available, postnl.amount, postnl.free),
        (true, Some(0), true)
    );
}

#[test]
fn ac_ship_04_rates_are_per_currency_without_derivation() {
    let quote = input("NL", "USD", 5 * 2199, ShipmentWeight::Known(5 * 450));

    let options = quote_shipping(&quote, &methods());

    let postnl = option(&options, "postnl");
    assert_eq!(
        (postnl.amount, postnl.currency, postnl.free),
        (Some(595), currency("USD"), false)
    );
    let pickup = option(&options, "pickup");
    assert_eq!(
        (pickup.available, pickup.amount, pickup.reason),
        (false, None, Some(UnavailableReason::NoPriceInCurrency))
    );
}

#[test]
fn ac_ship_06_a_method_serves_only_its_own_countries() {
    let quote = input("DE", "EUR", 12 * 1750, ShipmentWeight::Known(12 * 450));

    let options = quote_shipping(&quote, &methods());

    assert_eq!(option(&options, "dhl-eu").amount, Some(1295));
    for handle in ["postnl", "pickup"] {
        assert_eq!(
            option(&options, handle).reason,
            Some(UnavailableReason::CountryNotServed),
            "{handle}"
        );
    }
}

#[test]
fn ac_ship_08_a_currency_without_rates_gives_no_price() {
    let quote = input("NL", "GBP", 1762, ShipmentWeight::Known(450));

    let options = quote_shipping(&quote, &methods());

    for handle in ["postnl", "pickup"] {
        assert_eq!(
            option(&options, handle).reason,
            Some(UnavailableReason::NoPriceInCurrency),
            "{handle}"
        );
    }
}

#[test]
fn ac_ship_12_a_lower_free_from_makes_a_single_item_ship_free() {
    let mut methods = methods();
    methods[0].free_from = BTreeMap::from([(currency("EUR"), 1000)]);

    let options = quote_shipping(&ho_red_eur(1), &methods);

    let postnl = option(&options, "postnl");
    assert_eq!((postnl.amount, postnl.free), (Some(0), true));
}

#[test]
fn ac_ship_05_a_shipment_above_the_max_weight_is_too_heavy() {
    let options = quote_shipping(&ho_red_eur(23), &methods());

    let postnl = option(&options, "postnl");
    assert_eq!(
        (postnl.available, postnl.amount, postnl.reason),
        (false, None, Some(UnavailableReason::TooHeavy))
    );
    let pickup = option(&options, "pickup");
    assert_eq!((pickup.available, pickup.amount), (true, Some(0)));
}

#[test]
fn ac_ship_07_an_unknown_weight_rules_out_only_methods_that_depend_on_it() {
    let quote = input("NL", "EUR", 1995, ShipmentWeight::Unknown);

    let options = quote_shipping(&quote, &methods());

    let postnl = option(&options, "postnl");
    assert_eq!(
        (postnl.available, postnl.reason),
        (false, Some(UnavailableReason::WeightUnknown))
    );
    let pickup = option(&options, "pickup");
    assert_eq!((pickup.available, pickup.amount), (true, Some(0)));
}

#[test]
fn an_option_serializes_as_the_quote_json() {
    let options = quote_shipping(&ho_red_eur(1), &methods());

    assert_eq!(
        serde_json::to_value(option(&options, "postnl")).expect("an option as JSON"),
        json!({ "method": "postnl", "name": "PostNL", "carrier": "PostNL", "available": true,
            "amount": 495, "currency": "EUR", "prices_include_tax": true, "free": false,
            "reason": null })
    );
    assert_eq!(
        serde_json::to_value(option(&options, "dhl-eu")).expect("an option as JSON"),
        json!({ "method": "dhl-eu", "name": "DHL Europe", "carrier": "DHL", "available": false,
            "amount": null, "currency": "EUR", "prices_include_tax": true, "free": false,
            "reason": "country_not_served" })
    );
}

#[test]
fn every_reason_serializes_in_snake_case() {
    let reasons = [
        UnavailableReason::Inactive,
        UnavailableReason::CountryNotServed,
        UnavailableReason::NoPriceInCurrency,
        UnavailableReason::WeightUnknown,
        UnavailableReason::TooHeavy,
    ];

    let names: Vec<_> = reasons
        .iter()
        .map(|reason| serde_json::to_value(reason).expect("a reason as JSON"))
        .collect();

    assert_eq!(
        names,
        vec![
            json!("inactive"),
            json!("country_not_served"),
            json!("no_price_in_currency"),
            json!("weight_unknown"),
            json!("too_heavy"),
        ]
    );
}

#[test]
fn methods_of_another_market_are_left_out() {
    let mut methods = methods();
    methods[1].market = MarketHandle::new("us");

    let options = quote_shipping(&ho_red_eur(1), &methods);

    let handles: Vec<_> = options
        .iter()
        .map(|option| option.method.as_str())
        .collect();
    assert_eq!(handles, vec!["postnl", "dhl-eu", "world"]);
}

#[test]
fn methods_at_the_same_position_are_ordered_by_handle() {
    let flat = vec![
        method("zeta", "Zeta", 1),
        method("alpha", "Alpha", 1),
        method("last", "Last", 2),
        method("first", "First", 0),
    ];

    let options = quote_shipping(&ho_red_eur(1), &flat);

    let handles: Vec<_> = options
        .iter()
        .map(|option| option.method.as_str())
        .collect();
    assert_eq!(handles, vec!["first", "alpha", "zeta", "last"]);
}

#[test]
fn a_method_without_countries_serves_every_country_of_the_market() {
    let everywhere = ShippingMethodSnapshot {
        rates: BTreeMap::from([(currency("EUR"), tiers(&[(0, 750)]))]),
        ..method("everywhere", "Everywhere", 0)
    };

    let options = quote_shipping(
        &input("US", "EUR", 1995, ShipmentWeight::Known(450)),
        &[everywhere],
    );

    assert_eq!(
        summary(&options),
        vec![("everywhere", true, Some(750), None)]
    );
}

/// A method for which every reason holds on a quote to DE in GBP of 20 kg, or of an unknown
/// weight: inactive, NL only, rates in EUR from 0 and 2000 g, at most 10 kg.
fn failing_everything() -> ShippingMethodSnapshot {
    ShippingMethodSnapshot {
        status: ShippingMethodStatus::Inactive,
        countries: vec![country("NL")],
        rates: BTreeMap::from([(currency("EUR"), tiers(&[(0, 495), (2000, 695)]))]),
        max_weight_g: Some(10_000),
        ..method("strict", "Strict", 0)
    }
}

fn reason(quote: &ShippingQuoteInput, method: ShippingMethodSnapshot) -> Option<UnavailableReason> {
    quote_shipping(quote, &[method])[0].reason
}

#[test]
fn the_first_reason_that_holds_is_given_in_the_spec_order() {
    let heavy = |to, code| input(to, code, 1995, ShipmentWeight::Known(20_000));
    let unknown = |to, code| input(to, code, 1995, ShipmentWeight::Unknown);
    let active = ShippingMethodSnapshot {
        status: ShippingMethodStatus::Active,
        ..failing_everything()
    };

    assert_eq!(
        reason(&heavy("DE", "GBP"), failing_everything()),
        Some(UnavailableReason::Inactive)
    );
    assert_eq!(
        reason(&heavy("DE", "GBP"), active.clone()),
        Some(UnavailableReason::CountryNotServed)
    );
    assert_eq!(
        reason(&unknown("NL", "GBP"), active.clone()),
        Some(UnavailableReason::NoPriceInCurrency)
    );
    assert_eq!(
        reason(&unknown("NL", "EUR"), active.clone()),
        Some(UnavailableReason::WeightUnknown)
    );
    assert_eq!(
        reason(&heavy("NL", "EUR"), active),
        Some(UnavailableReason::TooHeavy)
    );
}

#[test]
fn a_weight_below_every_tier_gives_no_price_in_the_currency() {
    let from_a_kilo = ShippingMethodSnapshot {
        rates: BTreeMap::from([(currency("EUR"), tiers(&[(1000, 500)]))]),
        ..method("bpost", "bpost", 0)
    };

    let quote = input("NL", "EUR", 1995, ShipmentWeight::Known(450));

    assert_eq!(
        reason(&quote, from_a_kilo),
        Some(UnavailableReason::NoPriceInCurrency)
    );
}

#[test]
fn a_tier_applies_from_its_own_weight() {
    let options = quote_shipping(
        &input("NL", "EUR", 1995, ShipmentWeight::Known(2000)),
        &methods(),
    );

    assert_eq!(option(&options, "postnl").amount, Some(695));
}

#[test]
fn a_shipment_at_the_max_weight_still_applies() {
    let options = quote_shipping(
        &input("NL", "EUR", 1995, ShipmentWeight::Known(10_000)),
        &methods(),
    );

    assert_eq!(option(&options, "postnl").amount, Some(695));
}

#[test]
fn an_unknown_weight_rules_out_a_method_with_only_a_max_weight() {
    let capped = ShippingMethodSnapshot {
        rates: BTreeMap::from([(currency("EUR"), tiers(&[(0, 300)]))]),
        max_weight_g: Some(5000),
        ..method("capped", "Capped", 0)
    };

    let quote = input("NL", "EUR", 1995, ShipmentWeight::Unknown);

    assert_eq!(
        reason(&quote, capped),
        Some(UnavailableReason::WeightUnknown)
    );
}

#[test]
fn a_goods_total_equal_to_the_free_from_amount_ships_free() {
    let options = quote_shipping(
        &input("NL", "EUR", 10_000, ShipmentWeight::Known(450)),
        &methods(),
    );

    let postnl = option(&options, "postnl");
    assert_eq!((postnl.amount, postnl.free), (Some(0), true));
}

#[test]
fn a_goods_total_below_the_free_from_amount_pays_the_rate() {
    let options = quote_shipping(
        &input("NL", "EUR", 9999, ShipmentWeight::Known(450)),
        &methods(),
    );

    let postnl = option(&options, "postnl");
    assert_eq!((postnl.amount, postnl.free), (Some(495), false));
}

#[test]
fn free_from_counts_only_in_its_own_currency() {
    let options = quote_shipping(
        &input("NL", "USD", 50_000, ShipmentWeight::Known(450)),
        &methods(),
    );

    let postnl = option(&options, "postnl");
    assert_eq!((postnl.amount, postnl.free), (Some(595), false));
}

#[test]
fn free_from_does_not_make_an_unavailable_method_free() {
    let options = quote_shipping(
        &input("NL", "EUR", 50_000, ShipmentWeight::Known(10_350)),
        &methods(),
    );

    let postnl = option(&options, "postnl");
    assert_eq!(
        (postnl.available, postnl.amount, postnl.free, postnl.reason),
        (false, None, false, Some(UnavailableReason::TooHeavy))
    );
}

#[test]
fn free_from_applies_to_an_unknown_weight_when_the_method_does() {
    let flat = ShippingMethodSnapshot {
        rates: BTreeMap::from([(currency("EUR"), tiers(&[(0, 395)]))]),
        free_from: BTreeMap::from([(currency("EUR"), 5000)]),
        ..method("flat", "Flat", 0)
    };

    let options = quote_shipping(&input("NL", "EUR", 6000, ShipmentWeight::Unknown), &[flat]);

    assert_eq!((options[0].amount, options[0].free), (Some(0), true));
}

#[test]
fn a_market_without_methods_quotes_no_options() {
    let quote = ShippingQuoteInput {
        market: MarketHandle::new("us"),
        ..ho_red_eur(1)
    };

    assert_eq!(quote_shipping(&quote, &methods()), Vec::new());
}
