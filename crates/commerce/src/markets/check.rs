//! The boot checks of the commerce configuration (spec `catalog.md` 4), without an app: the
//! builder and the handles Oxleaf knows go in, the settings or the first problem come out.

use std::fmt;

use oxleaf_money::Currency;

use super::{CommerceBuilder, CommerceSettings, ConfiguredMarket, Market, RateImport};
use crate::ops::input::is_handle;

/// Why commerce refuses to boot. Its text is the spec's, prefixed with `oxleaf-commerce: `.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BootProblem {
    UnregisteredType(String),
    InvalidHandle(String),
    DuplicateMarket(String),
    NoSites(String),
    NoCurrencies(String),
    UnknownSite {
        market: String,
        site: String,
    },
    SiteInTwoMarkets {
        site: String,
        first: String,
        second: String,
    },
    UnknownCurrency {
        market: String,
        code: String,
    },
    ForeignDefault {
        market: String,
        code: String,
    },
    InvalidProviderName(String),
    InvalidImportTime(String),
}

impl fmt::Display for BootProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("oxleaf-commerce: ")?;
        match self {
            BootProblem::UnregisteredType(handle) => {
                write!(f, "purchasable content type {handle} is not registered")
            }
            BootProblem::InvalidHandle(handle) => write!(f, "invalid market handle: {handle}"),
            BootProblem::DuplicateMarket(handle) => write!(f, "duplicate market: {handle}"),
            BootProblem::NoSites(handle) => write!(f, "market {handle} has no sites"),
            BootProblem::NoCurrencies(handle) => write!(f, "market {handle} has no currencies"),
            BootProblem::UnknownSite { market, site } => {
                write!(f, "market {market} names the unknown site {site}")
            }
            BootProblem::SiteInTwoMarkets {
                site,
                first,
                second,
            } => write!(f, "site {site} is in the markets {first} and {second}"),
            BootProblem::UnknownCurrency { market, code } => {
                write!(f, "market {market} names the unknown currency {code}")
            }
            BootProblem::ForeignDefault { market, code } => write!(
                f,
                "the default currency {code} of market {market} is not one of its currencies"
            ),
            BootProblem::InvalidProviderName(name) => {
                write!(f, "invalid rate provider name: {name}")
            }
            BootProblem::InvalidImportTime(time) => {
                write!(f, "invalid rate import time: {time}")
            }
        }
    }
}

/// Checks `builder` against the content types and sites Oxleaf registered, in the order of the
/// spec's table: every purchasable type first, then every market handle, and so on; the name of
/// the rate provider and the time of its daily import last.
///
/// # Errors
///
/// The first [`BootProblem`] found.
pub(crate) fn check(
    builder: &CommerceBuilder,
    content_types: &[&str],
    sites: &[&str],
) -> Result<CommerceSettings, BootProblem> {
    let markets = &builder.markets;

    if let Some(handle) = builder
        .purchasable
        .iter()
        .find(|handle| !content_types.contains(handle))
    {
        return Err(BootProblem::UnregisteredType((*handle).to_owned()));
    }
    if let Some(market) = markets.iter().find(|market| !is_handle(&market.handle)) {
        return Err(BootProblem::InvalidHandle(market.handle.clone()));
    }
    for (index, market) in markets.iter().enumerate() {
        if markets[..index]
            .iter()
            .any(|earlier| earlier.handle == market.handle)
        {
            return Err(BootProblem::DuplicateMarket(market.handle.clone()));
        }
    }
    for market in markets {
        if market.sites.is_empty() {
            return Err(BootProblem::NoSites(market.handle.clone()));
        }
        if market.currencies.is_empty() {
            return Err(BootProblem::NoCurrencies(market.handle.clone()));
        }
    }
    for market in markets {
        if let Some(site) = market
            .sites
            .iter()
            .find(|site| !sites.contains(&site.as_str()))
        {
            return Err(BootProblem::UnknownSite {
                market: market.handle.clone(),
                site: site.clone(),
            });
        }
    }
    for (index, market) in markets.iter().enumerate() {
        for site in &market.sites {
            if let Some(earlier) = markets[..index]
                .iter()
                .find(|earlier| earlier.sites.contains(site))
            {
                return Err(BootProblem::SiteInTwoMarkets {
                    site: site.clone(),
                    first: earlier.handle.clone(),
                    second: market.handle.clone(),
                });
            }
        }
    }
    let mut configured = Vec::with_capacity(markets.len());
    for market in markets {
        configured.push(currencies(market)?);
    }
    for (market, configured) in markets.iter().zip(&mut configured) {
        configured.default_currency = default_currency(market, &configured.currencies)?;
    }
    let provider = builder.rate_provider.0.name();
    if !is_provider_name(provider) {
        return Err(BootProblem::InvalidProviderName(provider.to_owned()));
    }
    if let Some(time) = rate_import_time(builder).filter(|time| !is_time_of_day(time)) {
        return Err(BootProblem::InvalidImportTime(time.to_owned()));
    }

    Ok(CommerceSettings {
        purchasable: builder.purchasable.clone(),
        markets: configured,
        rate_provider: builder.rate_provider.clone(),
    })
}

