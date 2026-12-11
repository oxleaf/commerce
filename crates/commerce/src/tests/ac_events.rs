//! The event ACs of spec `catalog.md` 11: each action emits its one event after the commit,
//! received by a listener on every commerce event.

use laravel::str::Uuid;
use oxleaf::action::Action;
use oxleaf::testing::TestApp;
use oxleaf::testing::seed::By;
use oxleaf::{Error, ErrorKind};
use serde_json::{Value, json};

use super::fixture::{self, Received};
use crate::catalog::options::{CreateOption, DeleteOption, UpdateOption};
use crate::catalog::variants::{
    ArchiveVariant, CreateVariant, ReorderVariants, UnarchiveVariant, UpdateVariant,
};
use crate::customers::companies::{CreateCompany, DeleteCompany, UpdateCompany};
use crate::customers::groups::{CreateCustomerGroup, DeleteCustomerGroup, UpdateCustomerGroup};
use crate::prices::PriceListView;
use crate::prices::lists::{CreatePriceList, DeletePriceList, UpdatePriceList};
use crate::rates::actions::{ClearExchangeRate, SetExchangeRate};
use crate::rates::import::ImportExchangeRates;

/// The `catalog` fixture with the hoodie and its variants, the value `green` on its colour, and a
/// listener on every commerce event.
async fn catalog_with_listener() -> (TestApp, Received) {
    let (builder, received) = fixture::listen(fixture::builder(fixture::configure));
    let app = builder.build().await;
    fixture::hoodie_with_variants(&app).await;
    fixture::green(&app).await;
    (app, received)
}

/// Dispatches the action `wire_name` as `ada`.
async fn as_ada(app: &TestApp, wire_name: &str, input: Value) -> Result<Value, Error> {
    app.as_user("ada").dispatch_json(wire_name, input).await
}

#[laravel::test]
async fn ac_cevt_01_the_variant_writes_emit_their_events_in_order() {
    let (app, received) = catalog_with_listener().await;
    let hoodie = app.id("product.hoodie");

    let created = as_ada(
        &app,
        "commerce_variant_create",
        json!({ "leaf": hoodie, "sku": "HO-GREEN", "option_values": { "colour": "green" } }),
    )
    .await
    .expect("HO-GREEN is created");
    let variant = &created["id"];
    let updated = as_ada(
        &app,
        "commerce_variant_update",
        json!({ "variant": variant, "base_version": created["version"], "weight_g": 500 }),
    )
    .await
    .expect("HO-GREEN is updated");
    as_ada(
        &app,
        "commerce_variant_archive",
        json!({ "variant": variant, "base_version": updated["version"] }),
    )
    .await
    .expect("HO-GREEN is archived");

    let ada = json!({ "kind": "user", "user": app.id("user.ada") });
    let received = received.all();
    let names: Vec<&str> = received.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            CreateVariant::META.event,
            UpdateVariant::META.event,
            ArchiveVariant::META.event,
        ],
        "each action's META names the event it emits"
    );
    let events: Vec<Value> = received
        .into_iter()
        .map(|(_, event)| {
            json!([
                event["event"],
                event["action"],
                event["actor"],
                event["source"],
                event["variant"],
                event["leaf"],
            ])
        })
        .collect();
    assert_eq!(
        events,
        [
            json!([
                "VariantCreated",
                "CreateVariant",
                ada,
                "admin",
                variant,
                hoodie
            ]),
            json!([
                "VariantUpdated",
                "UpdateVariant",
                ada,
                "admin",
                variant,
                hoodie
            ]),
            json!([
                "VariantArchived",
                "ArchiveVariant",
                ada,
                "admin",
                variant,
                hoodie
            ]),
        ]
    );
}

#[laravel::test]
async fn ac_cevt_03_a_refused_or_unchanged_write_emits_nothing() {
    let (app, received) = catalog_with_listener().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let stored = app
        .as_user("ada")
        .read_json("commerce_variant_get", json!({ "variant": red }))
        .await
        .expect("HO-RED");

    let taken = as_ada(
        &app,
        "commerce_variant_create",
        json!({
            "leaf": app.id("product.hoodie"),
            "sku": "HO-RED",
            "option_values": { "colour": "green" },
        }),
    )
    .await
    .expect_err("HO-RED is taken");
    let update = as_ada(
        &app,
        "commerce_variant_update",
        json!({
            "variant": red,
            "base_version": stored["version"],
            "sku": "HO-RED",
            "weight_g": stored["weight_g"],
        }),
    )
    .await
    .expect("the update changes nothing");
    let import = as_ada(
        &app,
        "commerce_exchange_rates_import",
        json!({ "rates": [] }),
    )
    .await
    .expect("the import changes nothing");

    assert_eq!(taken.kind, ErrorKind::ValidationFailed, "{taken:?}");
    assert_eq!(update["version"], stored["version"]);
    assert_eq!(import["count"], 0);
    assert_eq!(received.all(), []);
}

