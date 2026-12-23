//! The `catalog` fixture: core's UX fixture with the purchasable content type `Product` and
//! commerce configured with the market `eu`. The `storefront` fixture adds the routable,
//! purchasable content type `Shirt` with a live tee.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use laravel::http::client;
use oxleaf::action::{Actor, Source};
use oxleaf::auth::{Capability, Role};
use oxleaf::schema::Label;
use oxleaf::testing::seed::By;
use oxleaf::testing::{Fixture, SeedUser, TestApp, TestAppBuilder};
use oxleaf::{ContentType, Oxleaf};
use oxleaf_commerce_pricing::PriceError;
use serde_json::{Value, json};

use crate::catalog::options::{CreateOption, UpdateOption};
use crate::catalog::reads::OptionList;
use crate::catalog::variants::CreateVariant;
use crate::customers::companies::CreateCompany;
use crate::customers::groups::CreateCustomerGroup;
use crate::customers::reads::{CompanyView, CustomerGroupView};
use crate::fx::{ObservedRate, ProviderError, RateProvider};
use crate::markets::CommerceSettings;
use crate::ops::{OpCx, run_in_transaction};
use crate::prices::PriceListView;
use crate::prices::lists::CreatePriceList;
use crate::prices::set_prices::SetPrices;
use crate::rates::store_provider_rates;
use crate::storefront::ProductData;
use crate::{Commerce, CommerceBuilder, CommerceServiceProvider, Market, capabilities};

/// Decodes `$input` into the write `$op` and runs its `validate` and `execute` in one framework
/// transaction as the system, as the dispatcher does, for the action named after `$op`: `Ok` with
/// the outcome, or the error that rolled the transaction back.
macro_rules! dispatch {
    ($app:expr, $op:ident, $input:expr) => {{
        let input: $op = $crate::ops::decode::decode($input).expect("the input decodes");
        $crate::tests::fixture::run_named(
            $app,
            oxleaf::action::Actor::System,
            stringify!($op),
            async move |cx| {
                input.validate(&cx).await?;
                input.execute(&cx).await
            },
        )
        .await
    }};
}
pub(crate) use dispatch;

/// The purchasable content type of the fixture, stored under the data root; a product can hold
/// products, so a leaf moves under another.
#[derive(ContentType)]
#[content_type(children(Self), non_routable)]
pub(crate) struct Product {
    /// The product's name.
    pub(crate) title: String,
}

/// The market `eu`: the sites `demo-en` and `demo-nl` in EUR, USD and GBP.
pub(crate) fn eu() -> Market {
    Market::new("eu")
        .label(Label::new("Europe").with("nl", "Europa"))
        .sites(&["demo-en", "demo-nl"])
        .currencies(&["EUR", "USD", "GBP"])
        .default_currency("EUR")
}

/// The commerce configuration of the fixture: `Product` purchasable, the market `eu`.
pub(crate) fn configure(c: &mut CommerceBuilder) {
    c.purchasable::<Product>().market(eu());
}

/// The fixture's app before it is built, with commerce configured by `commerce`.
pub(crate) fn builder(commerce: impl FnOnce(&mut CommerceBuilder)) -> TestAppBuilder {
    TestApp::builder()
        .configure(registration)
        .seed(Fixture::Ux)
        .provider(CommerceServiceProvider::new(commerce))
}

/// The registration of the fixture: core's UX fixture, `Product` and commerce.
pub(crate) fn registration(ox: &mut Oxleaf) {
    oxleaf::testing::ux::configure(ox);
    ox.content_type::<Product>().extension::<Commerce>();
}

/// The market `uk` of the `commerce_access` fixture: the site `brand-b-en` in GBP.
pub(crate) fn uk() -> Market {
    Market::new("uk")
        .label(Label::new("United Kingdom").with("nl", "Verenigd Koninkrijk"))
        .sites(&["brand-b-en"])
        .currencies(&["GBP"])
        .default_currency("GBP")
}

/// The `commerce_access` fixture's app before it is built: the `catalog` fixture's app with the
/// market `uk`, the site's own roles `shop-manager` (every commerce capability) and `price-viewer`
/// (`commerce.prices.view`), and the users `sam` (shop manager on the site `demo-en`), `max` (shop
/// manager on the site group `demo`) and `vera` (price viewer on the site `demo-en`).
pub(crate) fn access_builder() -> TestAppBuilder {
    with_access(
        registration,
        CommerceServiceProvider::new(|c| {
            configure(c);
            c.market(uk());
        }),
    )
}

