//! The authorization ACs of spec `catalog.md` 10 on the `commerce_access` fixture (spec 15), run
//! through core's registries as every transport runs them.

use oxleaf::action::Principal;
use oxleaf::auth::{Capability, CreateToken, Role};
use oxleaf::id::UserId;
use oxleaf::testing::{SeedUser, TestApp};
use oxleaf::{Error, ErrorKind, Oxleaf};
use serde_json::{Value, json};

use super::fixture;
use crate::capabilities;

/// The `permission` and `site` of a `PermissionDenied`.
fn denial(error: &Error) -> (Value, Value) {
    assert_eq!(error.kind, ErrorKind::PermissionDenied, "{error:?}");
    let json = error.to_json();
    (
        json["error"]["permission"].clone(),
        json["error"]["site"].clone(),
    )
}

#[laravel::test]
async fn ac_cauth_03_a_shop_manager_of_one_site_sees_only_its_price_lists() {
    let (app, [.., uk_retail]) = fixture::commerce_access().await;
    let sam = app.as_user("sam");

    let page = sam
        .read_json("commerce_price_list_list", json!({}))
        .await
        .expect("sam lists the price lists");
    let get = sam
        .read_json(
            "commerce_price_list_get",
            json!({ "price_list": uk_retail.id }),
        )
        .await
        .expect_err("uk-retail is for brand-b-en only");

    let handles: Vec<&Value> = page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|list| &list["handle"])
        .collect();
    assert_eq!(
        handles,
        [&json!("acme"), &json!("dealers"), &json!("retail")]
    );
    assert_eq!(page["total"], 3);
    assert_eq!(denial(&get).0, "commerce.prices.view");
}

#[laravel::test]
async fn ac_cauth_04_updating_a_list_needs_prices_manage_on_every_site_of_its_markets() {
    let (app, [retail, ..]) = fixture::commerce_access().await;
    let v = retail.version.get();
    let input = json!({ "price_list": retail.id, "base_version": v, "priority": 5 });

    let sam = app
        .as_user("sam")
        .dispatch_json("commerce_price_list_update", input.clone())
        .await
        .expect_err("sam does not manage demo-nl");
    let max = app
        .as_user("max")
        .dispatch_json("commerce_price_list_update", input)
        .await
        .expect("max manages demo-en and demo-nl");

    assert_eq!(
        denial(&sam),
        (json!("commerce.prices.manage"), json!("demo-nl"))
    );
    assert_eq!(max["version"], v + 1);
}

#[laravel::test]
async fn ac_cauth_05_a_list_cannot_be_moved_onto_a_site_the_principal_does_not_manage() {
    let (app, [retail, ..]) = fixture::commerce_access().await;
    let v = retail.version.get();

    let moved = app
        .as_user("max")
        .dispatch_json(
            "commerce_price_list_update",
            json!({ "price_list": retail.id, "base_version": v, "markets": ["eu", "uk"] }),
        )
        .await
        .expect_err("max does not manage brand-b-en");
    let stored = app
        .as_user("ada")
        .read_json(
            "commerce_price_list_get",
            json!({ "price_list": retail.id }),
        )
        .await
        .expect("ada reads retail");

    assert_eq!(
        denial(&moved),
        (json!("commerce.prices.manage"), json!("brand-b-en"))
    );
    assert_eq!(stored["markets"], json!(["eu"]));
    assert_eq!(stored["version"], json!(v));
}

/// The input of `CreateVariant` of `HO-GREEN` on the hoodie, with the value `green` of
/// [`fixture::green`].
fn ho_green(app: &TestApp) -> Value {
    json!({
        "leaf": app.id("product.hoodie"),
        "sku": "HO-GREEN",
        "option_values": { "colour": "green" },
    })
}

/// The `commerce_access` fixture with the value `green` on the hoodie's colour.
async fn access_with_green() -> TestApp {
    let (app, _) = fixture::commerce_access().await;
    fixture::green(&app).await;
    app
}

/// How many variants have a SKU that starts with `sku`, as `ada` lists them.
async fn variants_named(app: &TestApp, sku: &str) -> Value {
    app.as_user("ada")
        .read_json("commerce_variant_list", json!({ "q": sku }))
        .await
        .expect("ada lists the variants")["total"]
        .clone()
}

