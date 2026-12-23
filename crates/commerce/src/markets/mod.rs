//! What a site configures in code: its purchasable content types, its markets and its tax
//! categories.
//!
//! A site describes them with a [`CommerceBuilder`] in the closure of
//! [`crate::CommerceServiceProvider::new`]. At boot, [`check`] turns the builder into the
//! [`CommerceSettings`] every operation reads, or fails the boot with the first problem.

mod check;
mod reads;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use laravel::time::tz::TimeZone;
use oxleaf::schema::{ContentType, Label};
use oxleaf_commerce_pricing::Country;
use oxleaf_money::Currency;

use crate::fx::{EcbProvider, RateProvider};
use crate::payments::PaymentProvider;
use crate::payments::gateways::{Gateways, Registered};
use crate::rates::Provider;
use crate::tax::TaxCategory;

pub(crate) use check::{check, scheduled_rate_import};
pub(crate) use reads::{MarketList, MarketListView};

/// A market: a handle, a label, the sites it sells on, the currencies it prices in, the country
/// whose tax its prices that include tax contain and the countries it delivers to.
///
/// ```ignore
/// Market::new("eu")
///     .label(Label::new("Europe").with("nl", "Europa"))
///     .sites(&["demo-en", "demo-nl"])
///     .currencies(&["EUR", "USD", "GBP"])
///     .default_currency("EUR")
///     .tax_origin("NL")
///     .countries(&["NL", "BE", "DE", "US"])
/// ```
///
/// Nothing is checked until the app boots.
#[derive(Clone, Debug)]
pub struct Market {
    handle: String,
    label: Label,
    sites: Vec<String>,
    currencies: Vec<String>,
    default_currency: Option<String>,
    tax_origin: Option<String>,
    countries: Vec<String>,
    default_country: Option<String>,
    preferred_shipping_methods: Vec<(String, String)>,
}

impl Market {
    /// A market with this handle (`^[a-z][a-z0-9-]{0,31}$`), labelled with its handle, with no
    /// sites, no currencies and no countries yet.
    #[must_use]
    pub fn new(handle: &str) -> Market {
        Market {
            handle: handle.to_owned(),
            label: Label::new(handle),
            sites: Vec::new(),
            currencies: Vec::new(),
            default_currency: None,
            tax_origin: None,
            countries: Vec::new(),
            default_country: None,
            preferred_shipping_methods: Vec::new(),
        }
    }

    /// The market's label, in English and Dutch.
    #[must_use]
    pub fn label(mut self, label: Label) -> Market {
        self.label = label;
        self
    }

    /// The handles of the Oxleaf sites the market sells on. A site belongs to at most one market.
    #[must_use]
    pub fn sites(mut self, sites: &[&str]) -> Market {
        self.sites = sites.iter().map(|&site| site.to_owned()).collect();
        self
    }

    /// The ISO 4217 codes of the currencies the market prices in, such as `"EUR"`.
    #[must_use]
    pub fn currencies(mut self, codes: &[&str]) -> Market {
        self.currencies = codes.iter().map(|&code| code.to_owned()).collect();
        self
    }

    /// The currency the market prices in when nothing asks for another; one of its currencies.
    /// Without it, the first of its currencies.
    #[must_use]
    pub fn default_currency(mut self, code: &str) -> Market {
        self.default_currency = Some(code.to_owned());
        self
    }

    /// The ISO 3166-1 alpha-2 code, in upper case, of the country whose tax rates the market's
    /// prices that include tax contain, such as `"NL"`. Without it the market still prices its
    /// pages, but a tax calculation with a price that includes tax fails.
    #[must_use]
    pub fn tax_origin(mut self, country: &str) -> Market {
        self.tax_origin = Some(country.to_owned());
        self
    }

