//! The acceptance tests of prices on a site's pages, on the `storefront` fixture: the `catalog`
//! fixture with the routable, purchasable content type `Shirt`, whose pages carry the commerce
//! data, and the tee `shirt.tee` live on `demo-en`.

use std::sync::{Arc, Mutex, PoisonError};

use laravel::db::{self, col};
use laravel::time::Timestamp;
use oxleaf::id::LeafId;
use oxleaf::testing::{TestApp, TestResponse};
use oxleaf_commerce_pricing::{ExchangeRate, PriceError, PriceListKind, RateSet, RateSource};
use oxleaf_money::{Currency, MoneyError};
use serde_json::{Value, json};

use super::fixture::{self, dispatch};
use crate::access::ListScope;
use crate::catalog::options::CreateOption;
use crate::catalog::variants::{ArchiveVariant, CreateVariant, UpdateVariant};
use crate::fx::ObservedRate;
use crate::ops::decode::decode;
use crate::prices::lists::CreatePriceList;
use crate::prices::loader::load_effective_rates;
use crate::prices::resolve::PriceResolve;
use crate::prices::set_prices::SetPrices;
use crate::rates::actions::SetExchangeRate;
use crate::rates::store_provider_rates;
use crate::storefront::offers;

const NOW: &str = fixture::STOREFRONT_NOW;

fn at(text: &str) -> Timestamp {
    text.parse().expect("a time")
}

/// The `storefront` fixture, booted, with nothing seeded yet.
async fn booted() -> TestApp {
    fixture::storefront_booted(fixture::storefront_builder(|_| {})).await
}

/// `GET /tee` on `site` without a session.
async fn tee_page(app: &TestApp, site: &str) -> TestResponse {
    app.request("GET", "/tee").site(site).send().await
}

/// The page's `data.commerce`, after checking that the page answered 200.
fn commerce(response: &TestResponse) -> Value {
    assert_eq!(response.status, 200, "{}", response.text());
    response.json()["data"]["commerce"].clone()
}

/// A price as the page carries it, including tax.
fn price(amount: i64, currency: &str) -> Value {
    json!({ "amount": amount, "currency": currency, "prices_include_tax": true })
}

#[laravel::test]
async fn ac_shop_01_the_page_carries_the_market_s_currencies_options_and_variants() {
    let (app, _) = fixture::storefront().await;
    let red = fixture::variant_id(&app, "TEE-RED").await;
    let blue = fixture::variant_id(&app, "TEE-BLUE").await;

    let commerce = commerce(&tee_page(&app, "demo-en").await);

    assert_eq!(
        commerce["currencies"],
        json!([
            { "code": "EUR", "exponent": 2 },
            { "code": "USD", "exponent": 2 },
            { "code": "GBP", "exponent": 2 },
        ])
    );
    assert_eq!(commerce["default_currency"], json!("EUR"));
    assert_eq!(
        commerce["options"],
        json!([{
            "handle": "colour",
            "label": "Colour",
            "values": [{ "handle": "red", "label": "Red" }, { "handle": "blue", "label": "Blue" }],
        }])
    );
    let variants: Vec<Value> = commerce["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .map(|variant| {
            json!([
                variant["id"],
                variant["sku"],
                variant["option_values"],
                variant["sellable"]
            ])
        })
        .collect();
    assert_eq!(
        variants,
        [
            json!([red, "TEE-RED", { "colour": "red" }, true]),
            json!([blue, "TEE-BLUE", { "colour": "blue" }, true]),
        ]
    );
}