#[laravel::test]
async fn ac_cauth_01_an_editor_neither_writes_nor_reads_the_catalog() {
    let app = access_with_green().await;
    let eddie = app.as_user("eddie");

    let create = eddie
        .dispatch_json("commerce_variant_create", ho_green(&app))
        .await
        .expect_err("eddie does not manage the catalog");
    let list = eddie
        .read_json("commerce_variant_list", json!({}))
        .await
        .expect_err("eddie does not view the catalog");
    let missing = variants_named(&app, "HO-GREEN").await;
    let ada = app.as_user("ada");
    let created = ada
        .dispatch_json("commerce_variant_create", ho_green(&app))
        .await;
    let listed = ada.read_json("commerce_variant_list", json!({})).await;

    assert_eq!(
        [denial(&create).0, denial(&list).0],
        ["commerce.catalog.manage", "commerce.catalog.view"]
    );
    assert_eq!(missing, 0);
    assert_eq!(created.expect("ada creates HO-GREEN")["sku"], "HO-GREEN");
    assert_eq!(listed.expect("ada lists the variants")["total"], 3);
}

#[laravel::test]
async fn ac_cauth_02_the_catalog_and_customer_capabilities_are_install_wide() {
    let app = access_with_green().await;
    let sam = app.as_user("sam");

    let variant = sam
        .dispatch_json("commerce_variant_create", ho_green(&app))
        .await
        .expect("sam creates HO-GREEN");
    let group = sam
        .dispatch_json(
            "commerce_customer_group_create",
            json!({ "handle": "wholesale", "name": "Wholesale" }),
        )
        .await
        .expect("sam creates wholesale");

    assert_eq!(
        [&variant["sku"], &group["handle"]],
        [&json!("HO-GREEN"), &json!("wholesale")]
    );
}

#[laravel::test]
async fn ac_cauth_06_a_price_viewer_reads_the_rates_but_cannot_set_one() {
    let (app, _) = fixture::commerce_access().await;
    let vera = app.as_user("vera");

    let page = vera
        .read_json("commerce_exchange_rate_list", json!({}))
        .await
        .expect("vera views prices on demo-en");
    let set = vera
        .dispatch_json(
            "commerce_exchange_rate_set",
            json!({ "base": "EUR", "quote": "USD", "rate": "1.10" }),
        )
        .await
        .expect_err("vera does not manage the rates");
    let eddie = app
        .as_user("eddie")
        .read_json("commerce_exchange_rate_list", json!({}))
        .await
        .expect_err("eddie holds neither capability");

    assert!(page["items"].is_array(), "{page}");
    assert_eq!(denial(&set), (json!("commerce.rates.manage"), Value::Null));
    assert_eq!(denial(&eddie).0, "commerce.prices.view");
}

#[laravel::test]
async fn ac_cauth_07_a_view_token_cannot_write_the_catalog_and_an_edit_token_can() {
    let app = access_with_green().await;
    let ada = UserId::from_uuid(app.id("user.ada")).expect("a user id");
    let token = async |name: &str, scopes: Value| {
        app.as_user("ada")
            .dispatch(CreateToken {
                name: name.to_owned(),
                expires_in_days: None,
                scopes: serde_json::from_value(scopes).expect("scopes"),
            })
            .await
            .expect("ada creates the token")
            .token
    };
    let reader = token("Shop reader", json!({ "demo-en": ["view"] })).await;
    let writer = token("Shop writer", json!({ "demo-en": ["view", "edit"] })).await;

    let refused = app
        .as_principal(Principal::mcp(reader, ada))
        .dispatch_json("commerce_variant_create", ho_green(&app))
        .await
        .expect_err("a view token does not carry commerce.catalog.manage");
    let groups = app
        .as_principal(Principal::mcp(reader, ada))
        .read_json("commerce_customer_group_list", json!({}))
        .await
        .expect("a view token carries commerce.customers.view");
    app.as_principal(Principal::mcp(writer, ada))
        .dispatch_json("commerce_variant_create", ho_green(&app))
        .await
        .expect("an edit token carries commerce.catalog.manage");
    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");

    assert_eq!(denial(&refused).0, "commerce.catalog.manage");
    assert_eq!(groups["total"], 1);
    let newest = &audit["items"][0];
    assert_eq!(
        [
            &newest["action"],
            &newest["actor"]["kind"],
            &newest["source"]
        ],
        [&json!("CreateVariant"), &json!("token"), &json!("mcp")]
    );
}

