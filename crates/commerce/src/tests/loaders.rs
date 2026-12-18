//! The loaders that feed `resolve_price` and the read `commerce_price_resolve`, on the complete
//! `catalog` fixture.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use laravel::db::{self, col};
use laravel::time::Timestamp;
use oxleaf::action::ErrorKind;
use oxleaf::testing::TestApp;
use oxleaf_commerce_pricing::{
    CurrencyMode, CurrencyOffer, CustomerContext, ExchangeRate, MarketHandle, PriceListAudience,
    PriceListSnapshot, PriceListStatus, PriceQuery, PriceRow, Quantity, RateSet, RateSource,
    ShippingMethodSnapshot, ShippingMethodStatus, VariantId, WeightTier, resolve_price,
};
use oxleaf_money::{Currency, Money, RoundingRule};
use serde_json::{Value, json};

use super::fixture::{self, dispatch, run_op};
use crate::access::ListScope;
use crate::catalog::Variants;
use crate::fx::ObservedRate;
use crate::markets::CommerceSettings;
use crate::ops::decode::decode;
use crate::prices::PriceListView;
use crate::prices::lines::{LineInput, PricedLine, price_lines};
use crate::prices::lists::CreatePriceList;
use crate::prices::loader::{load_effective_rates, load_price_lists, load_rates};
use crate::prices::resolve::PriceResolve;
use crate::prices::set_prices::SetPrices;
use crate::rates::actions::SetExchangeRate;
use crate::rates::store_provider_rates;
use crate::shipping::loader::load_snapshots;

fn at(text: &str) -> Timestamp {
    text.parse().expect("a time")
}

fn currency(code: &str) -> Currency {
    Currency::from_code(code).expect("a currency")
}

fn eur(minor: i64) -> Money {
    Money {
        minor,
        currency: currency("EUR"),
    }
}

/// Acme of the fixture: the company of the list `acme`, in the group of the list `dealers`, so
/// every list of the fixture is for it.
fn acme_customer(dealers: &PriceListView, acme: &PriceListView) -> CustomerContext {
    CustomerContext::Company {
        id: acme.company.expect("a company list"),
        group: dealers.customer_group,
    }
}

fn quantity(value: i64) -> Quantity {
    Quantity::new(value).expect("a quantity")
}

/// The snapshot `load_price_lists` must give for a list of the fixture, without prices.
fn snapshot_of(view: &PriceListView, audience: PriceListAudience) -> PriceListSnapshot {
    PriceListSnapshot {
        id: view.id,
        handle: view.handle.clone(),
        audience,
        base_currency: currency("EUR"),
        prices_include_tax: view.handle == "retail",
        priority: 0,
        status: PriceListStatus::Active,
        starts_at: None,
        ends_at: None,
        markets: vec![MarketHandle::new("eu")],
        currencies: Vec::new(),
        prices: Vec::new(),
    }
}

#[laravel::test]
async fn the_price_lists_load_as_snapshots_with_only_the_variant_s_prices() {
    let app = fixture::catalog().await;
    let [retail, dealers, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [
            { "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 2095 },
        ]})
    )
    .expect("a HO-BLUE price");
    let group = dealers.customer_group.expect("a group list");
    let company = acme.company.expect("a company list");
    let row = |min_quantity: i64, amount: i64| PriceRow {
        variant: VariantId(red),
        min_quantity: quantity(min_quantity),
        amount: eur(amount),
    };

    let lists = app
        .scope(async || {
            load_price_lists(
                Variants::Ids(&[red]),
                acme_customer(&dealers, &acme),
                &ListScope::All,
            )
            .await
        })
        .await
        .expect("loaded");

    assert_eq!(
        lists,
        [
            PriceListSnapshot {
                starts_at: Some(at("2026-12-01T00:00:00Z")),
                ends_at: Some(at("2027-01-01T00:00:00Z")),
                prices: vec![row(1, 1100)],
                ..snapshot_of(&acme, PriceListAudience::Company(company))
            },
            PriceListSnapshot {
                prices: vec![row(1, 1200)],
                ..snapshot_of(&dealers, PriceListAudience::Group(group))
            },
            PriceListSnapshot {
                currencies: vec![
                    CurrencyOffer {
                        currency: currency("GBP"),
                        mode: CurrencyMode::DerivedMargin {
                            margin: "0.05".parse().expect("a margin"),
                            rounding: RoundingRule::Minor,
                        },
                    },
                    CurrencyOffer {
                        currency: currency("USD"),
                        mode: CurrencyMode::Derived {
                            rounding: RoundingRule::Ending {
                                modulus: 100,
                                remainder: 99,
                            },
                        },
                    },
                ],
                prices: vec![row(1, 1995), row(10, 1750)],
                ..snapshot_of(&retail, PriceListAudience::Default)
            },
        ]
    );
}