/// The members of `event` besides its meta and time: its name, its action and its payload.
fn without_meta(event: &Value) -> Value {
    let mut event = event.clone();
    let map = event.as_object_mut().expect("an object");
    for member in ["actor", "source", "at"] {
        map.remove(member);
    }
    event
}

/// Dispatches the action `wire_name` as `ada`, which must succeed.
async fn ok(app: &TestApp, wire_name: &str, input: Value) -> Value {
    as_ada(app, wire_name, input)
        .await
        .unwrap_or_else(|error| panic!("{wire_name}: {error:?}"))
}

/// Writes and deletes the option `size` of `cap`, reorders the hoodie's variants to `blue`, `red`
/// and archives and unarchives `blue`, all as `ada`. Returns the option's id.
async fn catalog_writes(app: &TestApp, cap: Uuid, hoodie: Uuid, [red, blue]: [Uuid; 2]) -> Value {
    let size = ok(
        app,
        "commerce_option_create",
        json!({ "leaf": cap, "handle": "size", "label": "Size", "values": [{ "handle": "m", "label": "M" }] }),
    )
    .await;
    let size = ok(
        app,
        "commerce_option_update",
        json!({ "option": size["id"], "base_version": size["version"], "label": "Cap size" }),
    )
    .await;
    ok(
        app,
        "commerce_option_delete",
        json!({ "option": size["id"], "base_version": size["version"] }),
    )
    .await;
    ok(
        app,
        "commerce_variants_reorder",
        json!({ "leaf": hoodie, "variants": [blue, red] }),
    )
    .await;
    let archived = ok(
        app,
        "commerce_variant_archive",
        json!({ "variant": blue, "base_version": 2 }),
    )
    .await;
    ok(
        app,
        "commerce_variant_unarchive",
        json!({ "variant": blue, "base_version": archived["version"] }),
    )
    .await;
    size["id"].clone()
}

/// Creates, updates and deletes the group `wholesale` and the company Beta as `ada`. Returns their
/// ids.
async fn customer_writes(app: &TestApp) -> (Value, Value) {
    let group = ok(
        app,
        "commerce_customer_group_create",
        json!({ "handle": "wholesale", "name": "Wholesale" }),
    )
    .await;
    let group = ok(
        app,
        "commerce_customer_group_update",
        json!({ "customer_group": group["id"], "base_version": 1, "name": "Wholesalers" }),
    )
    .await;
    ok(
        app,
        "commerce_customer_group_delete",
        json!({ "customer_group": group["id"], "base_version": group["version"] }),
    )
    .await;
    let company = ok(app, "commerce_company_create", json!({ "name": "Beta" })).await;
    let company = ok(
        app,
        "commerce_company_update",
        json!({ "company": company["id"], "base_version": 1, "name": "Beta BV" }),
    )
    .await;
    ok(
        app,
        "commerce_company_delete",
        json!({ "company": company["id"], "base_version": company["version"] }),
    )
    .await;
    (group["id"].clone(), company["id"].clone())
}

/// Sets and clears EUR→USD, and imports one ECB rate, as `ada`.
async fn rate_writes(app: &TestApp) {
    ok(
        app,
        "commerce_exchange_rate_set",
        json!({ "base": "EUR", "quote": "USD", "rate": "1.10" }),
    )
    .await;
    ok(
        app,
        "commerce_exchange_rate_clear",
        json!({ "base": "EUR", "quote": "USD" }),
    )
    .await;
    ok(
        app,
        "commerce_exchange_rates_import",
        json!({ "rates": [{ "quote": "USD", "rate": "1.0832", "observed_at": "2026-12-08T00:00:00Z" }] }),
    )
    .await;
}