/// The moment of spec 9's ACs, after the ECB rates were observed.
const AT: &str = "2026-12-15T12:00:00Z";

/// A uuid no record has.
const UNKNOWN: &str = "0b7c0000-0000-4000-8000-0000000000ff";

#[laravel::test]
async fn the_catalog_and_customer_reads_need_their_view_capabilities() {
    let (app, _) = fixture::commerce_access().await;
    let reads = [
        ("commerce_option_list", json!({ "leaf": UNKNOWN })),
        ("commerce_variant_list", json!({})),
        ("commerce_variant_get", json!({ "variant": UNKNOWN })),
        ("commerce_customer_group_list", json!({})),
        (
            "commerce_customer_group_get",
            json!({ "customer_group": UNKNOWN }),
        ),
        ("commerce_company_list", json!({})),
        ("commerce_company_get", json!({ "company": UNKNOWN })),
    ];

    let mut denials = Vec::new();
    for (read, input) in reads {
        let error = app
            .as_user("eddie")
            .read_json(read, input)
            .await
            .expect_err("eddie holds no commerce capability");
        denials.push(denial(&error));
    }

    let catalog = (json!("commerce.catalog.view"), Value::Null);
    let customers = (json!("commerce.customers.view"), Value::Null);
    assert_eq!(
        denials,
        [
            catalog.clone(),
            catalog.clone(),
            catalog,
            customers.clone(),
            customers.clone(),
            customers.clone(),
            customers,
        ]
    );
}

#[laravel::test]
async fn the_catalog_and_customer_lists_are_read_with_their_view_capabilities() {
    let (app, _) = fixture::commerce_access().await;
    let sam = app.as_user("sam");

    let variants = sam
        .read_json("commerce_variant_list", json!({}))
        .await
        .expect("sam views the catalog");
    let groups = sam
        .read_json("commerce_customer_group_list", json!({}))
        .await
        .expect("sam views the customers");

    assert_eq!(variants["total"], 2);
    assert_eq!(groups["total"], 1);
}

#[laravel::test]
async fn any_principal_lists_the_markets() {
    let (app, _) = fixture::commerce_access().await;

    let markets = app
        .as_user("eddie")
        .read_json("commerce_market_list", json!({}))
        .await
        .expect("the markets need no capability");

    assert_eq!(
        json!([markets["items"][0]["id"], markets["items"][1]["id"]]),
        json!(["eu", "uk"])
    );
}

#[laravel::test]
async fn the_prices_of_a_list_need_prices_view_on_one_of_its_sites() {
    let (app, [retail, .., uk_retail]) = fixture::commerce_access().await;
    let sam = app.as_user("sam");

    let prices = sam
        .read_json(
            "commerce_price_list_prices",
            json!({ "price_list": retail.id }),
        )
        .await
        .expect("retail is for demo-en and demo-nl");
    let error = sam
        .read_json(
            "commerce_price_list_prices",
            json!({ "price_list": uk_retail.id }),
        )
        .await
        .expect_err("uk-retail is for brand-b-en only");
    let got = sam
        .read_json(
            "commerce_price_list_get",
            json!({ "price_list": retail.id }),
        )
        .await
        .expect("sam views retail");

    assert_eq!(prices["total"], 2);
    assert_eq!(denial(&error), (json!("commerce.prices.view"), Value::Null));
    assert_eq!(got["handle"], "retail");
}

#[laravel::test]
async fn an_unknown_price_list_is_not_found_before_it_is_authorized() {
    let (app, _) = fixture::commerce_access().await;

    let error = app
        .as_user("eddie")
        .read_json("commerce_price_list_get", json!({ "price_list": UNKNOWN }))
        .await
        .expect_err("no such list");

    assert_eq!(error.kind, ErrorKind::NotFound, "{error:?}");
}