/// The same roles and users with the site's choice of Commerce registration.
pub(super) fn with_access(
    register: fn(&mut Oxleaf),
    provider: CommerceServiceProvider,
) -> TestAppBuilder {
    let user = |name, email, assignment| SeedUser {
        name,
        email,
        admin_language: "en",
        assignments: vec![assignment],
    };
    TestApp::builder()
        .configure(move |ox: &mut Oxleaf| {
            register(ox);
            ox.role(
                Role::new("shop-manager")
                    .label("en", "Shop manager")
                    .label("nl", "Winkelbeheerder")
                    .capabilities(capabilities::ALL.map(Capability::from)),
            )
            .role(
                Role::new("price-viewer")
                    .label("en", "Price viewer")
                    .label("nl", "Prijzenlezer")
                    .capabilities([Capability::from(capabilities::PRICES_VIEW)]),
            );
        })
        .seed(Fixture::Ux)
        .provider(provider)
        .user(user(
            "Sam Shop",
            "sam@oxleaf.test",
            ("shop-manager", "demo-en", None),
        ))
        .user(user(
            "Max Manager",
            "max@oxleaf.test",
            ("shop-manager", "demo", None),
        ))
        .user(user(
            "Vera Viewer",
            "vera@oxleaf.test",
            ("price-viewer", "demo-en", None),
        ))
}

/// Seeds the content of the `commerce_access` fixture in the app of [`access_builder`]: the
/// [`complete`] `catalog` fixture and the default list `uk-retail` on the market `uk` with base
/// GBP. Returns `retail`, `dealers`, `acme` and `uk-retail`.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn access_content(app: &TestApp) -> [PriceListView; 4] {
    let [retail, dealers, acme] = complete(app).await;
    let uk_retail = dispatch!(
        app,
        CreatePriceList,
        json!({
            "handle": "uk-retail",
            "name": "UK retail",
            "kind": "default",
            "base_currency": "GBP",
            "prices_include_tax": true,
            "markets": ["uk"],
        })
    )
    .expect("the list uk-retail")
    .output;
    [retail, dealers, acme, uk_retail]
}

/// The `commerce_access` fixture, booted and seeded, with the lists of [`access_content`].
pub(crate) async fn commerce_access() -> (TestApp, [PriceListView; 4]) {
    let app = access_builder().build().await;
    let lists = access_content(&app).await;
    (app, lists)
}

/// The names of commerce's events, which [`listen`] records.
pub(crate) const COMMERCE_EVENTS: [&str; 42] = [
    "OrderMailRequested",
    "OrderMailUpdated",
    "PaymentUpdated",
    "OrderPlaced",
    "OrderPaid",
    "OrderFulfilled",
    "OrderCancelled",
    "OrderExpired",
    "OrderVatReviewed",
    "CartUpdated",
    "CartsPruned",
    "OptionCreated",
    "OptionUpdated",
    "OptionDeleted",
    "VariantCreated",
    "VariantUpdated",
    "VariantArchived",
    "VariantUnarchived",
    "VariantsReordered",
    "CustomerGroupCreated",
    "CustomerGroupUpdated",
    "CustomerGroupDeleted",
    "CompanyCreated",
    "CompanyUpdated",
    "CompanyDeleted",
    "PriceListCreated",
    "PriceListUpdated",
    "PriceListDeleted",
    "PricesSet",
    "ExchangeRateSet",
    "ExchangeRateCleared",
    "ExchangeRatesImported",
    "LeafVariantsSynced",
    "TaxZoneCreated",
    "TaxZoneUpdated",
    "TaxZoneDeleted",
    "TaxRateCreated",
    "TaxRateUpdated",
    "TaxRateDeleted",
    "ShippingMethodCreated",
    "ShippingMethodUpdated",
    "ShippingMethodDeleted",
];

/// The commerce events an app emitted after its commits, in emission order, by name with their
/// flat JSON form.
#[derive(Clone, Default)]
pub(crate) struct Received(Arc<Mutex<Vec<(String, Value)>>>);

impl Received {
    /// Every commerce event received so far.
    pub(crate) fn all(&self) -> Vec<(String, Value)> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// `builder` with a listener on every commerce event: what it records is in the returned
/// [`Received`]. Core's events are left out.
pub(crate) fn listen(builder: TestAppBuilder) -> (TestAppBuilder, Received) {
    let received = Received::default();
    let recorded = received.clone();
    let builder = builder.listener(move |event| {
        if COMMERCE_EVENTS.contains(&event.name()) {
            recorded
                .0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((event.name().to_owned(), event.to_json()));
        }
    });
    (builder, received)
}

/// A site's own rate provider: rates from USD, named `test`. It publishes nothing; tests store
/// its rates with [`test_rates`].
pub(crate) struct TestProvider;

#[async_trait::async_trait]
impl RateProvider for TestProvider {
    fn import_at(&self) -> &'static str {
        "16:00"
    }

    fn name(&self) -> &'static str {
        "test"
    }

    fn base(&self) -> oxleaf_money::Currency {
        oxleaf_money::Currency::from_code("USD").expect("USD")
    }

    async fn fetch(&self) -> Result<Vec<ObservedRate>, ProviderError> {
        Ok(Vec::new())
    }
}