    /// The ISO 3166-1 alpha-2 codes, in upper case, of the countries the market delivers to, in
    /// the order a checkout offers them, such as `"NL"`; each at most once. The tax origin need
    /// not be one of them. Without them the market still prices its pages, but quotes no shipping.
    #[must_use]
    pub fn countries(mut self, codes: &[&str]) -> Market {
        self.countries = codes.iter().map(|&code| code.to_owned()).collect();
        self
    }

    /// The delivery country to estimate tax and shipping for until a visitor chooses one.
    /// It must be one of the market's delivery countries.
    #[must_use]
    pub fn default_country(mut self, code: &str) -> Market {
        self.default_country = Some(code.to_owned());
        self
    }

    /// The preferred method for estimating delivery to this country. Only a method that
    /// applies to the current cart contributes an estimate. Set at most one per country.
    #[must_use]
    pub fn preferred_shipping_method(mut self, country: &str, method: &str) -> Market {
        self.preferred_shipping_methods
            .push((country.to_owned(), method.to_owned()));
        self
    }
}

/// How a site configures commerce in code, in the closure of
/// [`crate::CommerceServiceProvider::new`]: what shapes the shop, as opposed to the environment
/// settings of [`crate::CommerceConfig`].
///
/// ```ignore
/// CommerceServiceProvider::new(|c| {
///     c.purchasable::<Product>();
///     c.market(Market::new("eu").sites(&["demo-en"]).currencies(&["EUR"]).tax_origin("NL"));
///     c.tax_category("reduced", Label::new("Reduced").with("nl", "Verlaagd"));
///     c.rate_provider(EcbProvider::default());
/// })
/// ```
#[derive(Clone, Debug, Default)]
pub struct CommerceBuilder {
    pub(crate) order_mail: crate::order_mail::Preferences,
    purchasable: Vec<&'static str>,
    markets: Vec<Market>,
    tax_categories: Vec<TaxCategory>,
    rate_provider: SharedProvider,
    rate_import: RateImport,
    order_number_prefix: Option<String>,
    order_number_timezone: Option<String>,
    gateways: Gateways,
    payment_window_hours: Option<u32>,
}

/// When the daily import of the provider's rates runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RateImport {
    /// At the provider's own [`RateProvider::import_at`].
    #[default]
    ProviderTime,
    /// At this `HH:MM` in UTC.
    At(&'static str),
    /// Never: rates arrive only when the import is dispatched by hand.
    Off,
}

impl CommerceBuilder {
    /// The prefix of future order numbers, `ORD-` by default. Changing the prefix keeps
    /// the current month's sequence across all sites.
    pub fn order_number_prefix(&mut self, prefix: &str) -> &mut Self {
        self.order_number_prefix = Some(prefix.to_owned());
        self
    }

    /// The IANA time zone that determines the order number's calendar month, UTC by default.
    /// Placement times stay in UTC.
    pub fn order_number_timezone(&mut self, zone: &str) -> &mut Self {
        self.order_number_timezone = Some(zone.to_owned());
        self
    }

    /// Register a hosted payment provider once under its unique handle. The built-in
    /// `mollie` provider reads the installation's `COMMERCE_MOLLIE_KEY`.
    pub fn payment_provider(&mut self, provider: impl PaymentProvider) -> &mut Self {
        self.gateways.providers.push(Registered(Arc::new(provider)));
        self
    }

    /// Set the gateways a site offers, in checkout order. By default a site has none.
    /// An empty list disables new charges without losing access to existing payments.
    pub fn payment_gateways(&mut self, site: &str, handles: &[&str]) -> &mut Self {
        self.gateways.sites.insert(
            site.to_owned(),
            handles.iter().map(|&name| name.to_owned()).collect(),
        );
        self
    }

    /// Set the path within a site to return to after payment, `/` by default. Start
    /// with a slash and omit the site's own prefix, query parameters and fragments.
    pub fn payment_return_path(&mut self, site: &str, path: &str) -> &mut Self {
        self.gateways
            .return_paths
            .insert(site.to_owned(), path.to_owned());
        self
    }