/// A counter of the queries `app` runs from now on, on every connection. A listener cannot be
/// removed, so a test compares the counts before and after what it measures.
async fn query_counter(app: &TestApp) -> Arc<AtomicUsize> {
    let queries = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&queries);
    app.scope(async move || {
        db::listen(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
        });
    })
    .await;
    queries
}

#[laravel::test]
async fn the_price_lists_load_the_prices_of_many_variants_in_four_queries() {
    let app = fixture::catalog().await;
    let [retail, dealers, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": retail.id, "prices": [
            { "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 2095 },
        ]})
    )
    .expect("a HO-BLUE price");
    let customer = acme_customer(&dealers, &acme);
    let queries = query_counter(&app).await;
    let load = async |variants: &[laravel::str::Uuid]| {
        let before = queries.load(Ordering::SeqCst);
        let lists = app
            .scope(async || {
                load_price_lists(Variants::Ids(variants), customer, &ListScope::All).await
            })
            .await
            .expect("loaded");
        (lists, queries.load(Ordering::SeqCst) - before)
    };
    let row = |variant, min_quantity: i64, amount: i64| PriceRow {
        variant: VariantId(variant),
        min_quantity: quantity(min_quantity),
        amount: eur(amount),
    };

    let (_, one) = load(&[red]).await;
    let (lists, both) = load(&[red, blue]).await;

    assert_eq!((one, both), (4, 4));
    let retail_prices = &lists
        .iter()
        .find(|list| list.handle == "retail")
        .expect("retail")
        .prices;
    let of = |variant| {
        retail_prices
            .iter()
            .filter(|row| row.variant == VariantId(variant))
            .copied()
            .collect::<Vec<_>>()
    };
    assert_eq!(of(red), [row(red, 1, 1995), row(red, 10, 1750)]);
    assert_eq!(of(blue), [row(blue, 1, 2095)]);
}

#[laravel::test]
async fn a_list_s_status_priority_and_fixed_currencies_load_as_stored() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let list = dispatch!(
        &app,
        CreatePriceList,
        json!({
            "handle": "outlet",
            "name": "Outlet",
            "kind": "default",
            "base_currency": "EUR",
            "prices_include_tax": true,
            "priority": -3,
            "status": "inactive",
            "markets": ["eu"],
            "currencies": { "USD": { "mode": "fixed" } },
        })
    )
    .expect("the list outlet")
    .output;
    let red = fixture::variant_id(&app, "HO-RED").await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": list.id, "prices": [
            { "variant": red, "currency": "USD", "min_quantity": 1, "amount": 2500 },
        ]})
    )
    .expect("a USD price");

    let lists = app
        .scope(async || {
            load_price_lists(
                Variants::Ids(&[red]),
                CustomerContext::Anonymous,
                &ListScope::All,
            )
            .await
        })
        .await
        .expect("loaded");

    assert_eq!(
        lists,
        [PriceListSnapshot {
            prices_include_tax: true,
            priority: -3,
            status: PriceListStatus::Inactive,
            currencies: vec![CurrencyOffer {
                currency: currency("USD"),
                mode: CurrencyMode::Fixed,
            }],
            prices: vec![PriceRow {
                variant: VariantId(red),
                min_quantity: Quantity::ONE,
                amount: Money {
                    minor: 2500,
                    currency: currency("USD"),
                },
            }],
            ..snapshot_of(&list, PriceListAudience::Default)
        }]
    );
}

#[laravel::test]
async fn the_rates_load_in_insertion_order_for_the_provider_given() {
    let app = fixture::catalog().await;
    for rate in ["1.20", "1.10"] {
        dispatch!(
            &app,
            SetExchangeRate,
            json!({ "base": "EUR", "quote": "USD", "rate": rate, "pinned": true, "observed_at": "2026-12-08T09:00:00Z" })
        )
        .expect("a manual rate");
    }
    fixture::ecb_rates(&app).await;
    let rate = |quote: &str, rate: &str, source: RateSource, pinned: bool, observed_at: &str| {
        ExchangeRate {
            base: currency("EUR"),
            quote: currency(quote),
            rate: rate.parse().expect("a rate"),
            source,
            pinned,
            observed_at: at(observed_at),
        }
    };
    let ecb = || RateSource::Provider("ecb".to_owned());

    let rates = app
        .scope(async || load_rates("ecb", currency("EUR")).await)
        .await
        .expect("loaded");

    assert_eq!(
        rates,
        RateSet::new(
            "ecb",
            currency("EUR"),
            [
                rate(
                    "USD",
                    "1.2",
                    RateSource::Manual,
                    true,
                    "2026-12-08T09:00:00Z"
                ),
                rate(
                    "USD",
                    "1.1",
                    RateSource::Manual,
                    true,
                    "2026-12-08T09:00:00Z"
                ),
                rate("USD", "1.0832", ecb(), false, "2026-12-08T00:00:00Z"),
                rate("GBP", "0.8412", ecb(), false, "2026-12-08T00:00:00Z"),
            ]
        )
    );
}