#[laravel::test]
async fn resolving_a_price_needs_prices_view_on_a_site_of_the_market() {
    let (app, _) = fixture::commerce_access().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let at = "2026-12-15T12:00:00Z";

    let in_eu = app
        .as_user("vera")
        .read_json(
            "commerce_price_resolve",
            json!({ "variant": red, "currency": "EUR", "site": "demo-en", "at": at }),
        )
        .await
        .expect("vera views prices on demo-en");
    let in_uk = app
        .as_user("vera")
        .read_json(
            "commerce_price_resolve",
            json!({ "variant": red, "currency": "GBP", "market": "uk", "at": at }),
        )
        .await
        .expect_err("uk is brand-b-en only");

    assert_eq!(in_eu["unit_price"]["amount"], 1995);
    assert_eq!(denial(&in_uk), (json!("commerce.prices.view"), Value::Null));
}

#[laravel::test]
async fn a_resolved_price_is_at_the_reads_now_by_default() {
    let (app, _) = fixture::commerce_access().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let companies = app
        .as_user("ada")
        .read_json("commerce_company_list", json!({}))
        .await
        .expect("the companies");
    app.clock()
        .set("2026-12-15T12:00:00Z".parse().expect("a time"));

    let resolved = app
        .as_user("ada")
        .read_json(
            "commerce_price_resolve",
            json!({
                "variant": red,
                "currency": "EUR",
                "market": "eu",
                "company": companies["items"][0]["id"],
            }),
        )
        .await
        .expect("acme's price");

    assert_eq!(resolved["unit_price"]["amount"], 1100);
}

#[laravel::test]
async fn exchange_rates_are_read_with_prices_view_on_any_site() {
    let (app, _) = fixture::commerce_access().await;

    let page = app
        .as_user("vera")
        .read_json("commerce_exchange_rate_list", json!({ "at": AT }))
        .await
        .expect("vera views prices on demo-en");
    let error = app
        .as_user("eddie")
        .read_json("commerce_exchange_rate_list", json!({}))
        .await
        .expect_err("eddie holds neither capability");

    assert_eq!(page["total"], 2);
    assert_eq!(denial(&error), (json!("commerce.prices.view"), Value::Null));
}

#[laravel::test]
async fn exchange_rates_are_read_with_rates_manage_alone() {
    let app = fixture::builder(fixture::configure)
        .configure(|ox: &mut Oxleaf| {
            fixture::registration(ox);
            ox.role(
                Role::new("rate-keeper")
                    .label("en", "Rate keeper")
                    .label("nl", "Koersbeheerder")
                    .capabilities([Capability::from(capabilities::RATES_MANAGE)]),
            );
        })
        .user(SeedUser {
            name: "Rita Rates",
            email: "rita@oxleaf.test",
            admin_language: "en",
            assignments: vec![("rate-keeper", "demo-en", None)],
        })
        .build()
        .await;
    fixture::ecb_rates(&app).await;

    let page = app
        .as_user("rita")
        .read_json("commerce_exchange_rate_list", json!({ "at": AT }))
        .await
        .expect("rita manages the rates");

    assert_eq!(page["total"], 2);
}

#[laravel::test]
async fn an_agent_token_runs_the_reads() {
    let (app, _) = fixture::commerce_access().await;
    let ada = UserId::from_uuid(app.id("user.ada")).expect("a user id");
    let reader = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Shop reader".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({ "demo-en": ["view"] })).expect("scopes"),
        })
        .await
        .expect("ada creates the reader");

    let groups = app
        .as_principal(Principal::mcp(reader.token, ada))
        .read_json("commerce_customer_group_list", json!({}))
        .await
        .expect("a view token carries commerce.customers.view");

    assert_eq!(groups["total"], 1);
}

/// The input of `CreatePriceList` of a default EUR list `outlet` on `markets`.
fn outlet(markets: &[&str]) -> Value {
    json!({
        "handle": "outlet",
        "name": "Outlet",
        "kind": "default",
        "base_currency": "EUR",
        "prices_include_tax": true,
        "markets": markets,
    })
}