/// The `catalog` fixture with [`TestProvider`] as its rate provider, booted.
pub(crate) async fn with_test_provider() -> TestApp {
    builder(|c| {
        configure(c);
        c.rate_provider(TestProvider);
    })
    .build()
    .await
}

/// Stores rates of [`TestProvider`]: USD→EUR 0.9232 and USD→GBP 0.7766, observed 2026-12-08.
///
/// # Panics
///
/// Panics when storing fails.
pub(crate) async fn test_rates(app: &TestApp) {
    let observed_at = "2026-12-08T00:00:00Z".parse().expect("a time");
    let rate = |quote: &str, rate: &str| ObservedRate {
        quote: oxleaf_money::Currency::from_code(quote).expect("a currency"),
        rate: rate.parse().expect("a rate"),
        observed_at,
    };
    let rates = [rate("EUR", "0.9232"), rate("GBP", "0.7766")];
    let usd = oxleaf_money::Currency::from_code("USD").expect("USD");
    run_op(app, async |cx| {
        store_provider_rates(&cx, "test", usd, &rates).await
    })
    .await
    .expect("the test rates");
}

/// The `catalog` fixture, booted.
pub(crate) async fn catalog() -> TestApp {
    builder(configure).build().await
}

/// What the app reported through the framework's error handler: every error, the
/// [`ProviderError`]s among them, and the [`PriceError`]s themselves.
#[derive(Clone, Default)]
pub(crate) struct Reports {
    total: Arc<AtomicUsize>,
    provider: Arc<AtomicUsize>,
    prices: Arc<Mutex<Vec<PriceError>>>,
}

impl Reports {
    /// How many errors were reported.
    pub(crate) fn total(&self) -> usize {
        self.total.load(Ordering::SeqCst)
    }

    /// How many of them were a [`ProviderError`].
    pub(crate) fn provider_errors(&self) -> usize {
        self.provider.load(Ordering::SeqCst)
    }

    /// The [`PriceError`]s reported, in order.
    pub(crate) fn price_errors(&self) -> Vec<PriceError> {
        self.prices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The `catalog` fixture, booted with a reporter that counts what the app reports.
pub(crate) async fn catalog_with_reports() -> (TestApp, Reports) {
    with_reports(builder(configure)).await
}

/// The app of `builder`, booted with a reporter that counts what the app reports.
pub(crate) async fn with_reports(builder: TestAppBuilder) -> (TestApp, Reports) {
    let reports = Reports::default();
    let counted = reports.clone();
    let app = builder
        .errors(move |errors| {
            let counted = counted.clone();
            errors.report_all(move |error| {
                counted.total.fetch_add(1, Ordering::SeqCst);
                if error.is::<ProviderError>() {
                    counted.provider.fetch_add(1, Ordering::SeqCst);
                }
                if let Some(price) = error.downcast_ref::<PriceError>() {
                    counted
                        .prices
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(price.clone());
                }
            });
        })
        .build()
        .await;
    (app, reports)
}

/// Imports the rates of `app`'s provider as the daily task and the command do: fetches them
/// outside any transaction, then runs `ImportExchangeRates` with them in one.
///
/// # Errors
///
/// The error of the fetch or of the import.
pub(crate) async fn import_rates(
    app: &TestApp,
) -> Result<oxleaf::action::Outcome<crate::rates::import::ImportedRates>, oxleaf::Error> {
    let settings = app.resolve::<CommerceSettings>();
    let import = app
        .scope(async || crate::rates::import::fetch_provider_rates(&settings).await)
        .await?;
    run_op(app, async move |cx| {
        import.validate(&cx).await?;
        import.execute(&cx).await
    })
    .await
}

/// The ECB's daily file of 2026-12-08, with the 29 rates of that day.
pub(crate) const ECB_DAILY: &str = include_str!("../../tests/fixtures/ecb-2026-12-08.xml");

/// Fakes the framework's HTTP client in `app`: the ECB answers `response`, and any other request is
/// refused. The fake holds while the returned handle lives, for every later scope of the app.
pub(crate) async fn fake_ecb(
    app: &TestApp,
    response: impl Into<client::FakeHandler>,
) -> client::HttpFake {
    app.scope(async || {
        client::fake()
            .with("ecb.europa.eu/*", response)
            .prevent_stray_requests()
    })
    .await
}

/// Seeds `product.hoodie`, the purchasable leaf, on `demo-en` under the data root: a draft.
pub(crate) async fn hoodie(app: &TestApp) {
    hoodie_under(app, None).await;
}

/// Seeds `product.hoodie` on `demo-en` under `parent`, or under the data root when `None`.
async fn hoodie_under(app: &TestApp, parent: Option<&str>) {
    hoodie_on(app, "demo-en", parent).await;
}

/// Seeds `product.hoodie` as a draft on `site` under `parent`, or under the data root of the
/// site's group when `None`.
pub(crate) async fn hoodie_on(app: &TestApp, site: &str, parent: Option<&str>) {
    app.seed()
        .leaf(
            "product.hoodie",
            "product",
            parent,
            site,
            "hoodie",
            json!({ "title": "Hoodie" }),
            By::User("user.ada"),
        )
        .await;
}

/// Publishes the seeded leaf `leaf` on `site` through the seed, which writes core's storage
/// directly: no core action runs, so no event reaches commerce.
pub(crate) async fn publish(app: &TestApp, leaf: &str, site: &str) {
    app.seed().publish(leaf, site, By::User("user.ada")).await;
}

/// Seeds `product.hoodie` live on `demo-en`: published before it has a variant, so the variants
/// created after it are sellable in the market `eu`.
pub(crate) async fn live_hoodie(app: &TestApp) {
    hoodie(app).await;
    publish(app, "product.hoodie", "demo-en").await;
}

/// [`hoodie_with_variants`] on the [`live_hoodie`]: `HO-RED` and `HO-BLUE` are sellable.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn live_hoodie_with_variants(app: &TestApp) {
    live_hoodie(app).await;
    hoodie_variants(app).await;
}

/// Seeds `product.hoodie` with its variants: the option `colour` with the values `red` and `blue`,
/// and the variants `HO-RED` and `HO-BLUE`, created by the operations.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn hoodie_with_variants(app: &TestApp) {
    hoodie(app).await;
    hoodie_variants(app).await;
}