    /// Set how long a new order accepts payment attempts. The default is 24 hours.
    /// The duration must be positive and existing orders retain their deadlines.
    pub fn payment_window_hours(&mut self, hours: u32) -> &mut Self {
        self.payment_window_hours = Some(hours);
        self
    }

    /// Marks a content type of the site as purchasable: its leaves can have variants. Oxleaf must
    /// register the type too.
    pub fn purchasable<T: ContentType>(&mut self) -> &mut Self {
        self.purchasable.push(T::HANDLE);
        self
    }

    /// Share the editor's statically registered types with the provider.
    pub(crate) fn product_types(&mut self, handles: &[&'static str]) {
        self.purchasable.extend_from_slice(handles);
    }

    /// Adds a market.
    pub fn market(&mut self, market: Market) -> &mut Self {
        self.markets.push(market);
        self
    }

    /// Adds a tax category besides `standard`, which always exists: a handle
    /// (`^[a-z][a-z0-9-]{0,31}$`) that variants and tax rates name, and its label in English and
    /// Dutch. Categories are listed `standard` first, then in the order they are added.
    pub fn tax_category(&mut self, handle: &str, label: Label) -> &mut Self {
        self.tax_categories.push(TaxCategory {
            handle: handle.to_owned(),
            label,
        });
        self
    }

    /// Picks the provider whose rates are imported and are the legs of cross rates. Without this
    /// call it is [`EcbProvider`]. Its name must match `^[a-z][a-z0-9_]*$`.
    pub fn rate_provider(&mut self, provider: impl RateProvider) -> &mut Self {
        self.rate_provider = SharedProvider(Arc::new(provider));
        self
    }

    /// Runs the daily import of the provider's rates at `time`, `HH:MM` in UTC, instead of the
    /// provider's own [`RateProvider::import_at`]. A value outside `00:00` to `23:59` refuses the
    /// boot.
    pub fn rate_import_at(&mut self, time: &'static str) -> &mut Self {
        self.rate_import = RateImport::At(time);
        self
    }

    /// Turns the daily import of the provider's rates off: they then arrive only when the import
    /// is dispatched by hand.
    pub fn without_scheduled_rate_import(&mut self) -> &mut Self {
        self.rate_import = RateImport::Off;
        self
    }
}

/// The configured rate provider, shared by the builder and the settings. Two are equal when their
/// names and bases are: that is all the settings know of a provider.
#[derive(Clone)]
pub(crate) struct SharedProvider(Arc<dyn RateProvider>);

impl Default for SharedProvider {
    fn default() -> Self {
        SharedProvider(Arc::new(EcbProvider::default()))
    }
}

impl fmt::Debug for SharedProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RateProvider")
            .field("name", &self.0.name())
            .field("base", &self.0.base())
            .finish()
    }
}

impl PartialEq for SharedProvider {
    fn eq(&self, other: &Self) -> bool {
        self.0.name() == other.0.name() && self.0.base() == other.0.base()
    }
}

impl Eq for SharedProvider {}

/// The checked configuration, fixed at boot: a singleton of the app's container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommerceSettings {
    pub(crate) order_mail: crate::order_mail::Preferences,
    purchasable: Vec<&'static str>,
    markets: Vec<ConfiguredMarket>,
    tax_categories: Vec<TaxCategory>,
    rate_provider: SharedProvider,
    pub(crate) order_number_prefix: String,
    pub(crate) order_number_timezone: TimeZone,
    pub(crate) gateways: Gateways,
    pub(crate) payment_window: Duration,
}