#[laravel::test]
async fn creating_a_list_needs_prices_manage_on_every_site_of_its_markets() {
    let (app, _) = fixture::commerce_access().await;

    let sam = app
        .as_user("sam")
        .dispatch_json("commerce_price_list_create", outlet(&["eu"]))
        .await
        .expect_err("sam does not manage demo-nl");
    let max = app
        .as_user("max")
        .dispatch_json("commerce_price_list_create", outlet(&["eu"]))
        .await
        .expect("max manages demo-en and demo-nl");

    assert_eq!(
        denial(&sam),
        (json!("commerce.prices.manage"), json!("demo-nl"))
    );
    assert_eq!(max["markets"], json!(["eu"]));
}

#[laravel::test]
async fn a_list_without_a_configured_site_needs_prices_manage_on_some_site() {
    let (app, _) = fixture::commerce_access().await;

    let eddie = app
        .as_user("eddie")
        .dispatch_json("commerce_price_list_create", outlet(&["mars"]))
        .await
        .expect_err("eddie manages prices nowhere");
    let sam = app
        .as_user("sam")
        .dispatch_json("commerce_price_list_create", outlet(&[]))
        .await
        .expect_err("a list needs a market");

    assert_eq!(
        denial(&eddie),
        (json!("commerce.prices.manage"), Value::Null)
    );
    assert_eq!(sam.kind, ErrorKind::ValidationFailed, "{sam:?}");
}