/// Seeds the leaf `product.range` on `demo-en` under the data root, a `Product` without variants,
/// with `product.hoodie` and its variants of [`hoodie_with_variants`] under it.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn hoodie_in_range(app: &TestApp) {
    app.seed()
        .leaf(
            "product.range",
            "product",
            None,
            "demo-en",
            "range",
            json!({ "title": "Range" }),
            By::User("user.ada"),
        )
        .await;
    hoodie_under(app, Some("product.range")).await;
    hoodie_variants(app).await;
}

/// The option `colour` and the variants `HO-RED` and `HO-BLUE` of [`hoodie_with_variants`] on the
/// seeded `product.hoodie`.
async fn hoodie_variants(app: &TestApp) {
    let leaf = app.id("product.hoodie");
    dispatch!(
        app,
        CreateOption,
        json!({
            "leaf": leaf,
            "handle": "colour",
            "label": "Colour",
            "values": [{ "handle": "red", "label": "Red" }, { "handle": "blue", "label": "Blue" }],
        })
    )
    .expect("the option colour");
    for (sku, colour) in [("HO-RED", "red"), ("HO-BLUE", "blue")] {
        dispatch!(
            app,
            CreateVariant,
            json!({ "leaf": leaf, "sku": sku, "option_values": { "colour": colour }, "weight_g": 450 })
        )
        .expect(sku);
    }
}

/// Adds the value `green` after `red` and `blue` to the hoodie's option `colour` of
/// [`hoodie_with_variants`], through its operation, so a variant `HO-GREEN` has a combination of
/// its own.
///
/// # Panics
///
/// Panics when the operation fails.
pub(crate) async fn green(app: &TestApp) {
    let leaf = app.id("product.hoodie");
    let options = run_op(app, async |_cx| {
        crate::ops::decode::decode::<OptionList>(json!({ "leaf": leaf }))?
            .run()
            .await
    })
    .await
    .expect("the hoodie's options");
    let colour = &options.items[0];
    dispatch!(
        app,
        UpdateOption,
        json!({
            "option": colour.id,
            "base_version": colour.version,
            "values": [
                { "handle": "red", "label": "Red" },
                { "handle": "blue", "label": "Blue" },
                { "handle": "green", "label": "Green" },
            ],
        })
    )
    .expect("the value green");
}

/// Creates the customer group `dealers` through its operation.
///
/// # Panics
///
/// Panics when the operation fails.
pub(crate) async fn dealers(app: &TestApp) -> CustomerGroupView {
    dispatch!(
        app,
        CreateCustomerGroup,
        json!({ "handle": "dealers", "name": "Dealers" })
    )
    .expect("the group dealers")
    .output
}

/// Creates the group `dealers` and the company Acme in it through their operations.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn dealers_with_acme(app: &TestApp) -> (CustomerGroupView, CompanyView) {
    let dealers = dealers(app).await;
    let acme = dispatch!(
        app,
        CreateCompany,
        json!({ "name": "Acme", "vat_number": "NL123456789B01", "customer_group": dealers.id })
    )
    .expect("the company Acme")
    .output;
    (dealers, acme)
}

/// The action name of an operation the tests run outside [`dispatch!`].
pub(crate) const OPERATION: &str = "TestOperation";