#[laravel::test]
async fn every_install_wide_action_emits_its_event_with_the_identifiers_of_what_changed() {
    let (app, received) = catalog_with_listener().await;
    app.seed()
        .leaf(
            "product.cap",
            "product",
            None,
            "demo-en",
            "cap",
            json!({ "title": "Cap" }),
            By::User("user.ada"),
        )
        .await;
    let (cap, hoodie) = (app.id("product.cap"), app.id("product.hoodie"));
    let (red, blue) = (
        fixture::variant_id(&app, "HO-RED").await,
        fixture::variant_id(&app, "HO-BLUE").await,
    );

    let size = catalog_writes(&app, cap, hoodie, [red, blue]).await;
    let (group, company) = customer_writes(&app).await;
    rate_writes(&app).await;

    let received = received.all();
    let names: Vec<&str> = received.iter().map(|(name, _)| name.as_str()).collect();
    let events: Vec<Value> = received
        .iter()
        .map(|(_, event)| without_meta(event))
        .collect();
    assert_eq!(
        names,
        [
            CreateOption::META.event,
            UpdateOption::META.event,
            DeleteOption::META.event,
            ReorderVariants::META.event,
            ArchiveVariant::META.event,
            UnarchiveVariant::META.event,
            CreateCustomerGroup::META.event,
            UpdateCustomerGroup::META.event,
            DeleteCustomerGroup::META.event,
            CreateCompany::META.event,
            UpdateCompany::META.event,
            DeleteCompany::META.event,
            SetExchangeRate::META.event,
            ClearExchangeRate::META.event,
            ImportExchangeRates::META.event,
        ],
        "each action's META names the event it emits"
    );
    let option = |event: &str, action: &str| json!({ "event": event, "action": action, "option": size, "leaf": cap });
    let variant = |event: &str, action: &str| json!({ "event": event, "action": action, "variant": blue, "leaf": hoodie });
    let group = |event: &str, action: &str| json!({ "event": event, "action": action, "customer_group": group });
    let company =
        |event: &str, action: &str| json!({ "event": event, "action": action, "company": company });
    let pair = |event: &str, action: &str| json!({ "event": event, "action": action, "base": "EUR", "quote": "USD" });
    assert_eq!(
        events,
        [
            option("OptionCreated", "CreateOption"),
            option("OptionUpdated", "UpdateOption"),
            option("OptionDeleted", "DeleteOption"),
            json!({ "event": "VariantsReordered", "action": "ReorderVariants", "leaf": hoodie }),
            variant("VariantArchived", "ArchiveVariant"),
            variant("VariantUnarchived", "UnarchiveVariant"),
            group("CustomerGroupCreated", "CreateCustomerGroup"),
            group("CustomerGroupUpdated", "UpdateCustomerGroup"),
            group("CustomerGroupDeleted", "DeleteCustomerGroup"),
            company("CompanyCreated", "CreateCompany"),
            company("CompanyUpdated", "UpdateCompany"),
            company("CompanyDeleted", "DeleteCompany"),
            pair("ExchangeRateSet", "SetExchangeRate"),
            pair("ExchangeRateCleared", "ClearExchangeRate"),
            json!({
                "event": "ExchangeRatesImported",
                "action": "ImportExchangeRates",
                "provider": "ecb",
                "count": 1,
            }),
        ]
    );
}

/// The complete `catalog` fixture with its price lists and a listener on every commerce event.
/// The fixture's own operations run outside the dispatcher, so the listener has received nothing.
async fn complete_with_listener() -> (TestApp, Received, [PriceListView; 3]) {
    let (builder, received) = fixture::listen(fixture::builder(fixture::configure));
    let app = builder.build().await;
    let lists = fixture::complete(&app).await;
    (app, received, lists)
}