/// Stores the ECB rates EUR→USD `usd` and EUR→GBP `gbp` for each moment of `days`, oldest first,
/// as the import does.
async fn ecb_days(app: &TestApp, days: &[Timestamp], usd: &str, gbp: &str) {
    let rates: Vec<ObservedRate> = days
        .iter()
        .flat_map(|&observed_at| {
            [("USD", usd), ("GBP", gbp)].map(|(quote, rate)| ObservedRate {
                quote: currency(quote),
                rate: rate.parse().expect("a rate"),
                observed_at,
            })
        })
        .collect();
    run_op(app, async |cx| {
        store_provider_rates(&cx, "ecb", currency("EUR"), &rates).await
    })
    .await
    .expect("the ECB rates");
}

/// The moment `days` whole days before `moment`.
fn days_before(moment: &str, days: i64) -> Timestamp {
    Timestamp::from_second(at(moment).as_second() - days * 86_400).expect("a moment")
}

/// A stored rate as a [`RateSet`] holds it.
fn stored(
    quote: &str,
    rate: &str,
    source: RateSource,
    pinned: bool,
    observed_at: &str,
) -> ExchangeRate {
    ExchangeRate {
        base: currency("EUR"),
        quote: currency(quote),
        rate: rate.parse().expect("a rate"),
        source,
        pinned,
        observed_at: at(observed_at),
    }
}

fn ecb() -> RateSource {
    RateSource::Provider("ecb".to_owned())
}

#[laravel::test]
async fn ac_shop_11_a_year_of_rates_loads_no_more_rows_than_one_day() {
    let app = fixture::catalog().await;
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "USD", "rate": "1.10", "pinned": true, "observed_at": "2026-12-01T00:00:00Z" })
    )
    .expect("a pinned rate");
    ecb_days(&app, &[at("2026-12-15T00:00:00Z")], "1.0832", "0.8412").await;
    let load = async || {
        app.scope(async || load_effective_rates("ecb", currency("EUR"), at(NOW), &in_play()).await)
            .await
            .expect("loaded")
    };
    let day = load().await;
    let older: Vec<Timestamp> = (1..365)
        .rev()
        .map(|days| days_before("2026-12-15T00:00:00Z", days))
        .collect();
    ecb_days(&app, &older, "1.05", "0.85").await;
    ecb_days(&app, &[at("2026-12-16T00:00:00Z")], "1.20", "0.90").await;

    let year = load().await;

    assert_eq!(
        day,
        RateSet::new(
            "ecb",
            currency("EUR"),
            [
                stored(
                    "USD",
                    "1.1",
                    RateSource::Manual,
                    true,
                    "2026-12-01T00:00:00Z"
                ),
                stored("USD", "1.0832", ecb(), false, "2026-12-15T00:00:00Z"),
                stored("GBP", "0.8412", ecb(), false, "2026-12-15T00:00:00Z"),
            ]
        )
    );
    assert_eq!(year, day);
}

/// The currencies a price in the market `eu` converts from or into: EUR, USD and GBP.
fn in_play() -> [Currency; 3] {
    [currency("EUR"), currency("USD"), currency("GBP")]
}

#[laravel::test]
async fn of_years_of_daily_rates_only_those_into_the_currencies_in_play_load() {
    const QUOTES: [&str; 30] = [
        "AUD", "BRL", "COP", "CAD", "CHF", "CNY", "CZK", "DKK", "GBP", "HKD", "HUF", "IDR", "ILS",
        "INR", "ISK", "JPY", "KRW", "MXN", "MYR", "NOK", "NZD", "PHP", "PLN", "RON", "SEK", "SGD",
        "THB", "TRY", "USD", "ZAR",
    ];
    let app = fixture::catalog().await;
    let days: Vec<Timestamp> = (0..3 * 365)
        .rev()
        .map(|days| days_before("2026-12-15T00:00:00Z", days))
        .collect();
    let rows: Vec<_> = days
        .iter()
        .flat_map(|&observed_at| {
            QUOTES.map(|quote| {
                db::values! {
                    id: laravel::str::Uuid::new_v4(),
                    base: "EUR",
                    quote: quote,
                    rate: "1.5",
                    source: "provider:ecb",
                    pinned: false,
                    observed_at: observed_at,
                    created_at: observed_at,
                }
            })
        })
        .collect();
    app.scope(async || {
        for chunk in rows.chunks(1_000) {
            db::table("commerce_exchange_rates")
                .insert(chunk.to_vec())
                .await
                .expect("the rates");
        }
    })
    .await;

    let rates = app
        .scope(async || load_effective_rates("ecb", currency("EUR"), at(NOW), &in_play()).await)
        .await
        .expect("loaded");

    assert_eq!(
        rates,
        RateSet::new(
            "ecb",
            currency("EUR"),
            ["GBP", "USD"].map(|quote| stored(quote, "1.5", ecb(), false, "2026-12-15T00:00:00Z"))
        )
    );
}