/// Runs `op` as the dispatcher runs an `execute`: inside the app, through [`run_in_transaction`] as
/// the system through the CLI, for the action [`OPERATION`].
pub(crate) async fn run_op<T>(
    app: &TestApp,
    op: impl AsyncFnOnce(OpCx<'_>) -> Result<T, oxleaf::Error>,
) -> Result<T, oxleaf::Error> {
    run_op_as(app, Actor::System, op).await
}

/// [`run_op`] with `actor` as the operation's actor, through the source a principal of that actor
/// has: a user in the admin, a token through MCP, the system through the CLI and an extension
/// through its own code.
pub(crate) async fn run_op_as<T>(
    app: &TestApp,
    actor: Actor,
    op: impl AsyncFnOnce(OpCx<'_>) -> Result<T, oxleaf::Error>,
) -> Result<T, oxleaf::Error> {
    run_named(app, actor, OPERATION, op).await
}

/// [`run_op_as`] for the action named `action`.
pub(crate) async fn run_named<T>(
    app: &TestApp,
    actor: Actor,
    action: &'static str,
    op: impl AsyncFnOnce(OpCx<'_>) -> Result<T, oxleaf::Error>,
) -> Result<T, oxleaf::Error> {
    let source = match actor {
        Actor::User { .. } => Source::Admin,
        Actor::Token { .. } => Source::Mcp,
        Actor::System => Source::Cli,
        Actor::Extension { .. } => Source::Extension,
    };
    let storage = app.storage();
    let settings = app.resolve::<CommerceSettings>();
    app.scope(async || run_in_transaction(&*storage, &settings, actor, source, action, op).await)
        .await
}

/// Creates the default list `retail` without prices: for the market `eu`, base EUR including tax,
/// USD `derived` with the `.99` ending and GBP `derived_margin` 0.05 with `Minor`.
///
/// # Panics
///
/// Panics when the operation fails.
pub(crate) async fn retail(app: &TestApp) -> PriceListView {
    dispatch!(
        app,
        CreatePriceList,
        json!({
            "handle": "retail",
            "name": "Retail",
            "kind": "default",
            "base_currency": "EUR",
            "prices_include_tax": true,
            "markets": ["eu"],
            "currencies": {
                "USD": { "mode": "derived", "rounding": { "kind": "ending", "modulus": 100, "remainder": 99 } },
                "GBP": { "mode": "derived_margin", "margin": "0.05", "rounding": { "kind": "minor" } },
            },
        })
    )
    .expect("the list retail")
    .output
}

/// The price lists on `product.hoodie`, the group `dealers` and Acme, with their prices
/// for `HO-RED`: `retail` (EUR 1 → 1995, 10 → 1750), `dealers` (for the group, EUR excluding tax,
/// 1 → 1200) and `acme` (for Acme, EUR excluding tax, 1 → 1100, from 2026-12-01 to 2027-01-01).
/// Where the ACs leave it open, `acme` excludes tax, as `dealers` does.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn price_lists(app: &TestApp) -> [PriceListView; 3] {
    hoodie_with_variants(app).await;
    let (dealers, acme) = dealers_with_acme(app).await;
    let retail = retail(app).await;
    let b2b = |handle: &str, audience: Value, dates: Value| {
        let mut input = json!({
            "handle": handle,
            "name": handle,
            "base_currency": "EUR",
            "prices_include_tax": false,
            "markets": ["eu"],
        });
        for (key, value) in audience
            .as_object()
            .into_iter()
            .chain(dates.as_object())
            .flatten()
        {
            input[key] = value.clone();
        }
        input
    };
    let dealers = dispatch!(
        app,
        CreatePriceList,
        b2b(
            "dealers",
            json!({ "kind": "group", "customer_group": dealers.id }),
            json!({})
        )
    )
    .expect("the list dealers")
    .output;
    let acme = dispatch!(
        app,
        CreatePriceList,
        b2b(
            "acme",
            json!({ "kind": "company", "company": acme.id }),
            json!({ "starts_at": "2026-12-01T00:00:00Z", "ends_at": "2027-01-01T00:00:00Z" })
        )
    )
    .expect("the list acme")
    .output;
    let red = variant_id(app, "HO-RED").await;
    for (list, tiers) in [
        (&retail, &[(1, 1995), (10, 1750)][..]),
        (&dealers, &[(1, 1200)][..]),
        (&acme, &[(1, 1100)][..]),
    ] {
        let prices: Vec<Value> = tiers
            .iter()
            .map(|(min_quantity, amount)| {
                json!({ "variant": red, "currency": "EUR", "min_quantity": min_quantity, "amount": amount })
            })
            .collect();
        dispatch!(
            app,
            SetPrices,
            json!({ "price_list": list.id, "prices": prices })
        )
        .expect("the prices");
    }
    [retail, dealers, acme]
}

/// The id of the variant with the SKU `sku`.
///
/// # Panics
///
/// Panics when no variant has it.
pub(crate) async fn variant_id(app: &TestApp, sku: &str) -> laravel::str::Uuid {
    let sku = sku.to_owned();
    app.scope(async || {
        crate::models::Variant::query()
            .use_write_connection()
            .filter(crate::models::Variant::sku.eq(sku))
            .first()
            .await
    })
    .await
    .expect("the query runs")
    .expect("a variant with the SKU")
    .id
}

/// Stores the ECB rates: EUR→USD 1.0832 and EUR→GBP 0.8412, observed 2026-12-08, as the import
/// does. Returns how many were stored.
///
/// # Panics
///
/// Panics when storing fails.
pub(crate) async fn ecb_rates(app: &TestApp) -> usize {
    let observed_at = "2026-12-08T00:00:00Z".parse().expect("a time");
    let rate = |quote: &str, rate: &str| ObservedRate {
        quote: oxleaf_money::Currency::from_code(quote).expect("a currency"),
        rate: rate.parse().expect("a rate"),
        observed_at,
    };
    let rates = [rate("USD", "1.0832"), rate("GBP", "0.8412")];
    let eur = oxleaf_money::Currency::from_code("EUR").expect("EUR");
    run_op(app, async |cx| {
        store_provider_rates(&cx, "ecb", eur, &rates).await
    })
    .await
    .expect("the ECB rates")
}

/// The complete `catalog` fixture: [`price_lists`] with their `HO-RED` prices and the
/// [`ecb_rates`].
pub(crate) async fn complete(app: &TestApp) -> [PriceListView; 3] {
    let lists = price_lists(app).await;
    ecb_rates(app).await;
    lists
}

/// The `storefront` fixture's now: 2026-12-15T12:00Z.
pub(crate) const STOREFRONT_NOW: &str = "2026-12-15T12:00:00Z";

/// The routable, purchasable content type of the `storefront` fixture, whose pages carry
/// [`ProductData`].
#[derive(ContentType)]
pub(crate) struct Shirt {
    /// The shirt's name.
    pub(crate) title: String,
}

/// The `storefront` fixture's app before it is built: the `catalog` fixture's app with `Shirt`
/// registered in Oxleaf and purchasable, its pages extended with [`ProductData`] on the kit's
/// renderer, and commerce configured further by `commerce`.
pub(crate) fn storefront_builder(
    commerce: impl FnOnce(&mut CommerceBuilder) + 'static,
) -> TestAppBuilder {
    builder(move |c| {
        configure(c);
        c.purchasable::<Shirt>();
        commerce(c);
    })
    .configure(|ox: &mut Oxleaf| {
        registration(ox);
        ox.content_type::<Shirt>().extension::<Commerce>();
    })
    .delivery(|delivery| {
        delivery.extend("shirt", ProductData);
    })
}

/// The app of `builder` booted, with its clock at [`STOREFRONT_NOW`] and nothing seeded yet.
pub(crate) async fn storefront_booted(builder: TestAppBuilder) -> TestApp {
    let app = builder.build().await;
    app.clock()
        .set(STOREFRONT_NOW.parse().expect("the fixture's now"));
    app
}

/// Seeds the leaf `name`, a shirt titled `title`, as a draft on `site` under `parent` with the
/// slug `slug`.
pub(crate) async fn shirt(app: &TestApp, name: &str, site: &str, parent: &str, slug: &str) {
    app.seed()
        .leaf(
            name,
            "shirt",
            Some(parent),
            site,
            slug,
            json!({ "title": slug }),
            By::User("user.ada"),
        )
        .await;
}

/// Seeds `shirt.tee` as a draft on `demo-en` under `leaf.home`: its page is `/tee`.
pub(crate) async fn tee(app: &TestApp) {
    shirt(app, "shirt.tee", "demo-en", "leaf.home", "tee").await;
}

/// The option `colour` (`red`, `blue`) and the variants `TEE-RED` and `TEE-BLUE`, in that order,
/// of the seeded `shirt.tee`.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn tee_variants(app: &TestApp) {
    let leaf = app.id("shirt.tee");
    dispatch!(
        app,
        CreateOption,
        json!({
            "leaf": leaf,
            "handle": "colour",
            "label": "Colour",
            "values": [{ "handle": "red", "label": "Red" }, { "handle": "blue", "label": "Blue" }],
        })
    )
    .expect("the option colour");
    for (sku, colour) in [("TEE-RED", "red"), ("TEE-BLUE", "blue")] {
        dispatch!(
            app,
            CreateVariant,
            json!({ "leaf": leaf, "sku": sku, "option_values": { "colour": colour } })
        )
        .expect(sku);
    }
}

/// Sets `prices` (SKU, minimum quantity, amount in EUR cents) on the list `list`.
///
/// # Panics
///
/// Panics when a SKU is unknown or the operation fails.
pub(crate) async fn set_eur_prices(
    app: &TestApp,
    list: &PriceListView,
    prices: &[(&str, i64, i64)],
) {
    let mut rows = Vec::new();
    for &(sku, min_quantity, amount) in prices {
        let variant = variant_id(app, sku).await;
        rows.push(json!({ "variant": variant, "currency": "EUR", "min_quantity": min_quantity, "amount": amount }));
    }
    dispatch!(
        app,
        SetPrices,
        json!({ "price_list": list.id, "prices": rows })
    )
    .expect("the prices");
}

/// The lists of the `storefront` fixture with their tee prices, then the [`ecb_rates`]: `retail`
/// gives `TEE-RED` 1995 EUR for 1 unit and 1750 EUR from 10, and `TEE-BLUE` 1795 EUR; `dealers`,
/// for the group `dealers` and excluding tax, gives `TEE-RED` 1200 EUR. Returns `retail`.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn tee_prices(app: &TestApp) -> PriceListView {
    let retail = retail(app).await;
    let group = dealers(app).await;
    let dealers = dispatch!(
        app,
        CreatePriceList,
        json!({
            "handle": "dealers",
            "name": "Dealers",
            "kind": "group",
            "customer_group": group.id,
            "base_currency": "EUR",
            "prices_include_tax": false,
            "markets": ["eu"],
        })
    )
    .expect("the list dealers")
    .output;
    set_eur_prices(
        app,
        &retail,
        &[
            ("TEE-RED", 1, 1995),
            ("TEE-RED", 10, 1750),
            ("TEE-BLUE", 1, 1795),
        ],
    )
    .await;
    set_eur_prices(app, &dealers, &[("TEE-RED", 1, 1200)]).await;
    ecb_rates(app).await;
    retail
}