/// A market of the checked configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfiguredMarket {
    pub(crate) handle: String,
    pub(crate) label: Label,
    pub(crate) sites: Vec<String>,
    pub(crate) currencies: Vec<Currency>,
    pub(crate) default_currency: Currency,
    /// The country whose tax rates its prices that include tax contain; `None` when not set.
    pub(crate) tax_origin: Option<Country>,
    /// The countries it delivers to, in the order a checkout offers them; empty when not set.
    pub(crate) countries: Vec<Country>,
    pub(crate) default_country: Option<Country>,
    pub(crate) preferred_shipping_methods: BTreeMap<Country, String>,
}

impl CommerceSettings {
    /// The markets in declaration order.
    pub(crate) fn markets(&self) -> &[ConfiguredMarket] {
        &self.markets
    }

    /// The market with this handle.
    pub(crate) fn market(&self, handle: &str) -> Option<&ConfiguredMarket> {
        self.markets.iter().find(|market| market.handle == handle)
    }

    /// The market a site belongs to; `None` for a site of no market.
    pub(crate) fn market_of_site(&self, site: &str) -> Option<&ConfiguredMarket> {
        self.markets
            .iter()
            .find(|market| market.sites.iter().any(|candidate| candidate == site))
    }

    /// The tax categories: `standard` first, then in declaration order.
    pub(crate) fn tax_categories(&self) -> &[TaxCategory] {
        &self.tax_categories
    }

    /// Whether leaves of this content type can have variants.
    pub(crate) fn is_purchasable(&self, content_type: &str) -> bool {
        self.purchasable.contains(&content_type)
    }

    /// The provider rates are imported from.
    pub(crate) fn rate_provider(&self) -> &dyn RateProvider {
        &*self.rate_provider.0
    }

    /// The name and base of the provider whose rates are the legs of cross rates.
    pub(crate) fn provider(&self) -> Provider {
        Provider {
            name: self.rate_provider.0.name(),
            base: self.rate_provider.0.base(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> CommerceSettings {
        let mut builder = CommerceBuilder::default();
        builder
            .market(
                Market::new("eu")
                    .sites(&["demo-en", "demo-nl"])
                    .currencies(&["EUR"]),
            )
            .market(
                Market::new("uk")
                    .sites(&["brand-b-en"])
                    .currencies(&["GBP"]),
            );
        builder.purchasable.push("product");

        check(
            &builder,
            &["page", "product"],
            &["demo-en", "demo-nl", "brand-b-en", "lab-en"],
        )
        .expect("the configuration is accepted")
    }

    fn handle(market: Option<&ConfiguredMarket>) -> Option<&str> {
        market.map(|market| market.handle.as_str())
    }

    #[test]
    fn a_site_determines_its_market() {
        let settings = settings();

        assert_eq!(handle(settings.market_of_site("demo-nl")), Some("eu"));
        assert_eq!(handle(settings.market_of_site("brand-b-en")), Some("uk"));
        assert_eq!(handle(settings.market_of_site("lab-en")), None);
    }

    #[test]
    fn a_market_is_found_by_its_handle() {
        let settings = settings();

        assert_eq!(handle(settings.market("uk")), Some("uk"));
        assert_eq!(handle(settings.market("us")), None);
    }

    #[test]
    fn without_a_rate_provider_the_provider_is_ecb_with_base_eur() {
        assert_eq!(
            settings().provider(),
            Provider {
                name: "ecb",
                base: Currency::from_code("EUR").expect("EUR"),
            }
        );
    }

    #[test]
    fn the_settings_hold_the_rate_provider_the_site_gave() {
        let mut builder = CommerceBuilder::default();
        builder.rate_provider(crate::tests::fixture::TestProvider);

        let settings = check(&builder, &[], &[]).expect("the configuration is accepted");

        assert_eq!(
            (
                settings.rate_provider().name(),
                settings.rate_provider().base()
            ),
            ("test", Currency::from_code("USD").expect("USD"))
        );
    }

    #[test]
    fn only_the_configured_types_are_purchasable() {
        let settings = settings();

        assert!(settings.is_purchasable("product"));
        assert!(!settings.is_purchasable("page"));
    }
}