/// When the daily import of the provider's rates is scheduled, `HH:MM` in UTC: the site's own
/// time, or else the provider's. `None` when the site turned the import off, and when the time is
/// not one [`check`] accepts, so that the boot fails with commerce's own problem rather than in
/// the scheduler.
pub(crate) fn scheduled_rate_import(builder: &CommerceBuilder) -> Option<&'static str> {
    rate_import_time(builder).filter(|time| is_time_of_day(time))
}

/// The time the builder gives the daily import, checked or not; `None` when it is off.
fn rate_import_time(builder: &CommerceBuilder) -> Option<&'static str> {
    match builder.rate_import {
        RateImport::ProviderTime => Some(builder.rate_provider.0.import_at()),
        RateImport::At(time) => Some(time),
        RateImport::Off => None,
    }
}

/// Whether `time` is `HH:MM` from `00:00` to `23:59`, as the scheduler's `daily_at` reads it.
fn is_time_of_day(time: &str) -> bool {
    let bytes = time.as_bytes();
    let digit = |at: usize| {
        bytes
            .get(at)
            .filter(|byte| byte.is_ascii_digit())
            .map(|byte| byte - b'0')
    };
    match (
        bytes.len(),
        digit(0),
        digit(1),
        bytes.get(2),
        digit(3),
        digit(4),
    ) {
        (5, Some(tens), Some(ones), Some(b':'), Some(minute_tens), Some(_)) => {
            tens * 10 + ones < 24 && minute_tens < 6
        }
        _ => false,
    }
}

/// Whether `name` matches `^[a-z][a-z0-9_]*$`, so that the source `provider:<name>` reads back as
/// that provider.
fn is_provider_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|first| first.is_ascii_lowercase())
        && bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

/// The market with its currencies looked up; its default currency is still the first of them.
fn currencies(market: &Market) -> Result<ConfiguredMarket, BootProblem> {
    let currencies = market
        .currencies
        .iter()
        .map(|code| {
            Currency::from_code(code).map_err(|_| BootProblem::UnknownCurrency {
                market: market.handle.clone(),
                code: code.clone(),
            })
        })
        .collect::<Result<Vec<Currency>, BootProblem>>()?;

    Ok(ConfiguredMarket {
        handle: market.handle.clone(),
        label: market.label.clone(),
        sites: market.sites.clone(),
        default_currency: currencies[0],
        currencies,
    })
}

/// The market's default currency: the one it names, which must be one of `currencies`, or the
/// first of them.
fn default_currency(market: &Market, currencies: &[Currency]) -> Result<Currency, BootProblem> {
    let Some(code) = &market.default_currency else {
        return Ok(currencies[0]);
    };

    currencies
        .iter()
        .find(|currency| currency.code() == code)
        .copied()
        .ok_or_else(|| BootProblem::ForeignDefault {
            market: market.handle.clone(),
            code: code.clone(),
        })
}

#[cfg(test)]
mod tests {
    use oxleaf::schema::Label;
    use oxleaf_money::Currency;

    use super::*;
    use crate::markets::{ConfiguredMarket, Market, SharedProvider};

    const CONTENT_TYPES: [&str; 2] = ["page", "product"];
    const SITES: [&str; 3] = ["demo-en", "demo-nl", "brand-b-en"];

    fn eu() -> Market {
        Market::new("eu")
            .label(Label::new("Europe").with("nl", "Europa"))
            .sites(&["demo-en", "demo-nl"])
            .currencies(&["EUR", "USD", "GBP"])
            .default_currency("EUR")
    }