#[laravel::test]
async fn deleting_a_list_or_setting_its_prices_needs_prices_manage_on_every_site() {
    let (app, [retail, ..]) = fixture::commerce_access().await;
    let red = super::fixture::variant_id(&app, "HO-RED").await;
    let sam = app.as_user("sam");
    let max = app.as_user("max");
    let delete = json!({ "price_list": retail.id, "base_version": retail.version });
    let set = json!({
        "price_list": retail.id,
        "prices": [{ "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 2095 }],
    });

    let refused = [
        sam.dispatch_json("commerce_prices_set", set.clone())
            .await
            .expect_err("sam does not manage demo-nl"),
        sam.dispatch_json("commerce_price_list_delete", delete.clone())
            .await
            .expect_err("sam does not manage demo-nl"),
    ];
    let set = max
        .dispatch_json("commerce_prices_set", set)
        .await
        .expect("max sets retail's prices");
    let deleted = max
        .dispatch_json("commerce_price_list_delete", delete)
        .await
        .expect("max deletes retail");

    for error in &refused {
        assert_eq!(
            denial(error),
            (json!("commerce.prices.manage"), json!("demo-nl"))
        );
    }
    assert_eq!(set["set"], 1);
    assert_eq!(deleted["handle"], "retail");
}

#[laravel::test]
async fn a_write_to_an_unknown_list_is_not_found_before_it_is_authorized() {
    let (app, _) = fixture::commerce_access().await;
    let eddie = app.as_user("eddie");
    let unknown = laravel::str::Uuid::nil();

    let errors = [
        eddie
            .dispatch_json(
                "commerce_price_list_update",
                json!({ "price_list": unknown, "base_version": 1, "priority": 5 }),
            )
            .await,
        eddie
            .dispatch_json(
                "commerce_price_list_delete",
                json!({ "price_list": unknown, "base_version": 1 }),
            )
            .await,
        eddie
            .dispatch_json(
                "commerce_prices_set",
                json!({ "price_list": unknown, "prices": [] }),
            )
            .await,
    ];

    let kinds: Vec<ErrorKind> = errors
        .into_iter()
        .map(|result| result.expect_err("no such list").kind)
        .collect();
    assert_eq!(kinds, [ErrorKind::NotFound; 3]);
}

#[laravel::test]
async fn ac_cauth_08_a_principal_who_views_prices_nowhere_is_refused_the_list_read() {
    let (app, _) = fixture::commerce_access().await;

    let error = app
        .as_user("eddie")
        .read_json("commerce_price_list_list", json!({}))
        .await
        .expect_err("eddie views prices on no site");

    assert_eq!(denial(&error).0, "commerce.prices.view");
}

/// Moves `uk-retail` onto the market `gone`, which the configuration does not have, and adds
/// `gone` to `retail`'s markets: the state after a site removed a market from its configuration.
pub(super) async fn on_a_removed_market(app: &TestApp, retail: &Value, uk_retail: &Value) {
    let (retail, uk_retail) = (id_of(retail), id_of(uk_retail));
    app.scope(async || -> laravel::Result<()> {
        laravel::db::table("commerce_price_list_markets")
            .filter(
                laravel::db::col("price_list_id").eq(uk_retail)
                    & laravel::db::col("market").eq("uk"),
            )
            .update(laravel::db::values! { market: "gone" })
            .await?;
        laravel::db::table("commerce_price_list_markets")
            .insert(laravel::db::values! { price_list_id: retail, market: "gone" })
            .await?;
        Ok(())
    })
    .await
    .expect("the markets are moved");
}

/// The uuid of a list's JSON view.
fn id_of(list: &Value) -> laravel::str::Uuid {
    list["id"].as_str().expect("an id").parse().expect("a uuid")
}

/// The handles of `commerce_price_list_list` for `user`.
async fn list_handles(app: &TestApp, user: &str) -> Vec<String> {
    let page = app
        .as_user(user)
        .read_json("commerce_price_list_list", json!({}))
        .await
        .expect("the lists");
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|list| list["handle"].as_str().expect("a handle").to_owned())
        .collect()
}

#[laravel::test]
async fn ac_cauth_09_a_list_on_a_removed_market_is_for_the_administrator_only() {
    let (app, [retail, .., uk_retail]) = fixture::commerce_access().await;
    let (retail, uk_retail) = (json!(retail), json!(uk_retail));
    on_a_removed_market(&app, &retail, &uk_retail).await;
    let v = retail["version"].clone();
    let update = json!({ "price_list": retail["id"], "base_version": v.clone(), "priority": 5 });

    let sam_get = app
        .as_user("sam")
        .read_json(
            "commerce_price_list_get",
            json!({ "price_list": retail["id"] }),
        )
        .await
        .expect_err("retail is on a removed market");
    let max_update = app
        .as_user("max")
        .dispatch_json("commerce_price_list_update", update)
        .await
        .expect_err("max does not manage every site");
    let sam_lists = list_handles(&app, "sam").await;
    let ada_lists = list_handles(&app, "ada").await;
    // The administrator repairs the list by giving it configured markets only.
    let ada_update = app
        .as_user("ada")
        .dispatch_json(
            "commerce_price_list_update",
            json!({ "price_list": retail["id"], "base_version": v, "markets": ["eu"] }),
        )
        .await;

    assert_eq!(sam_lists, ["acme", "dealers"]);
    assert_eq!(ada_lists, ["acme", "dealers", "retail", "uk-retail"]);
    assert_eq!(denial(&sam_get).0, "commerce.prices.view");
    assert_eq!(
        denial(&max_update),
        (json!("commerce.prices.manage"), json!("brand-b-en"))
    );
    ada_update.expect("ada updates retail");
}

/// The handles of the skipped lists of `commerce_price_resolve` for `HO-RED` in EUR in `eu`, as
/// `user`.
async fn skipped_handles(app: &TestApp, user: &str) -> Vec<String> {
    let red = fixture::variant_id(app, "HO-RED").await;
    let price = app
        .as_user(user)
        .read_json(
            "commerce_price_resolve",
            json!({ "variant": red, "currency": "EUR", "market": "eu", "at": "2026-12-15T12:00:00Z" }),
        )
        .await
        .expect("a price");
    price["skipped"]
        .as_array()
        .expect("skipped")
        .iter()
        .map(|list| list["handle"].as_str().expect("a handle").to_owned())
        .collect()
}

#[laravel::test]
async fn ac_cauth_10_a_price_s_explanation_names_only_lists_the_caller_may_view() {
    let (app, _) = fixture::commerce_access().await;

    assert!(
        skipped_handles(&app, "ada")
            .await
            .contains(&"uk-retail".to_owned())
    );
    assert!(
        !skipped_handles(&app, "sam")
            .await
            .contains(&"uk-retail".to_owned())
    );
}
