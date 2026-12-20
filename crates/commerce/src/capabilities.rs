//! The capabilities of commerce.
//!
//! A site's own roles hold them, as every key Oxleaf knows: commerce declares no roles, and by
//! default only the administrator holds them. Catalog, customers, rates, tax and shipping are
//! install-wide; prices are held per site, because a price list is for the sites of its markets.
//! Cart permissions are checked on all sites, including sites outside a market.
//! An agent token carries a view capability when its scopes have `view`, and a manage capability
//! when they have `edit`.
//!
//! ```ignore
//! ox.role(
//!     Role::new("shop-manager")
//!         .label("en", "Shop manager")
//!         .capabilities(oxleaf_commerce::capabilities::ALL.map(Capability::from)),
//! );
//! ```

use oxleaf::auth::{ExtensionCapability, LeafAction};
use oxleaf::schema::Label;

/// `commerce.catalog.view`, install-wide: reading options and variants.
pub const CATALOG_VIEW: ExtensionCapability =
    ExtensionCapability::install("commerce.catalog.view").token_with(LeafAction::View);

/// `commerce.catalog.manage`, install-wide: writing options and variants.
pub const CATALOG_MANAGE: ExtensionCapability =
    ExtensionCapability::install("commerce.catalog.manage").token_with(LeafAction::Edit);

/// `commerce.prices.view`, per site: reading price lists, their prices and price resolution.
pub const PRICES_VIEW: ExtensionCapability =
    ExtensionCapability::scoped("commerce.prices.view").token_with(LeafAction::View);

/// `commerce.prices.manage`, per site: writing price lists and prices.
pub const PRICES_MANAGE: ExtensionCapability =
    ExtensionCapability::scoped("commerce.prices.manage").token_with(LeafAction::Edit);

/// `commerce.rates.manage`, install-wide: setting, pinning and clearing exchange rates, and
/// importing them by hand.
pub const RATES_MANAGE: ExtensionCapability =
    ExtensionCapability::install("commerce.rates.manage").token_with(LeafAction::Edit);

/// `commerce.customers.view`, install-wide: reading customer groups and companies.
pub const CUSTOMERS_VIEW: ExtensionCapability =
    ExtensionCapability::install("commerce.customers.view").token_with(LeafAction::View);

/// `commerce.customers.manage`, install-wide: writing customer groups and companies.
pub const CUSTOMERS_MANAGE: ExtensionCapability =
    ExtensionCapability::install("commerce.customers.manage").token_with(LeafAction::Edit);

/// `commerce.tax.view`, install-wide: reading tax categories, zones and rates, and calculating tax.
pub const TAX_VIEW: ExtensionCapability =
    ExtensionCapability::install("commerce.tax.view").token_with(LeafAction::View);

/// `commerce.tax.manage`, install-wide: writing tax zones and rates.
pub const TAX_MANAGE: ExtensionCapability =
    ExtensionCapability::install("commerce.tax.manage").token_with(LeafAction::Edit);

/// `commerce.shipping.view`, install-wide: reading shipping methods and quoting shipping.
pub const SHIPPING_VIEW: ExtensionCapability =
    ExtensionCapability::install("commerce.shipping.view").token_with(LeafAction::View);

/// `commerce.shipping.manage`, install-wide: writing shipping methods.
pub const SHIPPING_MANAGE: ExtensionCapability =
    ExtensionCapability::install("commerce.shipping.manage").token_with(LeafAction::Edit);

/// Reading active carts requires this capability on every site of the installation.
pub const CARTS_VIEW: ExtensionCapability =
    ExtensionCapability::scoped("commerce.carts.view").token_with(LeafAction::View);

/// Editing active carts requires this capability on every site of the installation.
pub const CARTS_MANAGE: ExtensionCapability =
    ExtensionCapability::scoped("commerce.carts.manage").token_with(LeafAction::Edit);

/// List and view orders on the sites on which they were placed.
pub const ORDERS_VIEW: ExtensionCapability =
    ExtensionCapability::scoped("commerce.orders.view").token_with(LeafAction::View);

/// Place, cancel, fulfill and assess orders on a site.
pub const ORDERS_MANAGE: ExtensionCapability =
    ExtensionCapability::scoped("commerce.orders.manage").token_with(LeafAction::Edit);

