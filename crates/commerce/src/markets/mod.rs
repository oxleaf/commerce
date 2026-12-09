//! What a site configures in code: its purchasable content types and its markets (spec
//! `catalog.md` 4).
//!
//! A site describes them with a [`CommerceBuilder`] in the closure of
//! [`crate::CommerceServiceProvider::new`]. At boot, [`check`] turns the builder into the
//! [`CommerceSettings`] every operation reads, or fails the boot with the first problem.

mod check;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "C-05's `Read` implementation delegates to it")
)]
mod reads;

use oxleaf::schema::{ContentType, Label};
use oxleaf_money::Currency;

pub(crate) use check::check;
#[cfg_attr(
    not(test),
    expect(
        unused_imports,
        reason = "C-05's `Read` implementation delegates to it"
    )
)]
pub(crate) use reads::MarketList;

/// A market: a handle, a label, the sites it sells on and the currencies it prices in.
///
/// ```ignore
/// Market::new("eu")
///     .label(Label::new("Europe").with("nl", "Europa"))
///     .sites(&["demo-en", "demo-nl"])
///     .currencies(&["EUR", "USD", "GBP"])
///     .default_currency("EUR")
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
}

impl Market {
    /// A market with this handle (`^[a-z][a-z0-9-]{0,31}$`), labelled with its handle, with no
    /// sites and no currencies yet.
    #[must_use]
    pub fn new(handle: &str) -> Market {
        Market {
            handle: handle.to_owned(),
            label: Label::new(handle),
            sites: Vec::new(),
            currencies: Vec::new(),
            default_currency: None,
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
}

/// How a site configures commerce in code, in the closure of
/// [`crate::CommerceServiceProvider::new`]: what shapes the shop, as opposed to the environment
/// settings of [`crate::CommerceConfig`].
///
/// ```ignore
/// CommerceServiceProvider::new(|c| {
///     c.purchasable::<Product>();
///     c.market(Market::new("eu").sites(&["demo-en"]).currencies(&["EUR"]));
/// })
/// ```
#[derive(Clone, Debug, Default)]
pub struct CommerceBuilder {
    purchasable: Vec<&'static str>,
    markets: Vec<Market>,
}

impl CommerceBuilder {
    /// Marks a content type of the site as purchasable: its leaves can have variants. Oxleaf must
    /// register the type too.
    pub fn purchasable<T: ContentType>(&mut self) -> &mut Self {
        self.purchasable.push(T::HANDLE);
        self
    }

    /// Adds a market.
    pub fn market(&mut self, market: Market) -> &mut Self {
        self.markets.push(market);
        self
    }
}

/// The checked configuration, fixed at boot: a singleton of the app's container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CommerceSettings {
    purchasable: Vec<&'static str>,
    markets: Vec<ConfiguredMarket>,
}

/// A market of the checked configuration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ConfiguredMarket {
    pub(crate) handle: String,
    pub(crate) label: Label,
    pub(crate) sites: Vec<String>,
    pub(crate) currencies: Vec<Currency>,
    pub(crate) default_currency: Currency,
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the operations of variants and price lists are their callers"
    )
)]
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

    /// Whether leaves of this content type can have variants.
    pub(crate) fn is_purchasable(&self, content_type: &str) -> bool {
        self.purchasable.contains(&content_type)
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
    fn only_the_configured_types_are_purchasable() {
        let settings = settings();

        assert!(settings.is_purchasable("product"));
        assert!(!settings.is_purchasable("page"));
    }
}