/// Seeds the `storefront` fixture on `app`: `shirt.tee` live on `demo-en`, published before its
/// variants are created so that they are sellable in the market `eu`, with its option, variants,
/// lists and rates. Returns `retail`.
pub(crate) async fn seed_storefront(app: &TestApp) -> PriceListView {
    tee(app).await;
    publish(app, "shirt.tee", "demo-en").await;
    tee_variants(app).await;
    tee_prices(app).await
}

/// The `storefront` fixture, booted and seeded. Returns the app and `retail`.
pub(crate) async fn storefront() -> (TestApp, PriceListView) {
    let app = storefront_booted(storefront_builder(|_| {})).await;
    let retail = seed_storefront(&app).await;
    (app, retail)
}

/// The commerce configuration of the `taxes` fixture: the `catalog` fixture's, with the tax
/// categories `reduced` and `zero`, and `NL` as the tax origin of `eu`.
pub(crate) fn configure_taxes(c: &mut CommerceBuilder) {
    configure_taxes_with(c, eu().tax_origin("NL"));
}

/// The commerce configuration of the `shipping` fixture: the `taxes` fixture's, with `NL`, `BE`,
/// `DE` and `US` as the countries of `eu`.
pub(crate) fn configure_shipping(c: &mut CommerceBuilder) {
    configure_taxes_with(
        c,
        eu().tax_origin("NL").countries(&["NL", "BE", "DE", "US"]),
    );
}