    fn builder(purchasable: &[&'static str], markets: Vec<Market>) -> CommerceBuilder {
        CommerceBuilder {
            purchasable: purchasable.to_vec(),
            markets,
            ..CommerceBuilder::default()
        }
    }

    fn problem(builder: &CommerceBuilder) -> String {
        check(builder, &CONTENT_TYPES, &SITES)
            .expect_err("the configuration is refused")
            .to_string()
    }

    fn currency(code: &str) -> Currency {
        Currency::from_code(code).expect("a known currency")
    }

    #[test]
    fn the_configuration_of_the_spec_is_accepted() {
        let settings = check(&builder(&["product"], vec![eu()]), &CONTENT_TYPES, &SITES)
            .expect("the configuration is accepted");

        assert_eq!(
            settings,
            CommerceSettings {
                purchasable: vec!["product"],
                markets: vec![ConfiguredMarket {
                    handle: "eu".to_owned(),
                    label: Label::new("Europe").with("nl", "Europa"),
                    sites: vec!["demo-en".to_owned(), "demo-nl".to_owned()],
                    currencies: vec![currency("EUR"), currency("USD"), currency("GBP")],
                    default_currency: currency("EUR"),
                }],
                rate_provider: SharedProvider::default(),
            }
        );
    }

    #[test]
    fn a_market_without_a_default_currency_defaults_to_its_first() {
        let market = Market::new("eu")
            .sites(&["demo-en"])
            .currencies(&["USD", "EUR"]);

        let settings = check(&builder(&[], vec![market]), &CONTENT_TYPES, &SITES)
            .expect("the configuration is accepted");

        assert_eq!(settings.markets()[0].default_currency, currency("USD"));
    }

    #[test]
    fn a_market_without_a_label_is_labelled_with_its_handle() {
        let market = Market::new("eu").sites(&["demo-en"]).currencies(&["EUR"]);

        let settings = check(&builder(&[], vec![market]), &CONTENT_TYPES, &SITES)
            .expect("the configuration is accepted");

        assert_eq!(settings.markets()[0].label, Label::new("eu"));
    }

    #[test]
    fn an_unregistered_purchasable_type_is_refused() {
        assert_eq!(
            problem(&builder(&["product", "gadget"], vec![eu()])),
            "oxleaf-commerce: purchasable content type gadget is not registered"
        );
    }

    #[test]
    fn an_invalid_market_handle_is_refused() {
        for handle in ["EU", "1eu", "", "e_u", "a23456789012345678901234567890123"] {
            let market = Market::new(handle).sites(&["demo-en"]).currencies(&["EUR"]);

            assert_eq!(
                problem(&builder(&[], vec![market])),
                format!("oxleaf-commerce: invalid market handle: {handle}")
            );
        }
    }

    #[test]
    fn the_longest_and_shortest_market_handles_are_accepted() {
        for handle in ["e", "a2345678901234567890123456789-12"] {
            let market = Market::new(handle).sites(&["demo-en"]).currencies(&["EUR"]);

            assert!(check(&builder(&[], vec![market]), &CONTENT_TYPES, &SITES).is_ok());
        }
    }

    #[test]
    fn a_duplicate_market_is_refused() {
        let again = Market::new("eu")
            .sites(&["brand-b-en"])
            .currencies(&["EUR"]);

        assert_eq!(
            problem(&builder(&[], vec![eu(), again])),
            "oxleaf-commerce: duplicate market: eu"
        );
    }

    #[test]
    fn a_market_without_sites_is_refused() {
        let market = Market::new("eu").currencies(&["EUR"]);

        assert_eq!(
            problem(&builder(&[], vec![market])),
            "oxleaf-commerce: market eu has no sites"
        );
    }

    #[test]
    fn a_market_without_currencies_is_refused() {
        let market = Market::new("eu").sites(&["demo-en"]);

        assert_eq!(
            problem(&builder(&[], vec![market])),
            "oxleaf-commerce: market eu has no currencies"
        );
    }

    #[test]
    fn an_unknown_site_is_refused() {
        let market = Market::new("eu")
            .sites(&["demo-en", "demo-fr"])
            .currencies(&["EUR"]);

        assert_eq!(
            problem(&builder(&[], vec![market])),
            "oxleaf-commerce: market eu names the unknown site demo-fr"
        );
    }

    #[test]
    fn a_site_in_two_markets_is_refused() {
        let uk = Market::new("uk")
            .sites(&["brand-b-en", "demo-nl"])
            .currencies(&["GBP"]);

        assert_eq!(
            problem(&builder(&[], vec![eu(), uk])),
            "oxleaf-commerce: site demo-nl is in the markets eu and uk"
        );
    }

    #[test]
    fn an_unknown_currency_is_refused() {
        let market = Market::new("eu")
            .sites(&["demo-en"])
            .currencies(&["EUR", "eur"]);

        assert_eq!(
            problem(&builder(&[], vec![market])),
            "oxleaf-commerce: market eu names the unknown currency eur"
        );
    }

    #[test]
    fn a_default_currency_outside_the_currencies_is_refused() {
        let market = Market::new("eu")
            .sites(&["demo-en"])
            .currencies(&["EUR", "USD"])
            .default_currency("GBP");

        assert_eq!(
            problem(&builder(&[], vec![market])),
            "oxleaf-commerce: the default currency GBP of market eu is not one of its currencies"
        );
    }

    /// A provider that publishes nothing, named `name`.
    struct Named(&'static str);

    #[async_trait::async_trait]
    impl crate::fx::RateProvider for Named {
        fn import_at(&self) -> &'static str {
            "16:00"
        }

        fn name(&self) -> &'static str {
            self.0
        }

        fn base(&self) -> Currency {
            currency("USD")
        }

        async fn fetch(&self) -> Result<Vec<crate::fx::ObservedRate>, crate::fx::ProviderError> {
            Ok(Vec::new())
        }
    }