#[laravel::test]
async fn ac_cevt_02_set_prices_emits_one_event_with_the_changed_variants_and_currencies() {
    let (app, received, [retail, ..]) = complete_with_listener().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;

    ok(
        &app,
        "commerce_prices_set",
        json!({
            "price_list": retail.id,
            "prices": [
                { "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 2095 },
                { "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 1995 },
            ],
        }),
    )
    .await;

    let mut variants = [red, blue];
    variants.sort_unstable();
    let received = received.all();
    let events: Vec<Value> = received
        .iter()
        .map(|(_, event)| without_meta(event))
        .collect();
    assert_eq!(
        events,
        [json!({
            "event": "PricesSet",
            "action": "SetPrices",
            "price_list": retail.id,
            "variants": variants,
            "currencies": ["EUR"],
        })]
    );
}

#[laravel::test]
async fn set_prices_names_only_the_variants_whose_prices_changed() {
    let (app, received, [retail, ..]) = complete_with_listener().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;

    ok(
        &app,
        "commerce_prices_set",
        json!({
            "price_list": retail.id,
            "prices": [
                { "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 1995 },
                { "variant": blue, "currency": "EUR", "min_quantity": 1, "amount": 1995 },
            ],
        }),
    )
    .await;

    let received = received.all();
    let events: Vec<&Value> = received
        .iter()
        .map(|(_, event)| &event["variants"])
        .collect();
    assert_eq!(events, [&json!([blue])]);
}

#[laravel::test]
async fn the_price_list_writes_emit_their_events() {
    let (app, received, [retail, ..]) = complete_with_listener().await;

    let created = ok(
        &app,
        "commerce_price_list_create",
        json!({
            "handle": "outlet",
            "name": "Outlet",
            "kind": "default",
            "base_currency": "EUR",
            "prices_include_tax": true,
            "markets": ["eu"],
        }),
    )
    .await;
    let updated = ok(
        &app,
        "commerce_price_list_update",
        json!({ "price_list": created["id"], "base_version": created["version"], "priority": 3 }),
    )
    .await;
    ok(
        &app,
        "commerce_price_list_delete",
        json!({ "price_list": created["id"], "base_version": updated["version"] }),
    )
    .await;
    ok(
        &app,
        "commerce_price_list_update",
        json!({ "price_list": retail.id, "base_version": retail.version, "name": retail.name }),
    )
    .await;

    let received = received.all();
    let names: Vec<&str> = received.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            CreatePriceList::META.event,
            UpdatePriceList::META.event,
            DeletePriceList::META.event,
        ],
        "each action's META names the event it emits"
    );
    let events: Vec<Value> = received
        .iter()
        .map(|(_, event)| without_meta(event))
        .collect();
    let outlet = &created["id"];
    assert_eq!(
        events,
        [
            json!({ "event": "PriceListCreated", "action": "CreatePriceList", "price_list": outlet }),
            json!({ "event": "PriceListUpdated", "action": "UpdatePriceList", "price_list": outlet }),
            json!({ "event": "PriceListDeleted", "action": "DeletePriceList", "price_list": outlet }),
        ]
    );
}

#[laravel::test]
async fn the_price_list_writes_are_audited_under_the_list() {
    let (app, _, [retail, ..]) = complete_with_listener().await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    ok(
        &app,
        "commerce_prices_set",
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 2095 }],
        }),
    )
    .await;
    ok(
        &app,
        "commerce_price_list_update",
        json!({ "price_list": retail.id, "base_version": retail.version, "priority": 5 }),
    )
    .await;
    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");

    let retail = json!({
        "kind": "commerce.price_list",
        "id": retail.id,
        "label": "retail",
        "state": "exists",
    });
    let newest: Vec<Value> = audit["items"].as_array().expect("items")[..2]
        .iter()
        .map(|entry| json!([entry["code"], entry["target"]]))
        .collect();
    assert_eq!(
        newest,
        [
            json!(["updated", retail]),
            json!(["commerce.prices_set", retail]),
        ]
    );
}

#[laravel::test]
async fn ac_cevt_04_the_import_command_and_ada_s_deletes_emit_their_events_in_order() {
    let (app, received, [_, _, acme_list]) = complete_with_listener().await;
    let _http = fixture::fake_ecb(&app, fixture::ECB_DAILY).await;
    let companies = app
        .as_user("ada")
        .read_json("commerce_company_list", json!({}))
        .await
        .expect("the companies");
    let acme = companies["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|company| company["name"] == "Acme")
        .expect("Acme")
        .clone();

    let command = app.command(&["commerce:exchange-rates-import"]).await;
    ok(
        &app,
        "commerce_price_list_delete",
        json!({ "price_list": acme_list.id, "base_version": acme_list.version }),
    )
    .await;
    ok(
        &app,
        "commerce_company_delete",
        json!({ "company": acme["id"], "base_version": acme["version"] }),
    )
    .await;

    assert_eq!(command.exit_code, 0, "{command:?}");
    let events: Vec<Value> = received
        .all()
        .iter()
        .map(|(_, event)| without_meta(event))
        .collect();
    assert_eq!(
        events,
        [
            json!({
                "event": "ExchangeRatesImported",
                "action": "ImportExchangeRates",
                "provider": "ecb",
                "count": 29,
            }),
            json!({
                "event": "PriceListDeleted",
                "action": "DeletePriceList",
                "price_list": acme_list.id,
            }),
            json!({
                "event": "CompanyDeleted",
                "action": "DeleteCompany",
                "company": acme["id"],
            }),
        ]
    );
    assert_eq!(
        received.all()[0].1["actor"],
        json!({ "kind": "extension", "namespace": "commerce" })
    );
}