/// `Product` purchasable, the tax categories `reduced` and `zero`, and `eu` as `market`.
pub(crate) fn configure_taxes_with(c: &mut CommerceBuilder, eu: Market) {
    c.purchasable::<Product>()
        .tax_category("reduced", Label::new("Reduced").with("nl", "Verlaagd"))
        .tax_category("zero", Label::new("Zero").with("nl", "Nul"))
        .market(eu);
}

/// A tax zone of the `taxes` fixture: its handle, its name, its members as (country, region), and
/// its `standard` and `reduced` rates in percent, always in effect.
type FixtureZone = (
    &'static str,
    &'static str,
    &'static [(&'static str, Option<&'static str>)],
    &'static str,
    &'static str,
);

/// The tax zones of the `taxes` fixture.
const TAX_ZONES: [FixtureZone; 6] = [
    ("nl", "Netherlands", &[("NL", None)], "21", "9"),
    ("de", "Germany", &[("DE", None)], "19", "7"),
    ("be", "Belgium", &[("BE", None)], "21", "6"),
    ("es", "Spain", &[("ES", None)], "21", "10"),
    (
        "es-canarias",
        "Canary Islands",
        &[("ES", Some("ES-CN"))],
        "0",
        "0",
    ),
    ("export", "Export", &[("US", None)], "0", "0"),
];

