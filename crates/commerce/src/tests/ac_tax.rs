//! Tax: the categories and tax origins a site configures, the zones and rates, and who may read
//! and write them, on the `taxes` fixture.

use oxleaf::action::Principal;
use oxleaf::auth::CreateToken;
use oxleaf::id::UserId;
use oxleaf::schema::Label;
use oxleaf::testing::TestApp;
use oxleaf::{Error, ErrorKind};
use serde_json::{Value, json};

use super::fixture::{self, dispatch};
use crate::CommerceBuilder;
use crate::tax::rates::{CreateTaxRate, DeleteTaxRate, UpdateTaxRate};
use crate::tax::zones::{CreateTaxZone, DeleteTaxZone, UpdateTaxZone};

/// One row of the boot check table: a configuration and the exact text its boot fails with.
type Row = (fn(&mut CommerceBuilder), &'static str);

const ROWS: [Row; 4] = [
    (
        |c| {
            fixture::configure(c);
            c.tax_category("Reduced", Label::new("Reduced"));
        },
        "oxleaf-commerce: invalid tax category: Reduced",
    ),
    (
        |c| {
            fixture::configure(c);
            c.tax_category("reduced", Label::new("Reduced"))
                .tax_category("reduced", Label::new("Reduced again"));
        },
        "oxleaf-commerce: duplicate tax category: reduced",
    ),
    (
        |c| {
            fixture::configure(c);
            c.tax_category("standard", Label::new("Standard"));
        },
        "oxleaf-commerce: duplicate tax category: standard",
    ),
    (
        |c| {
            c.purchasable::<fixture::Product>()
                .market(fixture::eu().tax_origin("UK"));
        },
        "oxleaf-commerce: market eu names the unknown country UK",
    ),
];

#[laravel::test]
async fn ac_tax_18_each_boot_check_fails_the_boot_with_its_text() {
    for (configure, text) in ROWS {
        let Err(failure) = fixture::builder(configure).try_build().await else {
            panic!("the boot succeeded; expected `{text}`");
        };

        assert_eq!(failure.message, text);
    }
}

#[laravel::test]
async fn the_category_list_needs_the_tax_view_capability() {
    let app = fixture::taxes().await;

    let error = app
        .as_user("eddie")
        .read_json("commerce_tax_category_list", json!({}))
        .await
        .expect_err("eddie holds no commerce capability");

    assert_eq!(error.kind, ErrorKind::PermissionDenied, "{error:?}");
    let json = error.to_json();
    assert_eq!(
        (
            json["error"]["permission"].clone(),
            json["error"]["site"].clone()
        ),
        (json!("commerce.tax.view"), Value::Null)
    );
}

/// The problems of a `ValidationFailed`, as their JSON form.
fn problems(error: &Error) -> Value {
    assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
    error.to_json()["error"]["problems"].clone()
}

/// The zone with the handle `handle`, as `commerce_tax_zone_get` returns it.
///
/// # Panics
///
/// Panics when no zone has it.
async fn zone(app: &TestApp, handle: &str) -> Value {
    let page = app
        .as_user("ada")
        .read_json("commerce_tax_zone_list", json!({ "q": handle }))
        .await
        .expect("ada lists the zones");
    let id = page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|zone| zone["handle"] == handle)
        .map_or_else(|| panic!("no zone {handle}"), |zone| zone["id"].clone());
    app.as_user("ada")
        .read_json("commerce_tax_zone_get", json!({ "tax_zone": id }))
        .await
        .expect("ada reads the zone")
}