#[laravel::test]
async fn of_each_pair_source_and_pinning_only_the_newest_rate_by_then_loads() {
    let app = fixture::catalog().await;
    for (rate, pinned, observed_at) in [
        ("1.20", true, "2026-12-08T09:00:00Z"),
        ("1.10", true, "2026-12-08T09:00:00Z"),
        ("1.14", false, "2026-12-09T00:00:00Z"),
        ("1.15", false, "2026-12-10T00:00:00Z"),
        ("1.16", false, "2026-12-20T00:00:00Z"),
    ] {
        dispatch!(
            &app,
            SetExchangeRate,
            json!({ "base": "EUR", "quote": "USD", "rate": rate, "pinned": pinned, "observed_at": observed_at })
        )
        .expect("a manual rate");
    }
    fixture::ecb_rates(&app).await;
    ecb_days(&app, &[at("2026-12-14T00:00:00Z")], "1.09", "0.85").await;
    let other = [ObservedRate {
        quote: currency("USD"),
        rate: "1.3".parse().expect("a rate"),
        observed_at: at("2026-12-14T00:00:00Z"),
    }];
    run_op(&app, async |cx| {
        store_provider_rates(&cx, "test", currency("EUR"), &other).await
    })
    .await
    .expect("another provider's rate");

    let rates = app
        .scope(async || load_effective_rates("ecb", currency("EUR"), at(NOW), &in_play()).await)
        .await
        .expect("loaded");

    assert_eq!(
        rates,
        RateSet::new(
            "ecb",
            currency("EUR"),
            [
                stored(
                    "USD",
                    "1.1",
                    RateSource::Manual,
                    true,
                    "2026-12-08T09:00:00Z"
                ),
                stored(
                    "USD",
                    "1.15",
                    RateSource::Manual,
                    false,
                    "2026-12-10T00:00:00Z"
                ),
                stored("USD", "1.09", ecb(), false, "2026-12-14T00:00:00Z"),
                stored("GBP", "0.85", ecb(), false, "2026-12-14T00:00:00Z"),
                stored(
                    "USD",
                    "1.3",
                    RateSource::Provider("test".to_owned()),
                    false,
                    "2026-12-14T00:00:00Z"
                ),
            ]
        )
    );
}

#[laravel::test]
async fn ac_shop_12_the_rates_loaded_for_a_moment_price_as_the_full_history_does() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    dispatch!(
        &app,
        SetExchangeRate,
        json!({ "base": "EUR", "quote": "USD", "rate": "1.10", "pinned": true, "observed_at": "2026-12-10T00:00:00Z" })
    )
    .expect("a pinned rate");
    ecb_days(&app, &[at("2026-12-12T00:00:00Z")], "1.13", "0.85").await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let lists = app
        .scope(async || {
            load_price_lists(
                Variants::Ids(&[red]),
                CustomerContext::Anonymous,
                &ListScope::All,
            )
            .await
        })
        .await
        .expect("the lists");
    let full = app
        .scope(async || load_rates("ecb", currency("EUR")).await)
        .await
        .expect("every rate");
    let price = |code: &str, moment: Timestamp, rates: &RateSet| {
        let query = PriceQuery {
            variant: VariantId(red),
            quantity: Quantity::ONE,
            currency: currency(code),
            market: MarketHandle::new("eu"),
            customer: CustomerContext::Anonymous,
            at: moment,
            sellable: true,
        };
        resolve_price(&query, &lists, rates).map(|price| {
            let price = serde_json::to_value(price).expect("serializes");
            json!([price["unit_price"], price["derivation"]["rate"]])
        })
    };

    let mut pinned = None;
    for moment in [
        "2026-12-07T00:00:00Z",
        "2026-12-08T00:00:00Z",
        "2026-12-11T00:00:00Z",
        "2026-12-12T00:00:00Z",
        NOW,
    ] {
        let moment = at(moment);
        let bounded = app
            .scope(async || load_effective_rates("ecb", currency("EUR"), moment, &in_play()).await)
            .await
            .expect("the effective rates");
        for code in ["EUR", "USD", "GBP"] {
            let expected = price(code, moment, &full);

            assert_eq!(
                price(code, moment, &bounded),
                expected,
                "{code} at {moment}"
            );
            if moment == at(NOW) && code == "USD" {
                pinned = Some(expected);
            }
        }
    }
    assert_eq!(
        pinned.expect("priced at now").expect("a USD price"),
        json!([{ "amount": 2199, "currency": "USD" }, "1.1"])
    );
}

