//! Integration tests of the package: commerce installed in a test application, as a site installs
//! it, on in-memory SQLite.

use laravel::foundation::ApplicationBuilder;
use laravel::testing::prelude::*;
use oxleaf::action::{ErrorData, ErrorKind};
use oxleaf::auth::{Capability, Role};
use oxleaf::delivery::{BoxFuture, LeafProps, PropValue, PropsContext};
use oxleaf::id::LeafId;
use oxleaf::schema::Rel;
use oxleaf::testing::{Fixture, PropsJsonRenderer, TestApp};
use oxleaf::{ContentType, Error, OxleafServiceProvider};
use oxleaf_commerce::storefront::{ProductData, offers};
use oxleaf_commerce::{Commerce, CommerceConfig, CommerceServiceProvider};
use serde_json::{Map, Value};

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

/// A routable, purchasable content type of the test site, whose pages carry commerce's data.
#[derive(ContentType)]
pub struct Shirt {
    /// The shirt's name.
    pub title: String,
}

/// A routable page that lists some shirts, with an overview of their prices.
#[derive(ContentType)]
pub struct Shelf {
    /// The shelf's name.
    pub title: String,
    /// The shirts on the shelf.
    pub products: Vec<Rel<Shirt>>,
}

/// The site's own props extension of a shelf: `data.offers`, one offer per listed shirt.
fn shelf_offers<'a>(
    cx: &'a PropsContext<'a>,
    props: &'a LeafProps,
) -> BoxFuture<'a, Result<Map<String, Value>, Error>> {
    Box::pin(async move {
        let leaves: Vec<LeafId> = match props.fields.get("products") {
            Some(PropValue::Leaves(shirts)) => shirts.iter().map(|shirt| shirt.id).collect(),
            _ => Vec::new(),
        };
        let offers = offers(cx.site(), &leaves).await?;
        let offers = serde_json::to_value(offers)
            .map_err(|error| Error::new(ErrorKind::Internal, error.to_string(), ErrorData::None))?;
        Ok(Map::from_iter([("offers".to_owned(), offers)]))
    })
}

/// The site of [`configure`] with `Shirt` purchasable, its pages extended with [`ProductData`] and
/// the pages of `Shelf` with [`shelf_offers`], through the public registration a site uses.
fn create_with_storefront() -> Application {
    Application::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_URL", "http://lab.test"),
            ("OXLEAF_SITE_LAB_EN_URL", "http://lab.test"),
            ("DATABASE_URL", "sqlite::memory:"),
        ])
        .with_providers(|providers| {
            providers.add(OxleafServiceProvider::new(|ox| {
                ox.content_type::<Shirt>()
                    .content_type::<Shelf>()
                    .site_group("lab", |group| {
                        group.site("lab-en", |site| site.locale("en"));
                    })
                    .role(Role::new("lab-admin").capabilities([Capability::UsersManage]))
                    .extension::<Commerce>();
                ox.renderer(PropsJsonRenderer::new())
                    .extend("shirt", ProductData)
                    .extend("shelf", shelf_offers);
            }));
            providers.add(CommerceServiceProvider::new(|c| {
                c.purchasable::<Shirt>();
            }));
        })
        .refresh_database()
        .create()
}

#[laravel::test]
async fn the_app_boots_with_the_storefront_on_a_sites_pages() {
    let booted = create_with_storefront().boot().await;

    assert!(booted.is_ok(), "boot failed: {:?}", booted.err());
}

#[laravel::test]
async fn the_app_boots_with_commerce_installed() {
    let booted = create().boot().await;

    assert!(booted.is_ok(), "boot failed: {:?}", booted.err());
}

/// Commerce's tables: the catalog, where each leaf is live, customers, price lists and exchange
/// rates.
const TABLES: [&str; 20] = [
    "commerce_order_mails",
    "commerce_payments",
    "commerce_refunds",
    "commerce_orders",
    "commerce_order_sequences",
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
            "commerce_cart_lines",
            "commerce_carts",
            "commerce_companies",
            "commerce_customer_groups",
            "commerce_exchange_rates",
            "commerce_leaf_sites",
            "commerce_option_values",
            "commerce_options",
            "commerce_order_lines",
            "commerce_order_mails",
            "commerce_order_sequences",
            "commerce_orders",
            "commerce_payments",
            "commerce_price_list_currencies",
            "commerce_price_list_markets",
            "commerce_price_lists",
            "commerce_prices",
            "commerce_refunds",
            "commerce_shipping_free_from",
            "commerce_shipping_method_countries",
            "commerce_shipping_methods",
            "commerce_shipping_rates",
            "commerce_tax_rates",
            "commerce_tax_zone_members",
            "commerce_tax_zones",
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
            "commerce.cart.currencyNotInMarket",
            "commerce.cart.insufficientStock",
            "commerce.cart.noPrice",
            "commerce.cart.shippingMethodUnavailable",
            "commerce.cart.unavailable",
            "commerce.checkout.countryNotInMarket",
            "commerce.checkout.regionInvalid",
            "commerce.checkout.shippingConflict",
            "commerce.checkout.vatInvalid",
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
            "commerce.shipping.countryNotInMarket",
            "commerce.shippingMethod.country.notInMarket",
            "commerce.shippingMethod.currency.notInMarket",
            "commerce.shippingMethod.market.unknown",
            "commerce.shippingMethod.rates.noBase",
            "commerce.sku.invalid",
            "commerce.sku.taken",
            "commerce.tax.noOrigin",
            "commerce.tax.noRate",
            "commerce.taxRate.category.unknown",
            "commerce.taxRate.endsBeforeStart",
            "commerce.taxRate.overlaps",
            "commerce.taxZone.member.taken",
            "commerce.variant.archived",
            "commerce.variant.duplicate_combination",
            "commerce.variant.order_incomplete",
            "commerce.variant.taxCategory.unknown",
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

#[laravel::test]
async fn the_payment_scheduler_command_is_installed_with_the_package() {
    let app = kit_app().await;
    assert!(
        app.command_names()
            .contains(&"commerce:payments-sync".to_owned())
    );
}

#[laravel::test]
async fn the_order_mail_recovery_command_is_registered_on_the_installation() {
    let app = kit_app().await;
    assert!(
        app.command_names()
            .contains(&"commerce:order-mails-send".to_owned())
    );
}

#[laravel::test]
async fn the_mollie_key_is_optional_and_is_not_printed_with_configuration() {
    let app = create();
    assert!(
        app.config()
            .section::<CommerceConfig>()
            .mollie_key
            .is_none()
    );
    let app = configure()
        .with_envs([("COMMERCE_MOLLIE_KEY", "test_fixture")])
        .create();
    let config = app.config().section::<CommerceConfig>();
    assert_eq!(config.mollie_key.as_deref(), Some("test_fixture"));
    assert!(!format!("{config:?}").contains("test_fixture"));
    app.boot()
        .await
        .expect("boot with the installation profile");
}