/// The rates `commerce_tax_rate_list` returns for `filters`, as `(category, rate)` pairs.
async fn rates(app: &TestApp, filters: Value) -> Vec<(String, String)> {
    let page = app
        .as_user("ada")
        .read_json("commerce_tax_rate_list", filters)
        .await
        .expect("ada lists the rates");
    page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|rate| {
            (
                rate["category"].as_str().unwrap_or_default().to_owned(),
                rate["rate"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

/// The handles of the zones `commerce_tax_zone_list` returns for `input`.
async fn zone_handles(app: &TestApp, input: Value) -> Vec<String> {
    let page = app
        .as_user("ada")
        .read_json("commerce_tax_zone_list", input)
        .await
        .expect("ada lists the zones");
    page["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|zone| zone["handle"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[laravel::test]
async fn ac_tax_16_a_member_another_zone_holds_is_refused_naming_that_zone() {
    let app = fixture::taxes().await;

    let error = app
        .as_user("ada")
        .dispatch_json(
            "commerce_tax_zone_create",
            json!({ "handle": "nl-too", "name": "Netherlands too", "members": [{ "country": "NL" }] }),
        )
        .await
        .expect_err("NL belongs to the zone nl");

    assert_eq!(
        problems(&error),
        json!([{
            "path": "members.0",
            "key": "commerce.taxZone.member.taken",
            "args": { "zone": "nl" },
            "tier": "save",
        }])
    );
    assert_eq!(
        zone_handles(&app, json!({ "q": "nl-too" })).await,
        Vec::<String>::new()
    );
}

#[laravel::test]
async fn ac_tax_19_eddie_cannot_list_zones_and_an_edit_token_creates_a_rate() {
    let app = fixture::taxes().await;
    let ada = UserId::from_uuid(app.id("user.ada")).expect("a user id");
    let writer = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Tax writer".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({ "demo-en": ["view", "edit"] })).expect("scopes"),
        })
        .await
        .expect("ada creates the token")
        .token;
    let be = zone(&app, "be").await;

    let denied = app
        .as_user("eddie")
        .read_json("commerce_tax_zone_list", json!({}))
        .await
        .expect_err("eddie holds no commerce capability");
    let created = app
        .as_principal(Principal::mcp(writer, ada))
        .dispatch_json(
            "commerce_tax_rate_create",
            json!({ "zone": be["id"], "category": "zero", "rate": "0" }),
        )
        .await
        .expect("an edit token carries commerce.tax.manage");
    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");

    assert_eq!(denied.kind, ErrorKind::PermissionDenied, "{denied:?}");
    assert_eq!(
        denied.to_json()["error"]["permission"],
        json!("commerce.tax.view")
    );
    assert_eq!(
        [&created["zone"], &created["category"], &created["rate"]],
        [&be["id"], &json!("zero"), &json!("0")]
    );
    let newest = &audit["items"][0];
    assert_eq!(
        [
            &newest["action"],
            &newest["actor"]["kind"],
            &newest["source"]
        ],
        [&json!("CreateTaxRate"), &json!("token"), &json!("mcp")]
    );
}

#[laravel::test]
async fn ac_tax_20_eu_has_its_tax_origin_and_the_categories_their_labels() {
    let app = fixture::taxes().await;

    let markets = app
        .as_user("ada")
        .read_json("commerce_market_list", json!({}))
        .await
        .expect("ada lists the markets");
    let categories = app
        .as_user("ada")
        .read_json("commerce_tax_category_list", json!({}))
        .await
        .expect("ada lists the categories");

    assert_eq!(
        [
            &markets["items"][0]["handle"],
            &markets["items"][0]["tax_origin"]
        ],
        [&json!("eu"), &json!("NL")]
    );
    assert_eq!(
        categories,
        json!({
            "items": [
                {
                    "id": "standard",
                    "handle": "standard",
                    "label": { "en": "Standard", "nl": "Standaard" },
                },
                {
                    "id": "reduced",
                    "handle": "reduced",
                    "label": { "en": "Reduced", "nl": "Verlaagd" },
                },
                {
                    "id": "zero",
                    "handle": "zero",
                    "label": { "en": "Zero", "nl": "Nul" },
                },
            ],
        })
    );
}

#[laravel::test]
async fn the_fixture_zones_hold_their_members_and_rates() {
    let app = fixture::taxes().await;

    let canarias = zone(&app, "es-canarias").await;
    let nl = zone(&app, "nl").await;

    assert_eq!(
        [
            &canarias["handle"],
            &canarias["name"],
            &canarias["members"],
            &canarias["version"]
        ],
        [
            &json!("es-canarias"),
            &json!("Canary Islands"),
            &json!([{ "country": "ES", "region": "ES-CN" }]),
            &json!(1)
        ]
    );
    assert_eq!(nl["members"], json!([{ "country": "NL", "region": null }]));
    assert_eq!(
        rates(&app, json!({ "zone": nl["id"] })).await,
        [
            ("reduced".to_owned(), "9".to_owned()),
            ("standard".to_owned(), "21".to_owned())
        ]
    );
}

#[laravel::test]
async fn the_zone_list_finds_zones_by_the_start_of_their_handle_or_name() {
    let app = fixture::taxes().await;

    assert_eq!(
        zone_handles(&app, json!({})).await,
        ["be", "de", "es", "es-canarias", "export", "nl"]
    );
    assert_eq!(
        zone_handles(&app, json!({ "q": "es" })).await,
        ["es", "es-canarias"]
    );
    assert_eq!(zone_handles(&app, json!({ "q": "Germ" })).await, ["de"]);
    assert_eq!(
        zone_handles(&app, json!({ "sort": "name" })).await,
        ["be", "es-canarias", "export", "de", "nl", "es"]
    );
}

#[laravel::test]
async fn a_zone_refuses_a_taken_handle_duplicate_members_and_an_empty_name() {
    let app = fixture::taxes().await;

    let error = dispatch!(
        &app,
        CreateTaxZone,
        json!({
            "handle": "de",
            "name": " ",
            "members": [{ "country": "AT" }, { "country": "CH" }, { "country": "AT", "region": null }],
        })
    )
    .expect_err("three problems");

    assert_eq!(
        problems(&error),
        json!([
            { "path": "name", "key": "validation.required", "args": {}, "tier": "save" },
            { "path": "handle", "key": "commerce.handle.taken", "args": {}, "tier": "save" },
            { "path": "members.2", "key": "validation.duplicate", "args": {}, "tier": "save" },
        ])
    );
}

#[laravel::test]
async fn a_member_needs_an_assigned_country_and_a_region_of_that_country() {
    let app = fixture::taxes().await;
    let create = async |member: Value| {
        app.as_user("ada")
            .dispatch_json(
                "commerce_tax_zone_create",
                json!({ "handle": "elsewhere", "name": "Elsewhere", "members": [member] }),
            )
            .await
            .expect_err("the member is refused")
    };

    let unknown = create(json!({ "country": "UK" })).await;
    let outside = create(json!({ "country": "PT", "region": "ES-CN" })).await;
    let misspelled = create(json!({ "country": "ES", "regoin": "ES-CN" })).await;

    for (error, pointer) in [
        (unknown, "/members/0/country"),
        (outside, "/members/0"),
        (misspelled, "/members/0/regoin"),
    ] {
        assert_eq!(error.kind, ErrorKind::InvalidInput, "{error:?}");
        assert_eq!(
            error.to_json()["error"]["issues"][0]["pointer"],
            json!(pointer),
            "{error:?}"
        );
    }
}

#[laravel::test]
async fn an_update_replaces_the_members_and_frees_the_ones_left_out() {
    let app = fixture::taxes().await;
    let export = zone(&app, "export").await;
    let de = zone(&app, "de").await;

    let updated = dispatch!(
        &app,
        UpdateTaxZone,
        json!({
            "tax_zone": de["id"],
            "base_version": 1,
            "name": "Germany and Austria",
            "members": [{ "country": "AT" }, { "country": "DE" }],
        })
    )
    .expect("de takes AT");
    let taken = dispatch!(
        &app,
        UpdateTaxZone,
        json!({
            "tax_zone": export["id"],
            "base_version": 1,
            "members": [{ "country": "US" }, { "country": "AT" }],
        })
    )
    .expect_err("AT belongs to de");
    dispatch!(
        &app,
        UpdateTaxZone,
        json!({ "tax_zone": de["id"], "base_version": 2, "members": [{ "country": "AT" }] })
    )
    .expect("de lets DE go");
    let germany = dispatch!(
        &app,
        CreateTaxZone,
        json!({ "handle": "germany", "name": "Germany", "members": [{ "country": "DE" }] })
    )
    .expect("DE is free");

    assert_eq!(
        serde_json::to_value(&updated.output).expect("a view")["members"],
        json!([{ "country": "AT", "region": null }, { "country": "DE", "region": null }])
    );
    assert_eq!(
        updated.audit.details,
        json!({ "changed": ["name", "members"] })
    );
    assert_eq!(
        problems(&taken),
        json!([{
            "path": "members.1",
            "key": "commerce.taxZone.member.taken",
            "args": { "zone": "de" },
            "tier": "save",
        }])
    );
    assert_eq!(germany.output.handle, "germany");
    assert_eq!(
        zone(&app, "de").await["version"],
        json!(3),
        "each change moves the version"
    );
}

#[laravel::test]
async fn an_update_without_changes_changes_nothing_and_a_stale_one_is_refused() {
    let app = fixture::taxes().await;
    let nl = zone(&app, "nl").await;

    let same = dispatch!(
        &app,
        UpdateTaxZone,
        json!({ "tax_zone": nl["id"], "base_version": 1, "handle": "nl", "members": [{ "country": "NL" }] })
    )
    .expect("nothing to change");
    let stale = dispatch!(
        &app,
        UpdateTaxZone,
        json!({ "tax_zone": nl["id"], "base_version": 2, "name": "Holland" })
    )
    .expect_err("nl is at version 1");

    assert!(!same.changed);
    assert_eq!(stale.kind, ErrorKind::StaleVersion, "{stale:?}");
}

#[laravel::test]
async fn deleting_a_zone_deletes_its_members_and_rates() {
    let app = fixture::taxes().await;
    let be = zone(&app, "be").await;

    let deleted = dispatch!(
        &app,
        DeleteTaxZone,
        json!({ "tax_zone": be["id"], "base_version": 1 })
    )
    .expect("be is deleted");
    let belgium = dispatch!(
        &app,
        CreateTaxZone,
        json!({ "handle": "belgium", "name": "Belgium", "members": [{ "country": "BE" }] })
    )
    .expect("BE is free");

    assert!(deleted.changed);
    assert_eq!(
        deleted.events[0].to_json()["tax_zone"],
        json!(be["id"]),
        "TaxZoneDeleted names the zone"
    );
    assert_eq!(rates(&app, json!({ "zone": be["id"] })).await, []);
    assert_eq!(rates(&app, json!({ "zone": belgium.output.id })).await, []);
    assert!(
        !zone_handles(&app, json!({}))
            .await
            .contains(&"be".to_owned())
    );
}

#[laravel::test]
async fn a_rate_needs_a_configured_category_and_an_end_after_its_start() {
    let app = fixture::taxes().await;
    let de = zone(&app, "de").await;

    let error = dispatch!(
        &app,
        CreateTaxRate,
        json!({
            "zone": de["id"],
            "category": "luxury",
            "rate": "25",
            "starts_at": "2027-01-01T00:00:00Z",
            "ends_at": "2027-01-01T00:00:00Z",
        })
    )
    .expect_err("two problems");
    let out_of_range = app
        .as_user("ada")
        .dispatch_json(
            "commerce_tax_rate_create",
            json!({ "zone": de["id"], "category": "zero", "rate": "100" }),
        )
        .await
        .expect_err("a rate is below 100");

    assert_eq!(
        problems(&error),
        json!([
            { "path": "category", "key": "commerce.taxRate.category.unknown", "args": {}, "tier": "save" },
            { "path": "ends_at", "key": "commerce.taxRate.endsBeforeStart", "args": {}, "tier": "save" },
        ])
    );
    assert_eq!(
        out_of_range.kind,
        ErrorKind::InvalidInput,
        "{out_of_range:?}"
    );
}

#[laravel::test]
async fn rates_of_a_zone_and_category_may_follow_each_other_but_not_overlap() {
    let app = fixture::taxes().await;
    let nl = zone(&app, "nl").await;
    let page = app
        .as_user("ada")
        .read_json(
            "commerce_tax_rate_list",
            json!({ "zone": nl["id"], "category": "standard" }),
        )
        .await
        .expect("the NL standard rate");
    let standard = &page["items"][0];

    let ended = dispatch!(
        &app,
        UpdateTaxRate,
        json!({ "tax_rate": standard["id"], "base_version": 1, "ends_at": "2027-01-01T00:00:00Z" })
    )
    .expect("the rate ends");
    let next = dispatch!(
        &app,
        CreateTaxRate,
        json!({ "zone": nl["id"], "category": "standard", "rate": "22.0", "starts_at": "2027-01-01T00:00:00Z" })
    )
    .expect("a rate from the end on");
    let overlapping = dispatch!(
        &app,
        CreateTaxRate,
        json!({ "zone": nl["id"], "category": "standard", "rate": "23", "starts_at": "2026-12-30T00:00:00Z" })
    )
    .expect_err("23 overlaps both");
    let reopened = dispatch!(
        &app,
        UpdateTaxRate,
        json!({ "tax_rate": standard["id"], "base_version": 2, "ends_at": null })
    )
    .expect_err("21 without an end overlaps 22");
    let other_category = dispatch!(
        &app,
        CreateTaxRate,
        json!({ "zone": nl["id"], "category": "zero", "rate": "0", "starts_at": "2026-12-30T00:00:00Z" })
    );

    assert_eq!(ended.audit.details, json!({ "changed": ["ends_at"] }));
    assert_eq!(next.output.rate.to_string(), "22");
    for error in [&overlapping, &reopened] {
        assert_eq!(
            problems(error),
            json!([{ "path": "starts_at", "key": "commerce.taxRate.overlaps", "args": {}, "tier": "save" }])
        );
    }
    assert!(other_category.is_ok(), "{other_category:?}");
    assert_eq!(
        rates(
            &app,
            json!({ "zone": nl["id"], "category": "standard", "at": "2026-12-31T23:59:00Z" })
        )
        .await,
        [("standard".to_owned(), "21".to_owned())]
    );
    assert_eq!(
        rates(
            &app,
            json!({ "zone": nl["id"], "category": "standard", "at": "2027-01-01T00:00:00Z" })
        )
        .await,
        [("standard".to_owned(), "22".to_owned())]
    );
}

#[laravel::test]
async fn the_rate_list_filters_by_category() {
    let app = fixture::taxes().await;

    let reduced = rates(&app, json!({ "category": "reduced" })).await;

    assert_eq!(
        reduced
            .iter()
            .map(|(_, rate)| rate.as_str())
            .collect::<Vec<_>>(),
        ["6", "7", "10", "0", "0", "9"],
        "by zone handle"
    );
}

#[laravel::test]
async fn deleting_a_rate_audits_it_and_names_its_zone_in_the_event() {
    let app = fixture::taxes().await;
    let es = zone(&app, "es").await;
    let page = app
        .as_user("ada")
        .read_json(
            "commerce_tax_rate_list",
            json!({ "zone": es["id"], "category": "reduced" }),
        )
        .await
        .expect("the ES reduced rate");
    let reduced = &page["items"][0];

    let stale = dispatch!(
        &app,
        DeleteTaxRate,
        json!({ "tax_rate": reduced["id"], "base_version": 2 })
    )
    .expect_err("the rate is at version 1");
    let deleted = app
        .as_user("ada")
        .dispatch_json(
            "commerce_tax_rate_delete",
            json!({ "tax_rate": reduced["id"], "base_version": 1 }),
        )
        .await
        .expect("ada deletes the rate");
    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");

    assert_eq!(stale.kind, ErrorKind::StaleVersion, "{stale:?}");
    assert_eq!(deleted["id"], reduced["id"]);
    assert_eq!(
        rates(&app, json!({ "zone": es["id"] })).await,
        [("standard".to_owned(), "21".to_owned())]
    );
    let newest = &audit["items"][0];
    assert_eq!(
        [
            &newest["code"],
            &newest["target"]["kind"],
            &newest["target"]["label"]
        ],
        [
            &json!("commerce.tax_rate_deleted"),
            &json!("commerce.tax_rate"),
            &json!("es/reduced")
        ]
    );
}

#[laravel::test]
async fn each_tax_write_emits_its_event_with_the_ids_it_changed() {
    let app = fixture::taxes().await;

    let zone = dispatch!(
        &app,
        CreateTaxZone,
        json!({ "handle": "ch", "name": "Switzerland", "members": [{ "country": "CH" }] })
    )
    .expect("the zone ch");
    let rate = dispatch!(
        &app,
        CreateTaxRate,
        json!({ "zone": zone.output.id, "category": "standard", "rate": "8.1" })
    )
    .expect("the rate");

    let zone_event = zone.events[0].to_json();
    let rate_event = rate.events[0].to_json();
    assert_eq!(
        [&zone_event["event"], &zone_event["tax_zone"]],
        [&json!("TaxZoneCreated"), &json!(zone.output.id)]
    );
    assert_eq!(
        [
            &rate_event["event"],
            &rate_event["tax_rate"],
            &rate_event["tax_zone"]
        ],
        [
            &json!("TaxRateCreated"),
            &json!(rate.output.id),
            &json!(zone.output.id)
        ]
    );
    assert_eq!(rate.output.rate.to_string(), "8.1");
}

/// What `commerce_tax_calculate` returns for one `HO-RED` on the market `eu` in EUR, for a
/// consumer at `destination`, as `ada`; `at` when given.
async fn calculate_red(
    app: &TestApp,
    destination: Value,
    at: Option<&str>,
) -> Result<Value, Error> {
    let red = fixture::variant_id(app, "HO-RED").await;
    let mut input = json!({
        "market": "eu",
        "destination": destination,
        "buyer": { "kind": "consumer" },
        "lines": [{ "variant": red, "quantity": 1 }],
        "currency": "EUR",
    });
    if let Some(at) = at {
        input["at"] = json!(at);
    }
    app.as_user("ada")
        .read_json("commerce_tax_calculate", input)
        .await
}

/// The net, tax and gross of a calculation's first line, its zone and its category.
fn first_line(result: &Value) -> (Value, Value, Value, Value, Value) {
    let line = &result["lines"][0];
    (
        line["net"].clone(),
        line["tax"].clone(),
        line["gross"].clone(),
        line["zone"].clone(),
        line["category"].clone(),
    )
}

#[laravel::test]
async fn ac_tax_13_the_read_taxes_a_line_at_its_resolved_price() {
    let app = fixture::taxes().await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let result = calculate_red(&app, json!({ "country": "DE" }), None)
        .await
        .expect("ada calculates the tax");

    assert_eq!(
        first_line(&result),
        (
            json!(1649),
            json!(313),
            json!(1962),
            json!("de"),
            json!("standard")
        )
    );
    assert_eq!(result["lines"][0]["key"], json!(red.to_string()));
    assert_eq!(
        [&result["net"], &result["tax"], &result["gross"]],
        [&json!(1649), &json!(313), &json!(1962)]
    );
}

#[laravel::test]
async fn ac_tax_14_a_variant_in_reduced_is_taxed_at_the_reduced_rates() {
    let app = fixture::taxes().await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let ada = app.as_user("ada");
    let variant = ada
        .read_json("commerce_variant_get", json!({ "variant": red }))
        .await
        .expect("ada reads HO-RED");
    ada.dispatch_json(
        "commerce_variant_update",
        json!({ "variant": red, "base_version": variant["version"], "tax_category": "reduced" }),
    )
    .await
    .expect("HO-RED moves to reduced");

    let result = calculate_red(&app, json!({ "country": "DE" }), None)
        .await
        .expect("ada calculates the tax");
    let luxury = ada
        .dispatch_json(
            "commerce_variant_update",
            json!({ "variant": red, "base_version": 2, "tax_category": "luxury" }),
        )
        .await
        .expect_err("luxury is no configured category");

    assert_eq!(
        first_line(&result),
        (
            json!(1830),
            json!(128),
            json!(1958),
            json!("de"),
            json!("reduced")
        )
    );
    assert_eq!(
        problems(&luxury)[0]["key"],
        json!("commerce.variant.taxCategory.unknown")
    );
}

#[laravel::test]
async fn ac_tax_15_a_region_zone_beats_its_country_zone() {
    let app = fixture::taxes().await;

    let canarias = calculate_red(&app, json!({ "country": "ES", "region": "ES-CN" }), None)
        .await
        .expect("the Canary Islands");
    let spain = calculate_red(&app, json!({ "country": "ES" }), None)
        .await
        .expect("Spain");

    assert_eq!(
        first_line(&canarias),
        (
            json!(1649),
            json!(0),
            json!(1649),
            json!("es-canarias"),
            json!("standard")
        )
    );
    assert_eq!(
        first_line(&spain),
        (
            json!(1649),
            json!(346),
            json!(1995),
            json!("es"),
            json!("standard")
        )
    );
}

#[laravel::test]
async fn ac_tax_17_a_rate_change_applies_from_its_start_and_overlaps_are_refused() {
    let app = fixture::taxes().await;
    let ada = app.as_user("ada");
    let nl = zone(&app, "nl").await;
    let page = ada
        .read_json(
            "commerce_tax_rate_list",
            json!({ "zone": nl["id"], "category": "standard" }),
        )
        .await
        .expect("the NL standard rate");
    let standard = &page["items"][0];
    ada.dispatch_json(
        "commerce_tax_rate_update",
        json!({ "tax_rate": standard["id"], "base_version": standard["version"], "ends_at": "2027-01-01T00:00:00Z" }),
    )
    .await
    .expect("21 ends at the new year");
    ada.dispatch_json(
        "commerce_tax_rate_create",
        json!({ "zone": nl["id"], "category": "standard", "rate": "22", "starts_at": "2027-01-01T00:00:00Z" }),
    )
    .await
    .expect("22 starts at the new year");

    let before = calculate_red(
        &app,
        json!({ "country": "NL" }),
        Some("2026-12-31T23:59:00Z"),
    )
    .await
    .expect("the old year");
    let after = calculate_red(
        &app,
        json!({ "country": "NL" }),
        Some("2027-01-01T00:00:00Z"),
    )
    .await
    .expect("the new year");
    let overlapping = ada
        .dispatch_json(
            "commerce_tax_rate_create",
            json!({ "zone": nl["id"], "category": "standard", "rate": "23", "starts_at": "2026-12-30T00:00:00Z" }),
        )
        .await
        .expect_err("23 overlaps 21 and 22");

    assert_eq!(
        first_line(&before),
        (
            json!(1649),
            json!(346),
            json!(1995),
            json!("nl"),
            json!("standard")
        )
    );
    assert_eq!(
        first_line(&after),
        (
            json!(1635),
            json!(360),
            json!(1995),
            json!("nl"),
            json!("standard")
        )
    );
    assert_eq!(
        [
            &after["lines"][0]["rate"],
            &after["lines"][0]["origin_rate"]
        ],
        [&json!("22"), &json!("22")]
    );
    assert_eq!(
        problems(&overlapping)[0]["key"],
        json!("commerce.taxRate.overlaps")
    );
}

#[laravel::test]
async fn a_destination_with_an_unknown_key_is_refused_instead_of_read_as_its_country() {
    let app = fixture::taxes().await;

    let error = calculate_red(&app, json!({ "country": "ES", "regoin": "ES-CN" }), None)
        .await
        .expect_err("the misspelled region is refused");

    assert_eq!(error.kind, ErrorKind::InvalidInput, "{error:?}");
    assert_eq!(
        error.to_json()["error"]["issues"][0]["pointer"],
        json!("/destination/regoin"),
        "{error:?}"
    );
}

#[laravel::test]
async fn a_destination_in_no_zone_is_refused_with_the_place_and_category_looked_up() {
    let app = fixture::taxes().await;

    let france = calculate_red(&app, json!({ "country": "FR" }), None)
        .await
        .expect_err("FR is in no zone");
    let denied = app
        .as_user("eddie")
        .read_json(
            "commerce_tax_calculate",
            json!({ "market": "eu", "destination": { "country": "DE" }, "buyer": { "kind": "consumer" }, "lines": [], "currency": "EUR" }),
        )
        .await
        .expect_err("eddie holds no commerce capability");

    assert_eq!(
        problems(&france),
        json!([{
            "path": "lines.0",
            "key": "commerce.tax.noRate",
            "args": { "country": "FR", "region": null, "category": "standard", "role": "destination" },
            "tier": "save",
        }])
    );
    assert_eq!(denied.kind, ErrorKind::PermissionDenied, "{denied:?}");
    assert_eq!(
        denied.to_json()["error"]["permission"],
        json!("commerce.tax.view")
    );
}

#[laravel::test]
async fn prices_that_include_tax_need_a_tax_origin_and_a_missing_price_is_not_found() {
    let app = fixture::builder(fixture::configure).build().await;
    fixture::complete(&app).await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;

    let no_origin = calculate_red(&app, json!({ "country": "DE" }), None)
        .await
        .expect_err("eu has no tax origin");
    let no_price = app
        .as_user("ada")
        .read_json(
            "commerce_tax_calculate",
            json!({
                "market": "eu",
                "destination": { "country": "DE" },
                "buyer": { "kind": "business", "vat_number_verified": true },
                "lines": [{ "variant": blue, "quantity": 1 }],
                "currency": "EUR",
            }),
        )
        .await
        .expect_err("HO-BLU has no price");

    assert_eq!(
        problems(&no_origin),
        json!([{ "path": "lines.0", "key": "commerce.tax.noOrigin", "args": {}, "tier": "save" }])
    );
    assert_eq!(no_price.kind, ErrorKind::NotFound, "{no_price:?}");
    assert_eq!(no_price.to_json()["error"]["resource"], json!("price"));
}

#[laravel::test]
async fn the_calculation_needs_prices_view_on_a_site_of_the_market() {
    let app = fixture::taxes().await;
    let ada = UserId::from_uuid(app.id("user.ada")).expect("a user id");
    let reader = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Brand B reader".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({ "brand-b-en": ["view"] })).expect("scopes"),
        })
        .await
        .expect("ada creates the token")
        .token;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let token = app.as_principal(Principal::mcp(reader, ada));

    let zones = token
        .read_json("commerce_tax_zone_list", json!({}))
        .await
        .expect("a view token carries commerce.tax.view");
    let denied = token
        .read_json(
            "commerce_tax_calculate",
            json!({
                "market": "eu",
                "destination": { "country": "DE" },
                "buyer": { "kind": "consumer" },
                "lines": [{ "variant": red, "quantity": 1 }],
                "currency": "EUR",
            }),
        )
        .await
        .expect_err("brand-b-en is not a site of eu");

    assert_eq!(zones["total"], json!(6));
    assert_eq!(denied.kind, ErrorKind::PermissionDenied, "{denied:?}");
    assert_eq!(
        denied.to_json()["error"]["permission"],
        json!("commerce.prices.view")
    );
}

#[laravel::test]
async fn a_shipping_cost_below_zero_is_refused() {
    let app = fixture::taxes().await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let refused = app
        .as_user("ada")
        .read_json(
            "commerce_tax_calculate",
            json!({
                "market": "eu",
                "destination": { "country": "NL" },
                "buyer": { "kind": "consumer" },
                "lines": [{ "variant": red, "quantity": 1 }],
                "currency": "EUR",
                "shipping": { "amount": -495, "includes_tax": true },
            }),
        )
        .await
        .expect_err("a shipping cost never lowers the total");

    assert_eq!(refused.kind, ErrorKind::ValidationFailed, "{refused:?}");
    let problems = &refused.to_json()["error"]["problems"];
    assert_eq!(
        [
            &problems[0]["path"],
            &problems[0]["key"],
            &problems[0]["args"]["min"]
        ],
        [
            &json!("shipping.amount"),
            &json!("validation.intMin"),
            &json!(0)
        ]
    );
}