/// The `prices` of each variant of `commerce`, by SKU.
fn prices(commerce: &Value) -> Vec<Value> {
    commerce["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .map(|variant| json!([variant["sku"], variant["prices"]]))
        .collect()
}

#[laravel::test]
async fn ac_shop_02_each_variant_has_its_price_in_every_currency_of_the_market() {
    let (app, _) = fixture::storefront().await;

    let commerce = commerce(&tee_page(&app, "demo-en").await);

    assert_eq!(
        prices(&commerce),
        [
            json!(["TEE-RED", {
                "EUR": price(1995, "EUR"),
                "USD": price(2199, "USD"),
                "GBP": price(1762, "GBP"),
            }]),
            json!(["TEE-BLUE", {
                "EUR": price(1795, "EUR"),
                "USD": price(1999, "USD"),
                "GBP": price(1585, "GBP"),
            }]),
        ]
    );
}

/// Whether `text` holds a UUID anywhere.
fn has_uuid(text: &str) -> bool {
    text.char_indices().any(|(start, _)| {
        text.get(start..start + 36)
            .is_some_and(|candidate| laravel::str::Uuid::parse_str(candidate).is_ok())
    })
}

#[laravel::test]
async fn ac_shop_03_the_page_names_no_list_rate_or_price_that_does_not_apply() {
    let (app, _) = fixture::storefront().await;
    let known = [
        app.id("shirt.tee"),
        app.id("leaf.home"),
        fixture::variant_id(&app, "TEE-RED").await,
        fixture::variant_id(&app, "TEE-BLUE").await,
    ];

    let response = tee_page(&app, "demo-en").await;

    assert_eq!(response.status, 200, "{}", response.text());
    let body = known.iter().fold(response.text(), |body, id| {
        body.replace(&id.to_string(), "")
    });
    assert!(!has_uuid(&body), "the page names another id: {body}");
    for hidden in ["retail", "dealers", "1200", "1750", "1.0832", "skipped"] {
        assert!(!body.contains(hidden), "the page names {hidden}: {body}");
    }
}

/// The SKUs of the variants of `commerce`.
fn skus(commerce: &Value) -> Vec<Value> {
    commerce["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .map(|variant| variant["sku"].clone())
        .collect()
}

#[laravel::test]
async fn ac_shop_04_an_inactive_or_archived_variant_is_not_on_the_page() {
    let (app, _) = fixture::storefront().await;
    let red = fixture::variant_id(&app, "TEE-RED").await;
    let blue = fixture::variant_id(&app, "TEE-BLUE").await;
    dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": blue, "base_version": 1, "status": "inactive" })
    )
    .expect("TEE-BLUE is inactive");

    let without_blue = commerce(&tee_page(&app, "demo-en").await);
    dispatch!(
        &app,
        ArchiveVariant,
        json!({ "variant": red, "base_version": 1 })
    )
    .expect("TEE-RED is archived");
    let without_any = commerce(&tee_page(&app, "demo-en").await);

    assert_eq!(skus(&without_blue), [json!("TEE-RED")]);
    assert_eq!(without_any["variants"], json!([]));
}

#[laravel::test]
async fn ac_shop_05_without_a_rate_the_derived_currency_has_no_price() {
    let (app, _) = fixture::storefront().await;
    app.scope(async || {
        db::table("commerce_exchange_rates")
            .filter(col("base").eq("EUR") & col("quote").eq("USD"))
            .delete()
            .await
    })
    .await
    .expect("the EUR→USD rate is gone");

    let commerce = commerce(&tee_page(&app, "demo-en").await);

    assert_eq!(
        prices(&commerce),
        [
            json!(["TEE-RED", {
                "EUR": price(1995, "EUR"),
                "USD": null,
                "GBP": price(1762, "GBP"),
            }]),
            json!(["TEE-BLUE", {
                "EUR": price(1795, "EUR"),
                "USD": null,
                "GBP": price(1585, "GBP"),
            }]),
        ]
    );
}

#[laravel::test]
async fn ac_shop_06_a_price_that_cannot_be_calculated_is_null_and_reported() {
    let (app, reports) = fixture::with_reports(fixture::storefront_builder(|_| {})).await;
    app.clock().set(at(NOW));
    let retail = fixture::seed_storefront(&app).await;
    app.scope(async || {
        db::table("commerce_price_list_currencies")
            .filter(col("price_list_id").eq(retail.id.0) & col("currency").eq("USD"))
            .update(db::values! { rounding: db::Value::json(json!({ "kind": "increment", "step": 0 })) })
            .await
    })
    .await
    .expect("the rule is broken");
    let before = (reports.total(), reports.price_errors().len());

    let response = tee_page(&app, "demo-en").await;

    assert_eq!(
        prices(&commerce(&response)),
        [
            json!(["TEE-RED", {
                "EUR": price(1995, "EUR"),
                "USD": null,
                "GBP": price(1762, "GBP"),
            }]),
            json!(["TEE-BLUE", {
                "EUR": price(1795, "EUR"),
                "USD": null,
                "GBP": price(1585, "GBP"),
            }]),
        ]
    );
    assert_eq!(reports.total() - before.0, 1);
    assert_eq!(
        reports.price_errors()[before.1..],
        [PriceError::CalculationFailed {
            handle: "retail".to_owned(),
            kind: PriceListKind::Default,
            cause: MoneyError::InvalidRule,
        }]
    );
}

#[laravel::test]
async fn ac_shop_07_the_preview_of_a_draft_shows_its_variants_not_sellable() {
    let app = fixture::storefront_booted(fixture::storefront_builder(|_| {}).env(
        "APP_KEY",
        "base64:Y29tbWVyY2UtcHJldmlldy10ZXN0LWtleS0wMTIzNDU=",
    ))
    .await;
    fixture::tee(&app).await;
    fixture::tee_variants(&app).await;
    fixture::tee_prices(&app).await;
    let leaf = oxleaf::id::LeafId::from_uuid(app.id("shirt.tee")).expect("a leaf id");
    let (token, _) = app
        .resolve::<oxleaf::delivery::PreviewTokens>()
        .issue(leaf, "demo-en");

    let response = app
        .request("GET", &format!("/tee?token={token}"))
        .site("demo-en")
        .send()
        .await;

    let commerce = commerce(&response);
    assert_ne!(response.json()["preview"], Value::Null, "not a preview");
    let variants: Vec<Value> = commerce["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .map(|variant| json!([variant["sku"], variant["sellable"], variant["prices"]]))
        .collect();
    assert_eq!(
        variants,
        [
            json!(["TEE-RED", false, {
                "EUR": price(1995, "EUR"),
                "USD": price(2199, "USD"),
                "GBP": price(1762, "GBP"),
            }]),
            json!(["TEE-BLUE", false, {
                "EUR": price(1795, "EUR"),
                "USD": price(1999, "USD"),
                "GBP": price(1585, "GBP"),
            }]),
        ]
    );
}

#[laravel::test]
async fn ac_shop_08_a_site_in_no_market_gets_no_commerce_data() {
    let (app, retail) = fixture::storefront().await;
    fixture::shirt(&app, "shirt.bTee", "brand-b-en", "leaf.bHome", "tee").await;
    fixture::publish(&app, "shirt.bTee", "brand-b-en").await;
    dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": app.id("shirt.bTee"), "sku": "BTEE", "option_values": {} })
    )
    .expect("BTEE");
    fixture::set_eur_prices(&app, &retail, &[("BTEE", 1, 1995)]).await;

    let response = tee_page(&app, "brand-b-en").await;

    assert_eq!(response.status, 200, "{}", response.text());
    let body = response.json();
    assert_eq!(body["leaf"]["id"], json!(app.id("shirt.bTee")));
    assert_eq!(body["data"].get("commerce"), Some(&Value::Null));
}

/// `offers` on `site` for the seeded leaves `names`, as JSON.
async fn offers_on(app: &TestApp, site: &str, names: &[&str]) -> Value {
    let site = app
        .resolve::<oxleaf::site::SiteRegistry>()
        .site(site)
        .cloned()
        .expect("a site");
    let leaves: Vec<LeafId> = names
        .iter()
        .map(|name| LeafId::from_uuid(app.id(name)).expect("a leaf id"))
        .collect();
    let offers = app
        .scope(async || offers(&site, &leaves).await)
        .await
        .expect("the offers");
    serde_json::to_value(offers).expect("serializes")
}

#[laravel::test]
async fn ac_shop_09_an_offer_gives_the_lowest_price_of_a_leaf_s_sellable_variants() {
    let (app, _) = fixture::storefront().await;
    fixture::shirt(&app, "shirt.plain", "demo-en", "leaf.home", "plain").await;

    let offers = offers_on(&app, "demo-en", &["shirt.tee", "shirt.plain"]).await;

    assert_eq!(
        offers,
        json!([
            {
                "leaf": app.id("shirt.tee"),
                "sellable": true,
                "from": {
                    "EUR": price(1795, "EUR"),
                    "USD": price(1999, "USD"),
                    "GBP": price(1585, "GBP"),
                },
                "varies": { "EUR": true, "USD": true, "GBP": true },
            },
            {
                "leaf": app.id("shirt.plain"),
                "sellable": false,
                "from": { "EUR": null, "USD": null, "GBP": null },
                "varies": { "EUR": false, "USD": false, "GBP": false },
            },
        ])
    );
}

#[laravel::test]
async fn an_offer_of_a_leaf_that_is_not_live_is_not_sellable_and_names_no_price() {
    let app = fixture::storefront_booted(fixture::storefront_builder(|_| {})).await;
    fixture::tee(&app).await;
    fixture::tee_variants(&app).await;
    fixture::tee_prices(&app).await;

    let offers = offers_on(&app, "demo-en", &["shirt.tee"]).await;

    assert_eq!(
        offers,
        json!([{
            "leaf": app.id("shirt.tee"),
            "sellable": false,
            "from": { "EUR": null, "USD": null, "GBP": null },
            "varies": { "EUR": false, "USD": false, "GBP": false },
        }])
    );
}

#[laravel::test]
async fn ac_shop_10_an_inactive_variant_does_not_count_for_an_offer() {
    let (app, _) = fixture::storefront().await;
    let blue = fixture::variant_id(&app, "TEE-BLUE").await;
    dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": blue, "base_version": 1, "status": "inactive" })
    )
    .expect("TEE-BLUE is inactive");

    let offers = offers_on(&app, "demo-en", &["shirt.tee"]).await;

    assert_eq!(offers[0]["from"]["EUR"], price(1995, "EUR"));
    assert_eq!(offers[0]["varies"]["EUR"], json!(false));
}

