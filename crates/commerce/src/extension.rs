//! [`Commerce`], the Oxleaf extension.

use oxleaf::action::ExtensionBuilder;
use oxleaf::schema::Label;

use crate::messages;

/// Oxleaf Commerce as an Oxleaf extension: the namespace `commerce` and what it registers under
/// it. A site registers it in Oxleaf's `configure`:
///
/// ```ignore
/// ox.extension::<oxleaf_commerce::Commerce>();
/// ```
pub struct Commerce;

/// The tables commerce's migrations create, which only commerce's own actions write.
const TABLES: [&str; 11] = [
    "commerce_options",
    "commerce_option_values",
    "commerce_variants",
    "commerce_variant_option_values",
    "commerce_customer_groups",
    "commerce_companies",
    "commerce_price_lists",
    "commerce_price_list_markets",
    "commerce_price_list_currencies",
    "commerce_prices",
    "commerce_exchange_rates",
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
        messages::register(ext);
    }
}