/// The fixture's now: 2026-12-15T12:00Z.
const NOW: &str = "2026-12-15T12:00:00Z";

/// Runs `commerce_price_resolve` with `input`, at 2026-12-15T12:00Z and in the market `eu` unless
/// the input says otherwise.
async fn resolve(app: &TestApp, input: Value) -> Result<Value, oxleaf::Error> {
    let mut input = input;
    let object = input.as_object_mut().expect("an object");
    object
        .entry("at")
        .or_insert_with(|| json!("2026-12-15T12:00:00Z"));
    if !object.contains_key("site") {
        object.entry("market").or_insert_with(|| json!("eu"));
    }
    let read: PriceResolve = decode(input).expect("the input decodes");
    run_op(app, async move |cx| read.run(&cx, &ListScope::All).await)
        .await
        .map(|price| serde_json::to_value(price).expect("serializes"))
}

/// The amount, currency and list of a resolved price.
fn price_of(resolved: &Value) -> Value {
    json!([
        resolved["unit_price"]["amount"],
        resolved["unit_price"]["currency"],
        resolved["price_list"]["handle"],
    ])
}

#[laravel::test]
async fn the_resolve_read_gives_ac_price_01_s_price_on_the_fixture() {
    let app = fixture::catalog().await;
    let [retail, _, _] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(
        &app,
        json!({ "variant": red, "quantity": 1, "currency": "EUR" }),
    )
    .await
    .expect("a price");

    assert_eq!(
        resolved,
        json!({
            "unit_price": { "amount": 1995, "currency": "EUR" },
            "prices_include_tax": true,
            "price_list": { "id": retail.id, "handle": "retail", "kind": "default" },
            "tier": { "min_quantity": 1 },
            "source": "stored",
            "derivation": null,
            "sellable": false,
            "skipped": [],
        })
    );
}

#[laravel::test]
async fn only_the_lists_for_the_customer_load() {
    let app = fixture::catalog().await;
    let [_, dealers, _] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let handles = async |customer| {
        app.scope(async || load_price_lists(Variants::Ids(&[red]), customer, &ListScope::All).await)
            .await
            .expect("loaded")
            .into_iter()
            .map(|list| list.handle)
            .collect::<Vec<_>>()
    };
    let group = dealers.customer_group.expect("a group list");

    assert_eq!(handles(CustomerContext::Anonymous).await, ["retail"]);
    assert_eq!(
        handles(CustomerContext::Group(group)).await,
        ["dealers", "retail"]
    );
}

#[laravel::test]
async fn the_resolve_read_derives_a_price_from_the_loaded_rates() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(&app, json!({ "variant": red, "currency": "USD" }))
        .await
        .expect("a price");

    assert_eq!(price_of(&resolved), json!([2199, "USD", "retail"]));
    assert_eq!(resolved["tier"], json!({ "min_quantity": 1 }));
    assert_eq!(
        resolved["derivation"],
        json!({
            "base_amount": { "amount": 1995, "currency": "EUR" },
            "rate": "1.0832",
            "rate_source": "provider:ecb",
            "rate_observed_at": "2026-12-08T00:00:00Z",
            "stale": true,
            "margin": null,
            "exact": "2160.984",
            "rounding": { "kind": "ending", "modulus": 100, "remainder": 99 },
        })
    );
}

#[laravel::test]
async fn the_resolve_read_derives_through_the_configured_provider() {
    let app = fixture::with_test_provider().await;
    fixture::complete(&app).await;
    fixture::test_rates(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(&app, json!({ "variant": red, "currency": "GBP" }))
        .await
        .expect("a price");

    assert_eq!(
        (
            &resolved["derivation"]["rate"],
            &resolved["derivation"]["rate_source"]
        ),
        (
            &json!("0.8412045060658578856152512998"),
            &json!("provider:test")
        )
    );
}

#[laravel::test]
async fn the_resolve_read_takes_the_quantity_s_tier() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(
        &app,
        json!({ "variant": red, "quantity": 12, "currency": "EUR" }),
    )
    .await
    .expect("a price");

    assert_eq!(price_of(&resolved), json!([1750, "EUR", "retail"]));
}