/// A counter of the queries `app` runs from now on, on every connection, with the SQL of each.
/// A listener cannot be removed, so a test compares the counts before and after what it measures.
#[derive(Clone, Default)]
struct Queries(Arc<Mutex<Vec<String>>>);

impl Queries {
    async fn listen(app: &TestApp) -> Queries {
        let queries = Queries::default();
        let recorded = queries.clone();
        app.scope(async move || {
            db::listen(move |query| {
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
    async fn during<T>(&self, f: impl AsyncFnOnce() -> T) -> (T, Vec<String>) {
        let before = self.all().len();
        let value = f().await;
        (value, self.all().split_off(before))
    }
}

/// Stores the ECB rates EUR→USD 1.0832 and EUR→GBP 0.8412 for each of the `days` days up to and
/// including 2026-12-08, oldest first, as the import does.
async fn ecb_days(app: &TestApp, days: i64) {
    let last = at("2026-12-08T00:00:00Z").as_second();
    let rates: Vec<ObservedRate> = (0..days)
        .rev()
        .flat_map(|back| {
            let observed_at = Timestamp::from_second(last - back * 86_400).expect("a moment");
            [("USD", "1.0832"), ("GBP", "0.8412")].map(|(quote, rate)| ObservedRate {
                quote: Currency::from_code(quote).expect("a currency"),
                rate: rate.parse().expect("a rate"),
                observed_at,
            })
        })
        .collect();
    let eur = Currency::from_code("EUR").expect("EUR");
    fixture::run_op(app, async |cx| {
        store_provider_rates(&cx, "ecb", eur, &rates).await
    })
    .await
    .expect("the ECB rates");
}

/// What one page of the tee loads on a fresh app whose live tee has `variants` variants priced by
/// `retail`, with `days` days of ECB rates.
struct PageLoad {
    /// The SQL of the page's queries.
    queries: Vec<String>,
    /// The SQL of the page's reads of rates.
    rate_reads: Vec<String>,
    /// The SQL of the read of only the rates that can decide a rate at a moment.
    bounded_read: Vec<String>,
    /// The rates that read gives at now.
    bounded_rates: RateSet,
    /// How many rates the app stores.
    stored_rates: u64,
}

async fn page_load(variants: usize, days: i64) -> PageLoad {
    let app = booted().await;
    fixture::tee(&app).await;
    fixture::publish(&app, "shirt.tee", "demo-en").await;
    let leaf = app.id("shirt.tee");
    let colours: Vec<Value> = (1..=variants)
        .map(|n| json!({ "handle": format!("c{n}"), "label": format!("Colour {n}") }))
        .collect();
    dispatch!(
        &app,
        CreateOption,
        json!({ "leaf": leaf, "handle": "colour", "label": "Colour", "values": colours })
    )
    .expect("the option colour");
    let mut prices = Vec::new();
    for n in 1..=variants {
        let created = dispatch!(
            &app,
            CreateVariant,
            json!({ "leaf": leaf, "sku": format!("TEE-{n:02}"), "option_values": { "colour": format!("c{n}") } })
        )
        .expect("a variant")
        .output;
        prices.push(
            json!({ "variant": created.id, "currency": "EUR", "min_quantity": 1, "amount": 1995 }),
        );
    }
    let retail = fixture::retail(&app).await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": prices })
    )
    .expect("the prices");
    ecb_days(&app, days).await;
    let listener = Queries::listen(&app).await;

    let (response, queries) = listener
        .during(async || tee_page(&app, "demo-en").await)
        .await;

    let commerce = commerce(&response);
    assert_eq!(
        commerce["variants"].as_array().map(Vec::len),
        Some(variants)
    );
    assert_eq!(commerce["variants"][0]["prices"]["USD"], price(2199, "USD"));
    let eur = Currency::from_code("EUR").expect("EUR");
    let usd = Currency::from_code("USD").expect("USD");
    let gbp = Currency::from_code("GBP").expect("GBP");
    let (bounded_rates, bounded_read) = listener
        .during(async || {
            app.scope(async || load_effective_rates("ecb", eur, at(NOW), &[eur, usd, gbp]).await)
                .await
                .expect("the rates")
        })
        .await;
    let stored_rates = app
        .scope(async || db::table("commerce_exchange_rates").count().await)
        .await
        .expect("the count");
    let rate_reads = queries
        .iter()
        .filter(|sql| sql.contains("commerce_exchange_rates"))
        .cloned()
        .collect();
    PageLoad {
        queries,
        rate_reads,
        bounded_read,
        bounded_rates,
        stored_rates,
    }
}

#[laravel::test]
async fn ac_shop_11_the_page_s_queries_do_not_grow_with_variants_or_rates() {
    let small = page_load(2, 1).await;
    let large = page_load(20, 365).await;

    assert_eq!(
        large.queries.len(),
        small.queries.len(),
        "{:#?}\n{:#?}",
        small.queries,
        large.queries
    );
    assert_eq!(small.rate_reads, small.bounded_read);
    assert_eq!(large.rate_reads, large.bounded_read);
    assert_eq!((small.stored_rates, large.stored_rates), (2, 730));
    let ecb = |quote: &str, rate: &str| ExchangeRate {
        base: Currency::from_code("EUR").expect("EUR"),
        quote: Currency::from_code(quote).expect("a currency"),
        rate: rate.parse().expect("a rate"),
        source: RateSource::Provider("ecb".to_owned()),
        pinned: false,
        observed_at: at("2026-12-08T00:00:00Z"),
    };
    let one_row_per_quote = RateSet::new(
        "ecb",
        Currency::from_code("EUR").expect("EUR"),
        [ecb("USD", "1.0832"), ecb("GBP", "0.8412")],
    );
    assert_eq!(small.bounded_rates, one_row_per_quote);
    assert_eq!(large.bounded_rates, one_row_per_quote);
}

#[laravel::test]
async fn offers_run_no_query_for_no_leaves_or_on_a_site_in_no_market() {
    let (app, _) = fixture::storefront().await;
    let queries = Queries::listen(&app).await;

    let (none, none_sql) = queries
        .during(async || offers_on(&app, "demo-en", &[]).await)
        .await;
    let (elsewhere, elsewhere_sql) = queries
        .during(async || offers_on(&app, "brand-b-en", &["shirt.tee"]).await)
        .await;

    assert_eq!(none, json!([]));
    assert_eq!(
        elsewhere,
        json!([{ "leaf": app.id("shirt.tee"), "sellable": false, "from": {}, "varies": {} }])
    );
    assert_eq!(
        (none_sql, elsewhere_sql),
        (Vec::<String>::new(), Vec::new())
    );
}

#[laravel::test]
async fn the_queries_of_offers_do_not_grow_with_the_leaves() {
    let (app, _) = fixture::storefront().await;
    let unknown = "0b7c0000-0000-4000-8000-0000000000ff";
    let queries = Queries::listen(&app).await;

    let (one, one_sql) = queries
        .during(async || offers_on(&app, "demo-en", &["shirt.tee"]).await)
        .await;
    let (three, three_sql) = queries
        .during(async || {
            let site = app
                .resolve::<oxleaf::site::SiteRegistry>()
                .site("demo-en")
                .cloned()
                .expect("a site");
            let leaves = [
                LeafId::from_uuid(app.id("shirt.tee")).expect("a leaf id"),
                unknown.parse().expect("a leaf id"),
                LeafId::from_uuid(app.id("shirt.tee")).expect("a leaf id"),
            ];
            let offers = app
                .scope(async || offers(&site, &leaves).await)
                .await
                .expect("the offers");
            serde_json::to_value(offers).expect("serializes")
        })
        .await;

    assert_eq!(three_sql.len(), one_sql.len());
    assert_eq!(three[0], one[0]);
    assert_eq!(three[2], one[0]);
    assert_eq!(
        three[1],
        json!({
            "leaf": unknown,
            "sellable": false,
            "from": { "EUR": null, "USD": null, "GBP": null },
            "varies": { "EUR": false, "USD": false, "GBP": false },
        })
    );
}

#[laravel::test]
async fn ac_shop_12_the_page_s_prices_are_those_of_the_resolve_read() {
    let (app, _) = fixture::storefront().await;
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "USD", "rate": "1.10", "pinned": true, "observed_at": "2026-12-10T00:00:00Z" })
    )
    .expect("a pinned rate");
    let newer: Vec<ObservedRate> = [("USD", "1.13"), ("GBP", "0.85")]
        .map(|(quote, rate)| ObservedRate {
            quote: Currency::from_code(quote).expect("a currency"),
            rate: rate.parse().expect("a rate"),
            observed_at: at("2026-12-12T00:00:00Z"),
        })
        .into();
    let eur = Currency::from_code("EUR").expect("EUR");
    fixture::run_op(&app, async |cx| {
        store_provider_rates(&cx, "ecb", eur, &newer).await
    })
    .await
    .expect("newer ECB rates");

    let commerce = commerce(&tee_page(&app, "demo-en").await);

    let mut compared = 0;
    for variant in commerce["variants"].as_array().expect("variants") {
        for code in ["EUR", "USD", "GBP"] {
            let read: PriceResolve = decode(json!({
                "variant": variant["id"],
                "currency": code,
                "site": "demo-en",
                "at": NOW,
            }))
            .expect("the input decodes");
            let resolved =
                fixture::run_op(&app, async move |cx| read.run(&cx, &ListScope::All).await)
                    .await
                    .expect("a price");
            let resolved = serde_json::to_value(resolved).expect("serializes");
            let mut expected = resolved["unit_price"].clone();
            expected["prices_include_tax"] = resolved["prices_include_tax"].clone();

            assert_eq!(
                variant["prices"][code], expected,
                "{} in {code}",
                variant["sku"]
            );
            compared += 1;
        }
    }
    assert_eq!(compared, 6);
    assert_eq!(commerce["variants"][0]["prices"]["USD"], price(2199, "USD"));
}

#[laravel::test]
async fn the_page_reads_no_rates_when_no_list_derives_a_currency() {
    let app = booted().await;
    fixture::tee(&app).await;
    fixture::publish(&app, "shirt.tee", "demo-en").await;
    fixture::tee_variants(&app).await;
    let shop = dispatch!(
        &app,
        CreatePriceList,
        json!({
            "handle": "shop",
            "name": "Shop",
            "kind": "default",
            "base_currency": "EUR",
            "prices_include_tax": true,
            "markets": ["eu"],
        })
    )
    .expect("the list shop")
    .output;
    fixture::set_eur_prices(&app, &shop, &[("TEE-RED", 1, 1995), ("TEE-BLUE", 1, 1795)]).await;
    fixture::ecb_rates(&app).await;
    let listener = Queries::listen(&app).await;

    let (response, queries) = listener
        .during(async || tee_page(&app, "demo-en").await)
        .await;

    assert_eq!(
        prices(&commerce(&response)),
        [
            json!(["TEE-RED", { "EUR": price(1995, "EUR"), "USD": null, "GBP": null }]),
            json!(["TEE-BLUE", { "EUR": price(1795, "EUR"), "USD": null, "GBP": null }]),
        ]
    );
    assert!(
        !queries
            .iter()
            .any(|sql| sql.contains("commerce_exchange_rates")),
        "{queries:#?}"
    );
}