/// Every capability of commerce: a role that holds all of them manages the whole shop.
pub const ALL: [ExtensionCapability; 15] = [
    CATALOG_VIEW,
    CATALOG_MANAGE,
    PRICES_VIEW,
    PRICES_MANAGE,
    RATES_MANAGE,
    CUSTOMERS_VIEW,
    CUSTOMERS_MANAGE,
    TAX_VIEW,
    TAX_MANAGE,
    SHIPPING_VIEW,
    SHIPPING_MANAGE,
    CARTS_VIEW,
    CARTS_MANAGE,
    ORDERS_VIEW,
    ORDERS_MANAGE,
];

/// The English and Dutch label of each capability of [`ALL`], in its order.
const LABELS: [(&str, &str); 15] = [
    ("View the catalog", "Catalogus bekijken"),
    ("Manage the catalog", "Catalogus beheren"),
    ("View prices", "Prijzen bekijken"),
    ("Manage prices", "Prijzen beheren"),
    ("Manage exchange rates", "Wisselkoersen beheren"),
    (
        "View customer groups and companies",
        "Klantgroepen en bedrijven bekijken",
    ),
    (
        "Manage customer groups and companies",
        "Klantgroepen en bedrijven beheren",
    ),
    ("View tax", "Btw bekijken"),
    ("Manage tax", "Btw beheren"),
    ("View shipping", "Verzending bekijken"),
    ("Manage shipping", "Verzending beheren"),
    ("View active carts", "Actieve winkelwagens bekijken"),
    ("Manage active carts", "Actieve winkelwagens beheren"),
    ("View orders", "Bestellingen bekijken"),
    ("Manage orders", "Bestellingen beheren"),
];

/// Every capability with its English and Dutch label, for the extension's registration.
pub(crate) fn labelled() -> impl Iterator<Item = (ExtensionCapability, Label)> {
    ALL.into_iter()
        .zip(LABELS)
        .map(|(capability, (en, nl))| (capability, Label::new(en).with("nl", nl)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A capability as a table row: key, `site` or `install`, and the token scope.
    fn row(capability: ExtensionCapability) -> (&'static str, &'static str, Option<LeafAction>) {
        let scope = if capability.is_scoped() {
            "site"
        } else {
            "install"
        };
        (capability.key(), scope, capability.token_scope())
    }

    #[test]
    fn the_capabilities_are_the_rows_of_spec_10() {
        let rows: Vec<_> = ALL.into_iter().map(row).collect();

        assert_eq!(
            rows,
            [
                ("commerce.catalog.view", "install", Some(LeafAction::View)),
                ("commerce.catalog.manage", "install", Some(LeafAction::Edit)),
                ("commerce.prices.view", "site", Some(LeafAction::View)),
                ("commerce.prices.manage", "site", Some(LeafAction::Edit)),
                ("commerce.rates.manage", "install", Some(LeafAction::Edit)),
                ("commerce.customers.view", "install", Some(LeafAction::View)),
                (
                    "commerce.customers.manage",
                    "install",
                    Some(LeafAction::Edit)
                ),
                ("commerce.tax.view", "install", Some(LeafAction::View)),
                ("commerce.tax.manage", "install", Some(LeafAction::Edit)),
                ("commerce.shipping.view", "install", Some(LeafAction::View)),
                (
                    "commerce.shipping.manage",
                    "install",
                    Some(LeafAction::Edit)
                ),
                ("commerce.carts.view", "site", Some(LeafAction::View)),
                ("commerce.carts.manage", "site", Some(LeafAction::Edit)),
                ("commerce.orders.view", "site", Some(LeafAction::View)),
                ("commerce.orders.manage", "site", Some(LeafAction::Edit)),
            ]
        );
    }

    #[test]
    fn every_capability_has_an_english_and_a_dutch_label_of_its_own() {
        let mut english = Vec::new();
        for (capability, label) in labelled() {
            let languages: Vec<&str> = label.languages().map(|(language, _)| language).collect();

            assert_eq!(languages, ["en", "nl"], "{}", capability.key());
            assert_ne!(label.en(), label.get("nl"), "{}", capability.key());
            english.push(label.en().to_owned());
        }
        english.sort();
        english.dedup();

        assert_eq!(english.len(), ALL.len(), "two capabilities share a label");
    }
}