#[laravel::test]
async fn the_resolve_read_prices_for_a_customer_group() {
    let app = fixture::catalog().await;
    let [_, dealers, _] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(
        &app,
        json!({ "variant": red, "currency": "EUR", "customer_group": dealers.customer_group }),
    )
    .await
    .expect("a price");

    assert_eq!(price_of(&resolved), json!([1200, "EUR", "dealers"]));
    assert_eq!(resolved["prices_include_tax"], false);
}

#[laravel::test]
async fn the_resolve_read_prices_for_a_company_and_falls_back_to_its_group() {
    let app = fixture::catalog().await;
    let [_, _, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let input =
        |at: &str| json!({ "variant": red, "currency": "EUR", "company": acme.company, "at": at });

    let within = resolve(&app, input("2026-12-15T12:00:00Z"))
        .await
        .expect("a price");
    let after = resolve(&app, input("2027-01-02T00:00:00Z"))
        .await
        .expect("a price");

    assert_eq!(price_of(&within), json!([1100, "EUR", "acme"]));
    assert_eq!(price_of(&after), json!([1200, "EUR", "dealers"]));
    assert_eq!(
        after["skipped"][0],
        json!({ "handle": "acme", "kind": "company", "reason": "not_in_effect" })
    );
}

#[laravel::test]
async fn the_resolve_read_finds_the_market_of_a_site() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let resolved = resolve(
        &app,
        json!({ "variant": red, "currency": "EUR", "site": "demo-nl" }),
    )
    .await
    .expect("a price");

    assert_eq!(price_of(&resolved), json!([1995, "EUR", "retail"]));
}

#[laravel::test]
async fn the_resolve_read_resolves_at_now_when_no_moment_is_given() {
    let app = fixture::catalog().await;
    let [_, _, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    app.clock().set(at("2027-01-02T00:00:00Z"));
    let input: PriceResolve = decode(
        json!({ "variant": red, "currency": "EUR", "market": "eu", "company": acme.company }),
    )
    .expect("the input decodes");

    let resolved = run_op(&app, async move |cx| input.run(&cx, &ListScope::All).await)
        .await
        .expect("a price");

    assert_eq!(resolved.price_list.handle, "dealers");
}

#[laravel::test]
async fn no_price_is_not_found_with_the_lists_passed_over_in_its_message() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;

    let error = resolve(&app, json!({ "variant": blue, "currency": "EUR" }))
        .await
        .expect_err("no price");

    assert_eq!(
        error.to_json(),
        json!({ "error": {
            "kind": "not_found",
            "message": "There is no price. The lists passed over: retail (default): no_price.",
            "resource": "price",
        }})
    );
}

#[laravel::test]
async fn a_derived_price_that_cannot_be_calculated_is_internal() {
    let app = fixture::catalog().await;
    let [retail, _, _] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    app.scope(async || {
        db::table("commerce_price_list_currencies")
            .filter(col("price_list_id").eq(retail.id.0) & col("currency").eq("USD"))
            .update(db::values! { rounding: db::Value::json(json!({ "kind": "increment", "step": 0 })) })
            .await
    })
    .await
    .expect("the rule is broken");

    let error = resolve(&app, json!({ "variant": red, "currency": "USD" }))
        .await
        .expect_err("no calculation");

    assert_eq!(error.kind, ErrorKind::Internal);
    assert!(error.message.contains("retail"), "{}", error.message);
}