/// Creates the zones of [`TAX_ZONES`] with their rates as `ada`, through the actions.
///
/// # Panics
///
/// Panics when an action fails.
pub(crate) async fn tax_zones(app: &TestApp) {
    let ada = app.as_user("ada");
    for (handle, name, members, standard, reduced) in TAX_ZONES {
        let members: Vec<Value> = members
            .iter()
            .map(|(country, region)| json!({ "country": country, "region": region }))
            .collect();
        let zone = ada
            .dispatch_json(
                "commerce_tax_zone_create",
                json!({ "handle": handle, "name": name, "members": members }),
            )
            .await
            .unwrap_or_else(|error| panic!("the zone {handle}: {error:?}"));
        for (category, rate) in [("standard", standard), ("reduced", reduced)] {
            ada.dispatch_json(
                "commerce_tax_rate_create",
                json!({ "zone": zone["id"], "category": category, "rate": rate }),
            )
            .await
            .unwrap_or_else(|error| panic!("the rate {handle}/{category}: {error:?}"));
        }
    }
}

/// The `taxes` fixture, booted and seeded: the complete `catalog` fixture configured by
/// [`configure_taxes`], with the [`tax_zones`], its clock at [`STOREFRONT_NOW`].
pub(crate) async fn taxes() -> TestApp {
    let app = storefront_booted(builder(configure_taxes)).await;
    complete(&app).await;
    tax_zones(&app).await;
    app
}

/// The shipping methods of the `shipping` fixture as inputs of `commerce_shipping_method_create`,
/// at the positions 0 to 3, all with prices that include tax.
fn shipping_methods() -> [Value; 4] {
    [
        json!({
            "handle": "postnl",
            "names": { "en": "PostNL" },
            "carrier": "PostNL",
            "countries": ["NL"],
            "rates": {
                "EUR": [
                    { "min_weight_g": 0, "amount": 495 },
                    { "min_weight_g": 2000, "amount": 695 },
                ],
                "USD": [{ "min_weight_g": 0, "amount": 595 }],
            },
            "free_from": { "EUR": 10000 },
            "max_weight_g": 10000,
        }),
        json!({
            "handle": "pickup",
            "names": { "en": "Pick up in store", "nl": "Afhalen in de winkel" },
            "countries": ["NL"],
            "rates": { "EUR": [{ "min_weight_g": 0, "amount": 0 }] },
        }),
        json!({
            "handle": "dhl-eu",
            "names": { "en": "DHL Europe" },
            "carrier": "DHL",
            "countries": ["BE", "DE"],
            "rates": {
                "EUR": [
                    { "min_weight_g": 0, "amount": 895 },
                    { "min_weight_g": 5000, "amount": 1295 },
                ],
            },
        }),
        json!({
            "handle": "world",
            "names": { "en": "Worldwide" },
            "countries": ["US"],
            "status": "inactive",
            "rates": { "EUR": [{ "min_weight_g": 0, "amount": 2495 }] },
        }),
    ]
}

/// Creates the methods of [`shipping_methods`] in `eu` as `ada`, through the action.
///
/// # Panics
///
/// Panics when the action fails.
pub(crate) async fn create_shipping_methods(app: &TestApp) {
    let ada = app.as_user("ada");
    for (position, mut method) in (0_i64..).zip(shipping_methods()) {
        let fields = method.as_object_mut().expect("an object");
        fields.insert("market".to_owned(), json!("eu"));
        fields.insert("position".to_owned(), json!(position));
        fields.insert("prices_include_tax".to_owned(), json!(true));
        let handle = fields["handle"].clone();
        ada.dispatch_json("commerce_shipping_method_create", method)
            .await
            .unwrap_or_else(|error| panic!("the method {handle}: {error:?}"));
    }
}

/// The `shipping` fixture, booted and seeded: the `taxes` fixture configured by
/// [`configure_shipping`], with the methods of [`create_shipping_methods`].
pub(crate) async fn shipping() -> TestApp {
    let app = storefront_booted(builder(configure_shipping)).await;
    complete(&app).await;
    tax_zones(&app).await;
    create_shipping_methods(&app).await;
    app
}

/// A counter of the queries `app` runs from now on, on every connection, with the SQL of each.
/// A listener cannot be removed, so a test compares the counts before and after what it measures.
#[derive(Clone, Default)]
pub(crate) struct Queries(Arc<Mutex<Vec<String>>>);

impl Queries {
    pub(crate) async fn listen(app: &TestApp) -> Queries {
        let queries = Queries::default();
        let recorded = queries.clone();
        app.scope(async move || {
            laravel::db::listen(move |query| {
                recorded
                    .0
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(query.sql.clone());
            });
        })
        .await;
        queries
    }

    /// The SQL of every query since the listener was installed.
    fn all(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The SQL of the queries `f` ran.
    pub(crate) async fn during<T>(&self, f: impl AsyncFnOnce() -> T) -> (T, Vec<String>) {
        let before = self.all().len();
        let value = f().await;
        (value, self.all().split_off(before))
    }
}
