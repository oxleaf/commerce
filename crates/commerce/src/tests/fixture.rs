//! The `catalog` fixture (spec `catalog.md` 15): core's UX fixture with the purchasable content
//! type `Product` and commerce configured with the market `eu` of section 4.

use laravel::db;
use oxleaf::schema::Label;
use oxleaf::testing::seed::By;
use oxleaf::testing::{Fixture, TestApp, TestAppBuilder};
use oxleaf::{ContentType, Oxleaf};
use serde_json::{Value, json};

use crate::catalog::options::CreateOption;
use crate::catalog::variants::CreateVariant;
use crate::customers::companies::CreateCompany;
use crate::customers::groups::CreateCustomerGroup;
use crate::customers::reads::{CompanyView, CustomerGroupView};
use crate::markets::CommerceSettings;
use crate::ops::OpCx;
use crate::prices::PriceListView;
use crate::prices::lists::CreatePriceList;
use crate::prices::set_prices::SetPrices;
use crate::rates::{ObservedRate, store_provider_rates};
use crate::{Commerce, CommerceBuilder, CommerceServiceProvider, Market};

/// Decodes `$input` into the write `$op` and runs its `validate` and `execute` in one framework
/// transaction, as the dispatcher of C-05 will: `Ok` with the outcome, or the error that rolled the
/// transaction back.
macro_rules! dispatch {
    ($app:expr, $op:ty, $input:expr) => {{
        let input: $op = $crate::ops::decode::decode($input).expect("the input decodes");
        $crate::tests::fixture::run_op($app, async move |cx| {
            input.validate(&cx).await?;
            input.execute(&cx).await
        })
        .await
    }};
}
pub(crate) use dispatch;

/// The purchasable content type of the fixture, stored under the data root.
#[derive(ContentType)]
#[content_type(non_routable)]
pub(crate) struct Product {
    /// The product's name.
    pub(crate) title: String,
}

/// The market `eu` of spec section 4.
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
        .configure(|ox: &mut Oxleaf| {
            oxleaf::testing::ux::configure(ox);
            ox.content_type::<Product>().extension::<Commerce>();
        })
        .seed(Fixture::Ux)
        .provider(CommerceServiceProvider::new(commerce))
}

/// The `catalog` fixture, booted.
pub(crate) async fn catalog() -> TestApp {
    builder(configure).build().await
}

/// Seeds `product.hoodie`, the purchasable leaf of spec 15, on `demo-en` under the data root.
pub(crate) async fn hoodie(app: &TestApp) {
    app.seed()
        .leaf(
            "product.hoodie",
            "product",
            None,
            "demo-en",
            "hoodie",
            json!({ "title": "Hoodie" }),
            By::User("user.ada"),
        )
        .await;
}

/// Seeds `product.hoodie` with its variants of spec 15: the option `colour` with the values `red`
/// and `blue`, and the variants `HO-RED` and `HO-BLUE`, created by the operations.
///
/// # Panics
///
/// Panics when an operation fails.
pub(crate) async fn hoodie_with_variants(app: &TestApp) {
    hoodie(app).await;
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

/// Creates the customer group `dealers` of spec 15 through its operation.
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

/// Creates the group `dealers` and the company Acme in it, both of spec 15, through their
/// operations.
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

/// Runs `op` as the dispatcher of C-05 will run an `execute`: inside the app, in one framework
/// transaction that commits when `op` succeeds and rolls back when it fails, with an [`OpCx`] at
/// the app clock's now.
///
/// # Panics
///
/// Panics when the transaction itself fails.
pub(crate) async fn run_op<T>(
    app: &TestApp,
    op: impl AsyncFnOnce(OpCx<'_>) -> Result<T, oxleaf::Error>,
) -> Result<T, oxleaf::Error> {
    run_op_as(app, oxleaf::action::Actor::System, op).await
}

/// [`run_op`] with `actor` as the operation's actor.
///
/// # Panics
///
/// Panics when the transaction itself fails.
pub(crate) async fn run_op_as<T>(
    app: &TestApp,
    actor: oxleaf::action::Actor,
    op: impl AsyncFnOnce(OpCx<'_>) -> Result<T, oxleaf::Error>,
) -> Result<T, oxleaf::Error> {
    let storage = app.storage();
    let settings = app.resolve::<CommerceSettings>();
    app.scope(async || {
        let cx = OpCx {
            now: oxleaf::clock::now(),
            actor,
            storage: &*storage,
            settings: &settings,
        };
        let mut failure = None;
        let committed = db::transaction(async |_tx| match op(cx).await {
            Ok(value) => Ok(value),
            Err(error) => {
                failure = Some(error);
                Err(laravel::Error::msg("the operation failed"))
            }
        })
        .await;
        match (committed, failure) {
            (_, Some(error)) => Err(error),
            (Ok(value), None) => Ok(value),
            (Err(error), None) => panic!("the transaction failed: {error}"),
        }
    })
    .await
}

/// Creates the default list `retail` of spec 9 without prices: for the market `eu`, base EUR
/// including tax, USD `derived` with the `.99` ending and GBP `derived_margin` 0.05 with `Minor`.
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

/// The price lists of spec 9 on `product.hoodie`, the group `dealers` and Acme, with their prices
/// for `HO-RED`: `retail` (EUR 1 → 1995, 10 → 1750), `dealers` (for the group, EUR excluding tax,
/// 1 → 1200) and `acme` (for Acme, EUR excluding tax, 1 → 1100, from 2026-12-01 to 2027-01-01).
/// Spec 9 does not say whether `acme` includes tax; it does not, as `dealers`.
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

/// Stores the ECB rates of spec 9: EUR→USD 1.0832 and EUR→GBP 0.8412, observed 2026-12-08, as
/// C-04's import will. Returns how many were stored.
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

/// The complete `catalog` fixture of spec 15: [`price_lists`] with their `HO-RED` prices and the
/// [`ecb_rates`].
pub(crate) async fn complete(app: &TestApp) -> [PriceListView; 3] {
    let lists = price_lists(app).await;
    ecb_rates(app).await;
    lists
}