#[laravel::test]
async fn the_resolve_read_refuses_a_market_and_a_customer_it_cannot_tell() {
    let app = fixture::catalog().await;
    let [_, dealers, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let issue = |error: oxleaf::Error| {
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{error:?}");
        let issue = &error.to_json()["error"]["issues"][0];
        json!([issue["pointer"], issue["code"]])
    };
    let neither: PriceResolve =
        decode(json!({ "variant": red, "currency": "EUR" })).expect("decodes");

    let without_market = run_op(&app, async move |cx| {
        neither.run(&cx, &ListScope::All).await
    })
    .await
    .expect_err("no market");
    let both_markets = resolve(
        &app,
        json!({ "variant": red, "currency": "EUR", "site": "demo-en", "market": "eu" }),
    )
    .await
    .expect_err("two markets");
    let both_customers = resolve(
        &app,
        json!({ "variant": red, "currency": "EUR", "customer_group": dealers.customer_group, "company": acme.company }),
    )
    .await
    .expect_err("two customers");

    assert_eq!(issue(without_market), json!(["/market", "missing"]));
    assert_eq!(issue(both_markets), json!(["/site", "format"]));
    assert_eq!(issue(both_customers), json!(["/company", "format"]));
}

#[laravel::test]
async fn the_resolve_read_does_not_find_what_does_not_exist() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let nobody = "0b7c0000-0000-4000-8000-0000000000ff";
    let not_found = |error: oxleaf::Error| {
        let json = error.to_json();
        json!([
            json["error"]["kind"],
            json["error"]["resource"],
            json["error"]["id"]
        ])
    };

    for (input, expected) in [
        (
            json!({ "variant": red, "currency": "EUR", "market": "us" }),
            json!(["not_found", "market", "us"]),
        ),
        (
            json!({ "variant": red, "currency": "EUR", "site": "lab-en" }),
            json!(["not_found", "site", "lab-en"]),
        ),
        (
            json!({ "variant": nobody, "currency": "EUR" }),
            json!(["not_found", "variant", nobody]),
        ),
        (
            json!({ "variant": red, "currency": "EUR", "company": nobody }),
            json!(["not_found", "company", nobody]),
        ),
        (
            json!({ "variant": red, "currency": "EUR", "customer_group": nobody }),
            json!(["not_found", "customer_group", nobody]),
        ),
    ] {
        let error = resolve(&app, input.clone()).await.expect_err("not found");

        assert_eq!(not_found(error), expected, "{input}");
    }
}

#[laravel::test]
async fn a_stored_list_that_breaks_its_rules_does_not_load() {
    let app = fixture::catalog().await;
    let [retail, dealers, acme] = fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let customer = acme_customer(&dealers, &acme);
    let load = async || {
        app.scope(async || load_price_lists(Variants::Ids(&[red]), customer, &ListScope::All).await)
            .await
    };
    let corrupt = async |table: &str, filter: db::Condition, values: db::Values| {
        app.scope(async || db::table(table).filter(filter).update(values).await)
            .await
    };

    // The database itself refuses a group list without a group.
    let no_group = corrupt(
        "commerce_price_lists",
        col("id").eq(dealers.id.0),
        db::values! { customer_group_id: None::<laravel::str::Uuid> },
    )
    .await
    .expect_err("a group list without a group");
    corrupt(
        "commerce_price_list_currencies",
        col("price_list_id").eq(retail.id.0) & col("currency").eq("GBP"),
        db::values! { margin: None::<String> },
    )
    .await
    .expect("corrupted");
    let no_margin = load().await.expect_err("a derived_margin without a margin");

    assert!(db::is_check_violation(&no_group), "{no_group}");
    assert_eq!(no_margin.kind, ErrorKind::Internal);
}

#[laravel::test]
async fn no_price_without_any_list_is_not_found_without_lists_passed_over() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let error = resolve(&app, json!({ "variant": red, "currency": "EUR" }))
        .await
        .expect_err("no price");

    assert_eq!(error.message, "There is no price.");
}

/// The lines of `lines` priced on the market `eu` in `currency`, at the fixture's now.
async fn price_on_eu(
    app: &TestApp,
    currency: &str,
    lines: &[(laravel::str::Uuid, i64)],
) -> Result<Vec<PricedLine>, oxleaf::Error> {
    let settings = app.resolve::<CommerceSettings>();
    let market = settings.market("eu").expect("the market eu").clone();
    let lines: Vec<LineInput> = lines
        .iter()
        .map(|&(variant, quantity)| LineInput {
            variant: VariantId(variant),
            quantity: Quantity::new(quantity).expect("a quantity"),
        })
        .collect();
    let currency = self::currency(currency);
    app.scope(async || {
        price_lines(
            &settings,
            &market,
            currency,
            &lines,
            at(fixture::STOREFRONT_NOW),
            &ListScope::All,
        )
        .await
    })
    .await
}

#[laravel::test]
async fn each_line_is_priced_for_an_anonymous_customer_with_its_variant_s_measures() {
    let app = fixture::taxes().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let line = |quantity: i64, amount: i64| PricedLine {
        variant: VariantId(red),
        quantity: Quantity::new(quantity).expect("a quantity"),
        amount,
        includes_tax: true,
        tax_category: "standard".to_owned(),
        weight_g: Some(450),
    };

    let in_eur = price_on_eu(&app, "EUR", &[(red, 1), (red, 10)])
        .await
        .expect("priced in EUR");
    let in_usd = price_on_eu(&app, "USD", &[(red, 5)])
        .await
        .expect("priced in USD");
    let none = price_on_eu(&app, "EUR", &[]).await.expect("no lines");

    assert_eq!(in_eur, vec![line(1, 1995), line(10, 17_500)]);
    assert_eq!(in_usd, vec![line(5, 10_995)]);
    assert_eq!(none, Vec::new());
}

