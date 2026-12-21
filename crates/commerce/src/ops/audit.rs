//! The audit codes of commerce's actions that are no core code, each registered with its English
//! and Dutch label. The actions that fit a core code (`created`, `updated`, `reordered`) use that
//! one instead.

use oxleaf::schema::Label;

/// `DeleteOption`.
pub(crate) const OPTION_DELETED: &str = "commerce.option_deleted";
/// `ArchiveVariant`.
pub(crate) const VARIANT_ARCHIVED: &str = "commerce.variant_archived";
/// `UnarchiveVariant`.
pub(crate) const VARIANT_UNARCHIVED: &str = "commerce.variant_unarchived";
/// `SyncLeafVariants`.
pub(crate) const LEAF_VARIANTS_SYNCED: &str = "commerce.leaf_variants_synced";
/// `DeleteCustomerGroup`.
pub(crate) const CUSTOMER_GROUP_DELETED: &str = "commerce.customer_group_deleted";
/// `DeleteCompany`.
pub(crate) const COMPANY_DELETED: &str = "commerce.company_deleted";
/// `DeletePriceList`.
pub(crate) const PRICE_LIST_DELETED: &str = "commerce.price_list_deleted";
/// `SetPrices`.
pub(crate) const PRICES_SET: &str = "commerce.prices_set";
/// `SetExchangeRate`.
pub(crate) const EXCHANGE_RATE_SET: &str = "commerce.exchange_rate_set";
/// `ClearExchangeRate`.
pub(crate) const EXCHANGE_RATE_CLEARED: &str = "commerce.exchange_rate_cleared";
/// `ImportExchangeRates`.
pub(crate) const EXCHANGE_RATES_IMPORTED: &str = "commerce.exchange_rates_imported";
/// `PruneMarkets`.
pub(crate) const MARKETS_PRUNED: &str = "commerce.markets_pruned";

/// `DeleteTaxZone`.
pub(crate) const TAX_ZONE_DELETED: &str = "commerce.tax_zone_deleted";
/// `DeleteTaxRate`.
pub(crate) const TAX_RATE_DELETED: &str = "commerce.tax_rate_deleted";

/// `DeleteShippingMethod`.
pub(crate) const SHIPPING_METHOD_DELETED: &str = "commerce.shipping_method_deleted";

/// `PruneCarts`.
pub(crate) const CARTS_PRUNED: &str = "commerce.carts_pruned";

pub(crate) const ORDER_PLACED: &str = "commerce.order_placed";
pub(crate) const ORDER_CANCELLED: &str = "commerce.order_cancelled";
pub(crate) const ORDER_PAID: &str = "commerce.order_paid";
pub(crate) const ORDER_MAIL_REQUESTED: &str = "commerce.order_mail_requested";
pub(crate) const ORDER_MAIL_UPDATED: &str = "commerce.order_mail_updated";
pub(crate) const ORDER_FULFILLED: &str = "commerce.order_fulfilled";
pub(crate) const ORDER_EXPIRED: &str = "commerce.order_expired";
pub(crate) const ORDER_VAT_REVIEWED: &str = "commerce.order_vat_reviewed";
pub(crate) const ORDER_CANCELLATION: &str = "commerce.order_cancellation";
pub(crate) const PAYMENT_STARTED: &str = "commerce.payment_started";
pub(crate) const PAYMENT_UPDATED: &str = "commerce.payment_updated";
pub(crate) const PAYMENT_REVIEWED: &str = "commerce.payment_reviewed";
pub(crate) const REFUND_REQUESTED: &str = "commerce.refund_requested";

/// Every code with its English and Dutch text.
const CODES: [(&str, &str, &str); 29] = [
    (
        ORDER_MAIL_REQUESTED,
        "Order email requested",
        "Bestelmail aangevraagd",
    ),
    (
        ORDER_MAIL_UPDATED,
        "Order email delivery updated",
        "Bezorgstatus bestelmail bijgewerkt",
    ),
    (
        ORDER_CANCELLATION,
        "Order cancellation",
        "Annulering bestelling",
    ),
    (PAYMENT_STARTED, "Payment requested", "Betaling aangevraagd"),
    (PAYMENT_UPDATED, "Payment updated", "Betaling bijgewerkt"),
    (PAYMENT_REVIEWED, "Payment reviewed", "Betaling beoordeeld"),
    (
        REFUND_REQUESTED,
        "Refund requested",
        "Terugbetaling aangevraagd",
    ),
    (ORDER_PLACED, "Order placed", "Bestelling geplaatst"),
    (ORDER_CANCELLED, "Order cancelled", "Bestelling geannuleerd"),
    (ORDER_PAID, "Order paid", "Bestelling betaald"),
    (ORDER_FULFILLED, "Order fulfilled", "Bestelling afgehandeld"),
    (ORDER_EXPIRED, "Order expired", "Bestelling verlopen"),
    (
        ORDER_VAT_REVIEWED,
        "Order VAT assessed",
        "Btw op bestelling beoordeeld",
    ),
    (
        CARTS_PRUNED,
        "Expired carts removed",
        "Verlopen winkelwagens verwijderd",
    ),
    (OPTION_DELETED, "Option deleted", "Optie verwijderd"),
    (VARIANT_ARCHIVED, "Variant archived", "Variant gearchiveerd"),
    (
        VARIANT_UNARCHIVED,
        "Variant unarchived",
        "Variant uit het archief gehaald",
    ),
    (
        LEAF_VARIANTS_SYNCED,
        "Variants followed their leaf",
        "Varianten volgden hun leaf",
    ),
    (
        CUSTOMER_GROUP_DELETED,
        "Customer group deleted",
        "Klantgroep verwijderd",
    ),
    (COMPANY_DELETED, "Company deleted", "Bedrijf verwijderd"),
    (
        PRICE_LIST_DELETED,
        "Price list deleted",
        "Prijslijst verwijderd",
    ),
    (PRICES_SET, "Prices set", "Prijzen ingesteld"),
    (
        EXCHANGE_RATE_SET,
        "Exchange rate set",
        "Wisselkoers ingesteld",
    ),
    (
        EXCHANGE_RATE_CLEARED,
        "Exchange rate cleared",
        "Wisselkoers gewist",
    ),
    (
        EXCHANGE_RATES_IMPORTED,
        "Exchange rates imported",
        "Wisselkoersen geïmporteerd",
    ),
    (
        MARKETS_PRUNED,
        "Removed markets cleaned up",
        "Verwijderde markten opgeruimd",
    ),
    (TAX_ZONE_DELETED, "Tax zone deleted", "Btw-zone verwijderd"),
    (
        TAX_RATE_DELETED,
        "Tax rate deleted",
        "Btw-tarief verwijderd",
    ),
    (
        SHIPPING_METHOD_DELETED,
        "Shipping method deleted",
        "Verzendmethode verwijderd",
    ),
];

/// Every code with its label, for the extension's registration.
pub(crate) fn labelled() -> impl Iterator<Item = (&'static str, Label)> {
    CODES
        .into_iter()
        .map(|(code, en, nl)| (code, Label::new(en).with("nl", nl)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_code_has_an_english_and_a_dutch_label_of_its_own() {
        for (code, label) in labelled() {
            let languages: Vec<&str> = label.languages().map(|(language, _)| language).collect();

            assert_eq!(languages, ["en", "nl"], "{code}");
            assert_ne!(label.en(), label.get("nl"), "{code}");
        }
    }
}
