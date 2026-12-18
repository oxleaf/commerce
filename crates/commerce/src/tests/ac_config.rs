//! The site's commerce configuration.

use oxleaf::ContentType;
use serde_json::json;

use super::fixture::{self, Product};
use crate::fx::{ObservedRate, ProviderError, RateProvider};
use crate::markets::{CommerceSettings, MarketList};
use crate::{CommerceBuilder, Market};

/// A content type the fixture does not register with Oxleaf.
#[derive(ContentType)]
#[content_type(non_routable)]
struct Gadget {
    /// The gadget's name.
    title: String,
}

#[laravel::test]
async fn ac_cconf_01_the_market_list_returns_the_configured_market() {
    let app = fixture::catalog().await;
    let input: MarketList = serde_json::from_value(json!({})).expect("the input is `{}`");

    let listed = input.run(&app.resolve::<CommerceSettings>());

    assert_eq!(
        serde_json::to_value(listed).expect("the view serializes"),
        json!({
            "items": [{
                "id": "eu",
                "handle": "eu",
                "label": { "en": "Europe", "nl": "Europa" },
                "sites": ["demo-en", "demo-nl"],
                "currencies": ["EUR", "USD", "GBP"],
                "default_currency": "EUR",
                "tax_origin": null,
                "countries": [],
            }],
        })
    );
}

/// One row of the boot check table: a configuration and the exact text its boot fails with.
type Row = (fn(&mut CommerceBuilder), &'static str);

const ROWS: [Row; 9] = [
    (
        |c| {
            c.purchasable::<Product>().purchasable::<Gadget>();
        },
        "oxleaf-commerce: purchasable content type gadget is not registered",
    ),
    (
        |c| {
            c.market(Market::new("EU").sites(&["demo-en"]).currencies(&["EUR"]));
        },
        "oxleaf-commerce: invalid market handle: EU",
    ),
    (
        |c| {
            c.market(fixture::eu()).market(
                Market::new("eu")
                    .sites(&["brand-b-en"])
                    .currencies(&["EUR"]),
            );
        },
        "oxleaf-commerce: duplicate market: eu",
    ),
    (
        |c| {
            c.market(Market::new("eu").currencies(&["EUR"]));
        },
        "oxleaf-commerce: market eu has no sites",
    ),
    (
        |c| {
            c.market(Market::new("eu").sites(&["demo-en"]));
        },
        "oxleaf-commerce: market eu has no currencies",
    ),
    (
        |c| {
            c.market(Market::new("eu").sites(&["demo-fr"]).currencies(&["EUR"]));
        },
        "oxleaf-commerce: market eu names the unknown site demo-fr",
    ),
    (
        |c| {
            c.market(fixture::eu())
                .market(Market::new("nl").sites(&["demo-nl"]).currencies(&["EUR"]));
        },
        "oxleaf-commerce: site demo-nl is in the markets eu and nl",
    ),
    (
        |c| {
            c.market(
                Market::new("eu")
                    .sites(&["demo-en"])
                    .currencies(&["EUR", "XYZ"]),
            );
        },
        "oxleaf-commerce: market eu names the unknown currency XYZ",
    ),
    (
        |c| {
            c.market(
                Market::new("eu")
                    .sites(&["demo-en"])
                    .currencies(&["EUR", "USD"])
                    .default_currency("GBP"),
            );
        },
        "oxleaf-commerce: the default currency GBP of market eu is not one of its currencies",
    ),
];

#[laravel::test]
async fn ac_cconf_02_each_boot_check_fails_the_boot_with_its_text() {
    for (configure, text) in ROWS {
        let Err(failure) = fixture::builder(configure).try_build().await else {
            panic!("the boot succeeded; expected `{text}`");
        };

        assert_eq!(failure.message, text);
    }
}

/// A provider whose name `provider:<name>` cannot be read back as a rate source.
struct MisnamedProvider;

#[async_trait::async_trait]
impl RateProvider for MisnamedProvider {
    fn import_at(&self) -> &'static str {
        "16:00"
    }

    fn name(&self) -> &'static str {
        "Test-FX"
    }

    fn base(&self) -> oxleaf_money::Currency {
        oxleaf_money::Currency::from_code("USD").expect("USD")
    }

    async fn fetch(&self) -> Result<Vec<ObservedRate>, ProviderError> {
        Ok(Vec::new())
    }
}

#[laravel::test]
async fn a_rate_provider_with_an_invalid_name_fails_the_boot() {
    let Err(failure) = fixture::builder(|c| {
        fixture::configure(c);
        c.rate_provider(MisnamedProvider);
    })
    .try_build()
    .await
    else {
        panic!("the boot succeeded");
    };

    assert_eq!(
        failure.message,
        "oxleaf-commerce: invalid rate provider name: Test-FX"
    );
}

#[laravel::test]
async fn an_invalid_import_time_fails_the_boot_with_commerce_s_problem_not_the_scheduler_s() {
    let Err(failure) = fixture::builder(|c| {
        fixture::configure(c);
        c.rate_import_at("25:00");
    })
    .try_build()
    .await
    else {
        panic!("the boot succeeded");
    };

    assert_eq!(
        failure.message,
        "oxleaf-commerce: invalid rate import time: 25:00"
    );
}

#[laravel::test]
async fn a_market_checks_the_destination_and_method_preferences_of_its_estimates() {
    let market = || fixture::eu().countries(&["NL"]);
    for (market, message) in [
        (
            market().default_country("DE"),
            "market eu does not deliver to DE",
        ),
        (
            market().preferred_shipping_method("DE", "dhl"),
            "market eu does not deliver to DE",
        ),
        (
            market().preferred_shipping_method("NL", "bad!"),
            "invalid preferred shipping method in market eu: bad!",
        ),
        (
            market()
                .preferred_shipping_method("NL", "postnl")
                .preferred_shipping_method("NL", "pickup"),
            "market eu has two preferred shipping methods for NL",
        ),
    ] {
        let Err(failure) = fixture::builder(|c| {
            c.market(market);
        })
        .try_build()
        .await
        else {
            panic!("the boot succeeded, expected {message}");
        };
        assert_eq!(failure.message, format!("oxleaf-commerce: {message}"));
    }
}
