//! Integration tests of the package: commerce installed in a test application, as a site installs
//! it, on in-memory SQLite.

use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use oxleaf::auth::{Capability, Role};
use oxleaf::testing::{Fixture, TestApp};
use oxleaf::{ContentType, OxleafServiceProvider};
use oxleaf_commerce::{Commerce, CommerceServiceProvider};

/// A purchasable content type of the test site.
#[derive(ContentType)]
#[content_type(non_routable)]
pub struct Product {
    /// The product's name.
    pub title: String,
}

/// A site with one group (`lab`, one site `lab-en`), the content type `Product`, an admin role and
/// commerce: its extension in `configure` and its provider after Oxleaf's.
fn configure() -> ApplicationBuilder {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "http://lab.test"),
            ("OXLEAF_SITE_LAB_EN_URL", "http://lab.test"),
            ("DATABASE_URL", "sqlite::memory:"),
        ])
        .with_providers(|providers| {
            providers.add(OxleafServiceProvider::new(|ox| {
                ox.content_type::<Product>()
                    .site_group("lab", |group| {
                        group.site("lab-en", |site| site.locale("en"));
                    })
                    .role(Role::new("lab-admin").capabilities([Capability::UsersManage]))
                    .extension::<Commerce>();
            }));
            providers.add(CommerceServiceProvider::new(|_| {}));
        })
        .refresh_database()
}

fn create() -> Application {
    configure().create()
}

#[laravel::test]
async fn the_app_boots_with_commerce_installed() {
    let booted = create().boot().await;

    assert!(booted.is_ok(), "boot failed: {:?}", booted.err());
}

/// Commerce's tables: the catalog, where each leaf is live, customers, price lists and exchange
/// rates.
const TABLES: [&str; 12] = [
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
];

#[laravel::test(app = create)]
async fn every_commerce_table_exists_after_migrating(app: Application) {
    for table in TABLES {
        app.assert_database_empty(table).await;
    }
}

/// The UX fixture of core with `Product` and commerce installed, on the database the kit picks
/// (`OXLEAF_TEST_DB`).
async fn kit_app() -> TestApp {
    TestApp::builder()
        .configure(|ox| {
            oxleaf::testing::ux::configure(ox);
            ox.content_type::<Product>().extension::<Commerce>();
        })
        .seed(Fixture::Ux)
        .provider(CommerceServiceProvider::new(|_| {}))
        .build()
        .await
}

/// The commerce item of core's `extension_list` read.
async fn listed_commerce(app: &TestApp) -> serde_json::Value {
    let listed = app
        .as_user("ada")
        .read_json("extension_list", json!({}))
        .await
        .expect("any principal may list the extensions");
    listed["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["namespace"] == "commerce")
        .cloned()
        .expect("commerce is listed")
}

#[laravel::test]
async fn the_extension_is_labelled_commerce_in_english_and_dutch() {
    let app = kit_app().await;

    let commerce = listed_commerce(&app).await;

    assert_eq!(
        commerce["label"],
        json!({ "en": "Commerce", "nl": "Commerce" })
    );
}

#[laravel::test]
async fn the_extension_declares_every_commerce_table() {
    let app = kit_app().await;

    let commerce = listed_commerce(&app).await;

    assert_eq!(
        commerce["tables"],
        json!([
            "commerce_companies",
            "commerce_customer_groups",
            "commerce_exchange_rates",
            "commerce_leaf_sites",
            "commerce_option_values",
            "commerce_options",
            "commerce_price_list_currencies",
            "commerce_price_list_markets",
            "commerce_price_lists",
            "commerce_prices",
            "commerce_variant_option_values",
            "commerce_variants",
        ])
    );
}

#[laravel::test]
async fn the_extension_registers_the_message_keys_of_its_problems() {
    let app = kit_app().await;

    let commerce = listed_commerce(&app).await;

    assert_eq!(
        commerce["messages"],
        json!([
            "commerce.company.unknown",
            "commerce.currency.base_has_mode",
            "commerce.currency.not_in_market",
            "commerce.currency.unknown",
            "commerce.customer_group.unknown",
            "commerce.handle.invalid",
            "commerce.handle.taken",
            "commerce.leaf.not_purchasable",
            "commerce.leaf.trashed",
            "commerce.margin.not_allowed",
            "commerce.margin.range",
            "commerce.market.unknown",
            "commerce.option.unknown",
            "commerce.option_value.unknown",
            "commerce.price.currency_derived",
            "commerce.price.currency_not_offered",
            "commerce.price.tier_one_missing",
            "commerce.price_list.ends_before_start",
            "commerce.price_list.not_for_kind",
            "commerce.rate.invalid",
            "commerce.rate.same_currency",
            "commerce.rounding.invalid",
            "commerce.sku.invalid",
            "commerce.sku.taken",
            "commerce.variant.archived",
            "commerce.variant.duplicate_combination",
            "commerce.variant.order_incomplete",
            "commerce.variant.unknown",
        ])
    );
}

#[laravel::test]
async fn the_rate_import_command_is_registered_in_a_site() {
    let app = kit_app().await;

    assert!(
        app.command_names()
            .contains(&"commerce:exchange-rates-import".to_owned())
    );
}