#[laravel::test]
async fn a_line_fails_on_its_variant_its_price_or_an_amount_too_large() {
    let app = fixture::taxes().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    let unknown = laravel::str::Uuid::nil();
    let not_found = |error: oxleaf::Error| {
        assert_eq!(error.kind, ErrorKind::NotFound, "{error:?}");
        error.to_json()["error"]["resource"].clone()
    };

    let no_variant = price_on_eu(&app, "EUR", &[(blue, 1), (unknown, 1)])
        .await
        .expect_err("no such variant");
    let no_price = price_on_eu(&app, "EUR", &[(red, 1), (blue, 1)])
        .await
        .expect_err("HO-BLUE has no price");
    let too_large = price_on_eu(&app, "EUR", &[(red, 1), (red, i64::MAX)])
        .await
        .expect_err("the amount leaves i64");

    // Every variant is read before any line is priced.
    assert_eq!(not_found(no_variant), json!("variant"));
    assert_eq!(not_found(no_price), json!("price"));
    assert_eq!(too_large.kind, ErrorKind::InvalidInput, "{too_large:?}");
    let issue = &too_large.to_json()["error"]["issues"][0];
    assert_eq!(
        json!([issue["pointer"], issue["code"]]),
        json!(["/lines/1/quantity", "range"])
    );
}

/// Each snapshot's handle and name, in their order.
fn snapshot_names(snapshots: &[ShippingMethodSnapshot]) -> Vec<(&str, &str)> {
    snapshots
        .iter()
        .map(|method| (method.handle.as_str(), method.name.as_str()))
        .collect()
}

#[laravel::test]
async fn a_market_s_methods_load_as_snapshots_named_for_the_locale() {
    let app = fixture::shipping().await;
    app.as_user("ada")
        .dispatch_json(
            "commerce_shipping_method_create",
            json!({
                "handle": "collect",
                "market": "eu",
                "names": { "nl": "Ophalen", "en": "Collect" },
                "position": 4,
                "prices_include_tax": false,
                "rates": { "EUR": [{ "min_weight_g": 0, "amount": 100 }] },
            }),
        )
        .await
        .expect("ada creates collect");

    let (dutch, german, uk) = app
        .scope(async || {
            (
                load_snapshots("eu", Some("nl"))
                    .await
                    .expect("the eu methods"),
                load_snapshots("eu", Some("de"))
                    .await
                    .expect("the eu methods"),
                load_snapshots("uk", Some("en")).await.expect("no methods"),
            )
        })
        .await;

    assert_eq!(
        snapshot_names(&dutch),
        [
            ("postnl", "PostNL"),
            ("pickup", "Afhalen in de winkel"),
            ("dhl-eu", "DHL Europe"),
            ("world", "Worldwide"),
            ("collect", "Ophalen"),
        ]
    );
    // Without a text for the locale, the first one stored.
    assert_eq!(
        snapshot_names(&german),
        [
            ("postnl", "PostNL"),
            ("pickup", "Pick up in store"),
            ("dhl-eu", "DHL Europe"),
            ("world", "Worldwide"),
            ("collect", "Ophalen"),
        ]
    );
    assert_eq!(uk, []);
    let postnl = &dutch[0];
    assert_eq!(
        postnl,
        &ShippingMethodSnapshot {
            handle: "postnl".to_owned(),
            market: MarketHandle::new("eu"),
            name: "PostNL".to_owned(),
            carrier: Some("PostNL".to_owned()),
            status: ShippingMethodStatus::Active,
            position: 0,
            prices_include_tax: true,
            max_weight_g: Some(10000),
            countries: vec!["NL".parse().expect("a country")],
            rates: [
                (
                    currency("EUR"),
                    vec![
                        WeightTier {
                            min_weight_g: 0,
                            amount: 495
                        },
                        WeightTier {
                            min_weight_g: 2000,
                            amount: 695
                        },
                    ],
                ),
                (
                    currency("USD"),
                    vec![WeightTier {
                        min_weight_g: 0,
                        amount: 595
                    }]
                ),
            ]
            .into(),
            free_from: [(currency("EUR"), 10000)].into(),
        }
    );
    assert_eq!(dutch[3].status, ShippingMethodStatus::Inactive);
    assert_eq!(
        (dutch[3].carrier.as_deref(), dutch[3].max_weight_g),
        (None, None)
    );
}
