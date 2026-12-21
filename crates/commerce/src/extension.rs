//! [`Commerce`], the Oxleaf extension.

use oxleaf::action::ExtensionBuilder;
use oxleaf::schema::Label;

use crate::ops::{Target, audit};
use crate::{actions, capabilities, messages, reads};

/// Oxleaf Commerce as an Oxleaf extension: the namespace `commerce` and what it registers under
/// it. A site registers it in Oxleaf's `configure`:
///
/// ```ignore
/// ox.extension::<oxleaf_commerce::Commerce>();
/// ```
pub struct Commerce;

/// The tables commerce's migrations create, which only commerce's own actions write.
const TABLES: [&str; 27] = [
    "commerce_order_mails",
    "commerce_payments",
    "commerce_refunds",
    "commerce_order_sequences",
    "commerce_orders",
    "commerce_order_lines",
    "commerce_carts",
    "commerce_cart_lines",
    "commerce_options",
    "commerce_option_values",
    "commerce_variants",
    "commerce_variant_option_values",
    "commerce_leaf_sites",
    "commerce_customer_groups",
    "commerce_companies",
    "commerce_price_lists",
    "commerce_price_list_markets",
    "commerce_price_list_currencies",
    "commerce_prices",
    "commerce_exchange_rates",
    "commerce_tax_zones",
    "commerce_tax_zone_members",
    "commerce_tax_rates",
    "commerce_shipping_methods",
    "commerce_shipping_method_countries",
    "commerce_shipping_rates",
    "commerce_shipping_free_from",
];

impl oxleaf::Extension for Commerce {
    const NAMESPACE: &'static str = "commerce";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn label() -> Label {
        Label::new("Commerce").with("nl", "Commerce")
    }

    fn register(ext: &mut ExtensionBuilder) {
        for table in TABLES {
            ext.table(table);
        }
        for (capability, label) in capabilities::labelled() {
            ext.capability(capability, label);
        }
        for (code, label) in audit::labelled() {
            ext.audit_code(code, label);
        }
        for target in Target::ALL {
            ext.target_kind(target.kind(), target.label());
        }
        actions::register(ext);
        reads::register(ext);
        messages::register(ext);
        crate::orders::messages::register(ext);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::tests::fixture;

    /// Commerce's audit codes, which AC-CREG-01 leaves out: its extension codes.
    #[laravel::test]
    async fn commerce_registers_its_audit_codes() {
        let app = fixture::catalog().await;

        let list = app
            .as_user("ada")
            .read_json("extension_list", json!({}))
            .await
            .expect("the extensions");

        let commerce = &list["items"][0];
        assert_eq!(
            commerce["audit_codes"],
            json!([
                "commerce.carts_pruned",
                "commerce.company_deleted",
                "commerce.customer_group_deleted",
                "commerce.exchange_rate_cleared",
                "commerce.exchange_rate_set",
                "commerce.exchange_rates_imported",
                "commerce.leaf_variants_synced",
                "commerce.markets_pruned",
                "commerce.option_deleted",
                "commerce.order_cancellation",
                "commerce.order_cancelled",
                "commerce.order_expired",
                "commerce.order_fulfilled",
                "commerce.order_mail_requested",
                "commerce.order_mail_updated",
                "commerce.order_paid",
                "commerce.order_placed",
                "commerce.order_vat_reviewed",
                "commerce.payment_reviewed",
                "commerce.payment_started",
                "commerce.payment_updated",
                "commerce.price_list_deleted",
                "commerce.prices_set",
                "commerce.refund_requested",
                "commerce.shipping_method_deleted",
                "commerce.tax_rate_deleted",
                "commerce.tax_zone_deleted",
                "commerce.variant_archived",
                "commerce.variant_unarchived",
            ])
        );
    }
}
