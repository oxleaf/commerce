//! Checkout-specific field problems. Required fields and email use Oxleaf's own keys.

use oxleaf::action::ExtensionBuilder;
use oxleaf::schema::Label;

pub(super) const COUNTRY: &str = "commerce.checkout.countryNotInMarket";
pub(super) const REGION: &str = "commerce.checkout.regionInvalid";
pub(super) const SHIPPING_CONFLICT: &str = "commerce.checkout.shippingConflict";
pub(super) const VAT_INVALID: &str = "commerce.checkout.vatInvalid";

pub(crate) fn register(ext: &mut ExtensionBuilder) {
    for (key, en, nl) in [
        (
            COUNTRY,
            "Choose a country served by this market.",
            "Kies een land waar deze markt levert.",
        ),
        (
            REGION,
            "Choose a region of the address country.",
            "Kies een regio in het land van het adres.",
        ),
        (
            SHIPPING_CONFLICT,
            "Use the billing address or enter a separate delivery address.",
            "Gebruik het factuuradres of geef een apart bezorgadres op.",
        ),
        (
            VAT_INVALID,
            "Correct the VAT number or leave it out.",
            "Corrigeer het btw-nummer of laat het weg.",
        ),
    ] {
        ext.message(key, Label::new(en).with("nl", nl));
    }
}