    fn with_provider(name: &'static str) -> CommerceBuilder {
        let mut builder = builder(&[], vec![eu()]);
        builder.rate_provider(Named(name));
        builder
    }

    #[test]
    fn a_rate_provider_name_outside_lowercase_letters_digits_and_underscores_is_refused() {
        for name in ["", "Ecb", "1fx", "_fx", "test-fx", "fx:2", "f x"] {
            assert_eq!(
                problem(&with_provider(name)),
                format!("oxleaf-commerce: invalid rate provider name: {name}")
            );
        }
    }

    #[test]
    fn a_rate_provider_name_of_lowercase_letters_digits_and_underscores_is_accepted() {
        for name in ["t", "ecb", "open_exchange_rates2"] {
            assert!(check(&with_provider(name), &CONTENT_TYPES, &SITES).is_ok());
        }
    }

    fn import_at(builder: &CommerceBuilder) -> Option<&'static str> {
        check(builder, &CONTENT_TYPES, &SITES).expect("the configuration is accepted");
        scheduled_rate_import(builder)
    }

    #[test]
    fn the_daily_import_runs_at_the_provider_s_own_time_by_default() {
        assert_eq!(import_at(&builder(&[], vec![eu()])), Some("16:00"));
    }

    #[test]
    fn a_site_can_move_the_daily_import_or_turn_it_off() {
        let mut moved = builder(&[], vec![eu()]);
        moved.rate_import_at("06:30");
        let mut off = builder(&[], vec![eu()]);
        off.without_scheduled_rate_import();

        assert_eq!(import_at(&moved), Some("06:30"));
        assert_eq!(import_at(&off), None);
    }

    #[test]
    fn an_import_time_outside_00_00_to_23_59_is_refused() {
        for time in ["24:00", "16:60", "6:30", "06:30:00", "0630", "", "ab:cd"] {
            let mut moved = builder(&[], vec![eu()]);
            moved.rate_import_at(time);

            assert_eq!(
                problem(&moved),
                format!("oxleaf-commerce: invalid rate import time: {time}")
            );
            assert_eq!(scheduled_rate_import(&moved), None);
        }
    }

    #[test]
    fn the_first_and_last_minute_of_the_day_are_import_times() {
        for time in ["00:00", "23:59"] {
            let mut moved = builder(&[], vec![eu()]);
            moved.rate_import_at(time);

            assert_eq!(import_at(&moved), Some(time));
        }
    }

    #[test]
    fn the_problems_are_found_in_the_order_of_the_table() {
        let unknown_site = Market::new("a").sites(&["demo-fr"]).currencies(&["EUR"]);
        let no_sites = Market::new("b").currencies(&["EUR"]);

        assert_eq!(
            problem(&builder(&[], vec![unknown_site, no_sites])),
            "oxleaf-commerce: market b has no sites"
        );
    }
}
