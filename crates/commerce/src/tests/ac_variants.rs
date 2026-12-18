//! The acceptance tests of options and variants, on the `catalog` fixture.

use std::collections::BTreeMap;
use std::time::Duration;

use laravel::str::Uuid;
use oxleaf::action::ErrorKind;
use oxleaf::id::LeafId;
use oxleaf::schema::Label;
use oxleaf::testing::seed::By;
use oxleaf::testing::{Db, TestApp};
use serde_json::{Value, json};

use super::fixture::{self, dispatch};
use crate::catalog::options::{CreateOption, DeleteOption, UpdateOption};
use crate::catalog::reads::{OptionList, OptionView, VariantGet, VariantList, VariantView};
use crate::catalog::sellable::Where;
use crate::catalog::variants::{
    ArchiveVariant, CreateVariant, ReorderVariants, UnarchiveVariant, UpdateVariant,
};
use crate::markets::CommerceSettings;
use crate::models::{LeafState, Variant};
use crate::ops::decode::decode;

fn leaf(app: &TestApp, name: &str) -> LeafId {
    LeafId::from_uuid(app.id(name)).expect("a leaf id")
}

/// The stored row of the variant `id`.
async fn stored(app: &TestApp, id: Uuid) -> Variant {
    app.scope(async || {
        Variant::query()
            .use_write_connection()
            .filter(Variant::id.eq(id))
            .first_or_fail()
            .await
    })
    .await
    .expect("the variant is stored")
}

fn json_of(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("serializes")
}

#[laravel::test]
async fn ac_variant_01_a_variant_without_options_is_created_active_at_version_1() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;
    let hoodie = leaf(&app, "product.hoodie");

    let created = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie, "sku": "HO-RED", "option_values": {}, "weight_g": 450 })
    )
    .expect("the variant is created")
    .output;

    let output = json_of(&created);
    assert_eq!(output["status"], "active");
    assert_eq!(output["version"], 1);
    assert_eq!(output["sku"], "HO-RED");
    assert_eq!(output["weight_g"], 450);
    assert_eq!(
        stored(&app, created.id.0).await.leaf_state,
        LeafState::Present
    );
}

/// The problems of a `ValidationFailed` error, as JSON.
fn problems(error: &oxleaf::Error) -> Value {
    assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
    error.to_json()["error"]["problems"].clone()
}

fn one_problem(path: &str, key: &str) -> Value {
    json!([{ "path": path, "key": key, "args": {}, "tier": "save" }])
}

/// Seeds a second purchasable leaf, `product.cap`.
async fn cap(app: &TestApp) -> LeafId {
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
    leaf(app, "product.cap")
}

#[laravel::test]
async fn ac_variant_02_a_leaf_of_a_type_that_is_not_purchasable_has_no_variants() {
    let app = fixture::catalog().await;
    let contact = leaf(&app, "leaf.contact");

    let error = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": contact, "sku": "CO-1" })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("leaf", "commerce.leaf.not_purchasable")
    );
}

#[laravel::test]
async fn ac_variant_03_a_sku_is_unique_across_leaves() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;
    let hoodie = leaf(&app, "product.hoodie");
    let cap = cap(&app).await;
    dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie, "sku": "HO-RED" })
    )
    .expect("the first HO-RED");

    let error = dispatch!(&app, CreateVariant, json!({ "leaf": cap, "sku": "HO-RED" }))
        .expect_err("refused");

    assert_eq!(problems(&error), one_problem("sku", "commerce.sku.taken"));
}

/// Creates the option `handle` with `values` on `leaf`, each value labelled by its handle.
async fn option(app: &TestApp, leaf: LeafId, handle: &str, values: &[&str]) -> OptionView {
    let values: Vec<Value> = values
        .iter()
        .map(|value| json!({ "handle": value, "label": value }))
        .collect();
    dispatch!(
        app,
        CreateOption,
        json!({ "leaf": leaf, "handle": handle, "label": handle, "values": values })
    )
    .expect("the option is created")
    .output
}

/// Creates the variant `sku` on `leaf` with `option_values`.
async fn variant(app: &TestApp, leaf: LeafId, sku: &str, option_values: Value) -> VariantView {
    dispatch!(
        app,
        CreateVariant,
        json!({ "leaf": leaf, "sku": sku, "option_values": option_values })
    )
    .expect("the variant is created")
    .output
}

/// The hoodie, seeded.
async fn hoodie(app: &TestApp) -> LeafId {
    fixture::hoodie(app).await;
    leaf(app, "product.hoodie")
}

#[laravel::test]
async fn ac_variant_04_two_variants_of_a_leaf_cannot_have_the_same_values() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    option(&app, hoodie, "size", &["s", "m"]).await;
    option(&app, hoodie, "colour", &["red"]).await;
    variant(
        &app,
        hoodie,
        "HO-S-RED",
        json!({ "size": "s", "colour": "red" }),
    )
    .await;

    let error = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie, "sku": "HO-S-RED-2", "option_values": { "size": "s", "colour": "red" } })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("option_values", "commerce.variant.duplicate_combination")
    );
}

#[laravel::test]
async fn ac_variant_05_a_variant_needs_a_value_of_every_option() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    option(&app, hoodie, "size", &["s", "m"]).await;

    let error = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie, "sku": "HO-1", "option_values": {} })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("option_values.size", "validation.required")
    );
}

#[laravel::test]
async fn ac_variant_07_an_option_of_a_leaf_with_two_live_variants_is_in_use() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let size = option(&app, hoodie, "size", &["s", "m"]).await;
    variant(&app, hoodie, "HO-S", json!({ "size": "s" })).await;
    variant(&app, hoodie, "HO-M", json!({ "size": "m" })).await;

    let error = dispatch!(
        &app,
        DeleteOption,
        json!({ "option": size.id, "base_version": 1 })
    )
    .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::InUse);
    assert_eq!(error.to_json()["error"]["total"], 2);
}

#[laravel::test]
async fn ac_variant_06_an_update_on_an_older_version_is_stale() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let red = variant(&app, hoodie, "HO-RED", json!({})).await;
    for (base, weight) in [(1, 450), (2, 460)] {
        dispatch!(
            &app,
            UpdateVariant,
            json!({ "variant": red.id, "base_version": base, "weight_g": weight })
        )
        .expect("updated");
    }
    let before = stored(&app, red.id.0).await;
    assert_eq!(before.version, 3);

    let error = dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": red.id, "base_version": 2, "weight_g": 500 })
    )
    .expect_err("stale");

    assert_eq!(error.kind, ErrorKind::StaleVersion);
    assert_eq!(error.to_json()["error"]["current_version"], 3);
    assert_eq!(json_of(&stored(&app, red.id.0).await), json_of(&before));
}

#[laravel::test]
async fn ac_variant_08_an_archived_variant_returns_inactive_and_is_never_deleted() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let red = variant(&app, hoodie, "HO-RED", json!({})).await;

    let archived = dispatch!(
        &app,
        ArchiveVariant,
        json!({ "variant": red.id, "base_version": 1 })
    )
    .expect("archived")
    .output;
    let unarchived = dispatch!(
        &app,
        UnarchiveVariant,
        json!({ "variant": red.id, "base_version": 2 })
    )
    .expect("unarchived")
    .output;

    assert_eq!(json_of(&archived)["status"], "archived");
    assert_eq!(json_of(&unarchived)["status"], "inactive");
    assert_eq!(stored(&app, red.id.0).await.sku, "HO-RED");
}

/// The variant list of `input` on `app`.
async fn variant_list(app: &TestApp, input: Value) -> Value {
    let list: VariantList = decode(input).expect("the input decodes");
    let page = app
        .scope(async || {
            list.run(&app.resolve::<CommerceSettings>(), Where::AnyMarket)
                .await
        })
        .await
        .expect("the list runs");
    json_of(&page)
}

/// The SKUs of a page.
fn skus(page: &Value) -> Vec<String> {
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["sku"].as_str().expect("a sku").to_owned())
        .collect()
}

/// The id of the variant `sku`.
async fn id_of(app: &TestApp, sku: &str) -> Value {
    variant_list(app, json!({ "q": sku })).await["items"][0]["id"].clone()
}

/// The same calls on any database, a minute apart: the hoodie, live on `demo-en`, with `HO-RED`
/// and `HO-BLUE`; the cap, live on `demo-en`, with `CA-1`, archived, and `ca-2`, which sorts after
/// `HO-` by code point only; the value `green` and `HO-GREEN`; `HO-BLUE` reweighed and the hoodie
/// reordered to `HO-GREEN`, `HO-RED`, `HO-BLUE`. Returns the names of the variants and leaves it
/// made, by id.
async fn same_calls(app: &TestApp) -> Names {
    fixture::live_hoodie_with_variants(app).await;
    let hoodie = leaf(app, "product.hoodie");
    let cap = cap(app).await;
    fixture::publish(app, "product.cap", "demo-en").await;

    app.clock().advance(Duration::from_secs(60));
    let cap_1 = variant(app, cap, "CA-1", json!({})).await;
    dispatch!(
        app,
        ArchiveVariant,
        json!({ "variant": cap_1.id, "base_version": 1 })
    )
    .expect("archived");
    let ca_2 = variant(app, cap, "ca-2", json!({})).await;

    app.clock().advance(Duration::from_secs(60));
    let colour = &option_list(app, hoodie).await["items"][0]["id"];
    dispatch!(
        app,
        UpdateOption,
        json!({
            "option": colour,
            "base_version": 1,
            "values": [
                { "handle": "red", "label": "Red" },
                { "handle": "blue", "label": "Blue" },
                { "handle": "green", "label": "Green" },
            ],
        })
    )
    .expect("green added");
    let ho_green = variant(app, hoodie, "HO-GREEN", json!({ "colour": "green" })).await;

    app.clock().advance(Duration::from_secs(60));
    let (red, blue, green) = (
        id_of(app, "HO-RED").await,
        id_of(app, "HO-BLUE").await,
        id_of(app, "HO-GREEN").await,
    );
    dispatch!(
        app,
        UpdateVariant,
        json!({ "variant": blue, "base_version": 1, "weight_g": null, "height_mm": 30 })
    )
    .expect("updated");
    dispatch!(
        app,
        ReorderVariants,
        json!({ "leaf": hoodie, "variants": [green, red, blue] })
    )
    .expect("reordered");

    let mut names = Names::new();
    names.insert(id_key(hoodie), "hoodie".to_owned());
    names.insert(id_key(cap), "cap".to_owned());
    for (id, sku) in [
        (fixture::variant_id(app, "HO-RED").await, "HO-RED"),
        (fixture::variant_id(app, "HO-BLUE").await, "HO-BLUE"),
        (cap_1.id.0, "CA-1"),
        (ca_2.id.0, "ca-2"),
        (ho_green.id.0, "HO-GREEN"),
    ] {
        names.insert(id_key(id), format!("variant {sku}"));
    }
    names
}

/// The names of the records [`same_calls`] made, by their id: `variant HO-RED`, `hoodie`.
type Names = BTreeMap<String, String>;

/// The id's JSON string.
fn id_key(id: impl serde::Serialize) -> String {
    json_of(&id).as_str().expect("an id").to_owned()
}

/// The option list of `leaf` on `app`.
async fn option_list(app: &TestApp, leaf: LeafId) -> Value {
    let list: OptionList = decode(json!({ "leaf": leaf })).expect("decodes");
    json_of(&app.scope(async || list.run().await).await.expect("listed"))
}

/// `page` with every id and leaf replaced by its name in `names`, which does not depend on the
/// database.
///
/// # Panics
///
/// Panics on an id that is not in `names`.
fn normalised(mut page: Value, names: &Names) -> Value {
    for item in page["items"].as_array_mut().expect("items") {
        for field in ["id", "leaf"] {
            let id = item[field].as_str().expect("an id");
            let name = names
                .get(id)
                .unwrap_or_else(|| panic!("an unknown {field} {id}"));
            item[field] = json!(name);
        }
    }
    page
}

#[laravel::test]
async fn ac_variant_09_the_variant_list_is_the_same_on_postgres_and_sqlite() {
    oxleaf::testing::skip_unless_db!(Db::Postgres);
    let mut outputs = Vec::new();
    for db in [Db::Sqlite, Db::Postgres] {
        let app = fixture::builder(fixture::configure).db(db).build().await;
        let names = same_calls(&app).await;
        let mut lists = Vec::new();
        for input in [
            json!({}),
            json!({ "sort": "sku" }),
            json!({ "sort": "-updated_at" }),
            json!({ "q": "HO-", "sellable": true }),
        ] {
            lists.push(normalised(variant_list(&app, input).await, &names));
        }
        outputs.push(lists);
    }

    assert_eq!(outputs[0], outputs[1]);
}

#[laravel::test]
async fn the_variant_list_sorts_by_position_sku_and_last_change() {
    let app = fixture::catalog().await;
    same_calls(&app).await;

    let by_position = variant_list(&app, json!({})).await;
    let by_sku = variant_list(&app, json!({ "sort": "sku" })).await;
    let by_change = variant_list(&app, json!({ "sort": "-updated_at" })).await;

    assert_eq!(
        skus(&by_position),
        ["CA-1", "HO-GREEN", "HO-RED", "ca-2", "HO-BLUE"]
    );
    assert_eq!(
        skus(&by_sku),
        ["CA-1", "HO-BLUE", "HO-GREEN", "HO-RED", "ca-2"]
    );
    assert_eq!(
        skus(&by_change),
        ["HO-BLUE", "HO-GREEN", "HO-RED", "CA-1", "ca-2"]
    );
    assert_eq!(
        (
            by_position["total"].clone(),
            by_position["page"].clone(),
            by_position["per_page"].clone()
        ),
        (json!(5), json!(1), json!(50))
    );
}

#[laravel::test]
async fn the_variant_list_filters_by_leaf_status_and_sellable() {
    let app = fixture::catalog().await;
    same_calls(&app).await;
    let hoodie = leaf(&app, "product.hoodie");

    let of_hoodie = variant_list(&app, json!({ "leaf": hoodie, "sort": "sku" })).await;
    assert_eq!(skus(&of_hoodie), ["HO-BLUE", "HO-GREEN", "HO-RED"]);
    assert_eq!(of_hoodie["total"], 3);
    assert_eq!(
        skus(&variant_list(&app, json!({ "status": "archived" })).await),
        ["CA-1"]
    );
    assert_eq!(
        skus(&variant_list(&app, json!({ "sellable": true, "sort": "sku" })).await),
        ["HO-BLUE", "HO-GREEN", "HO-RED", "ca-2"]
    );
    assert_eq!(
        skus(&variant_list(&app, json!({ "sellable": false })).await),
        ["CA-1"]
    );
}

#[laravel::test]
async fn the_variant_list_matches_a_sku_prefix_case_sensitively() {
    let app = fixture::catalog().await;
    same_calls(&app).await;

    let prefix = |q: &str| json!({ "q": q, "sort": "sku" });

    assert_eq!(
        skus(&variant_list(&app, prefix("HO-")).await),
        ["HO-BLUE", "HO-GREEN", "HO-RED"]
    );
    assert_eq!(skus(&variant_list(&app, prefix("HO-R")).await), ["HO-RED"]);
    assert_eq!(skus(&variant_list(&app, prefix("CA")).await), ["CA-1"]);
    assert_eq!(skus(&variant_list(&app, prefix("ca")).await), ["ca-2"]);
    assert_eq!(
        skus(&variant_list(&app, prefix("ho-")).await),
        Vec::<String>::new()
    );
    assert_eq!(
        skus(&variant_list(&app, prefix("O-")).await),
        Vec::<String>::new()
    );
    assert_eq!(
        skus(&variant_list(&app, prefix("HO_")).await),
        Vec::<String>::new()
    );
}

#[laravel::test]
async fn the_variant_list_pages() {
    let app = fixture::catalog().await;
    same_calls(&app).await;

    let page = variant_list(&app, json!({ "sort": "sku", "page": 2, "per_page": 2 })).await;

    assert_eq!(skus(&page), ["HO-GREEN", "HO-RED"]);
    assert_eq!(
        (page["total"].clone(), page["page"].clone()),
        (json!(5), json!(2))
    );
}

#[laravel::test]
async fn a_variant_is_read_with_its_option_values_and_version() {
    let app = fixture::catalog().await;
    fixture::live_hoodie_with_variants(&app).await;
    let hoodie = leaf(&app, "product.hoodie");
    let red = id_of(&app, "HO-RED").await;
    let get: VariantGet = decode(json!({ "variant": red })).expect("decodes");

    let variant = app
        .scope(async || {
            get.run(&app.resolve::<CommerceSettings>(), Where::AnyMarket)
                .await
        })
        .await
        .expect("found");

    assert_eq!(
        json_of(&variant),
        json!({
            "id": red,
            "leaf": hoodie,
            "sku": "HO-RED",
            "status": "active",
            "leaf_state": "present",
            "tax_category": "standard",
            "stock": null,
            "sellable": true,
            "option_values": { "colour": "red" },
            "weight_g": 450,
            "length_mm": null,
            "width_mm": null,
            "height_mm": null,
            "position": 0,
            "version": 1,
            "created_at": "2026-12-01T12:00:00Z",
            "updated_at": "2026-12-01T12:00:00Z",
        })
    );
}

#[laravel::test]
async fn the_option_list_returns_the_options_of_the_leaf_with_their_values() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    option(&app, hoodie, "size", &["s", "m"]).await;
    option(&app, hoodie, "colour", &["red"]).await;

    let options = option_list(&app, hoodie).await;

    let shape: Vec<Value> = options["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|option| {
            let values: Vec<&Value> = option["values"]
                .as_array()
                .expect("values")
                .iter()
                .map(|value| &value["handle"])
                .collect();
            json!([
                option["handle"],
                option["position"],
                values,
                option["version"]
            ])
        })
        .collect();
    assert_eq!(
        shape,
        [
            json!(["size", 0, ["s", "m"], 1]),
            json!(["colour", 1, ["red"], 1])
        ]
    );
}

/// The variant `sku`, read.
async fn get(app: &TestApp, sku: &str) -> Value {
    let id = id_of(app, sku).await;
    let get: VariantGet = decode(json!({ "variant": id })).expect("decodes");
    json_of(
        &app.scope(async || {
            get.run(&app.resolve::<CommerceSettings>(), Where::AnyMarket)
                .await
        })
        .await
        .expect("found"),
    )
}

#[laravel::test]
async fn a_new_option_gives_every_variant_of_the_leaf_its_first_value() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let hoodie = leaf(&app, "product.hoodie");

    option(&app, hoodie, "size", &["m", "l"]).await;

    for sku in ["HO-RED", "HO-BLUE"] {
        let variant = get(&app, sku).await;
        assert_eq!(variant["option_values"]["size"], "m", "{sku}");
        assert_eq!(variant["version"], 2, "{sku}");
    }
}

#[laravel::test]
async fn an_option_of_a_leaf_with_one_live_variant_is_deleted_and_the_variant_loses_its_value() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let size = option(&app, hoodie, "size", &["s", "m"]).await;
    let small = variant(&app, hoodie, "HO-S", json!({ "size": "s" })).await;
    variant(&app, hoodie, "HO-M", json!({ "size": "m" })).await;
    dispatch!(
        &app,
        ArchiveVariant,
        json!({ "variant": small.id, "base_version": 1 })
    )
    .expect("archived");

    dispatch!(
        &app,
        DeleteOption,
        json!({ "option": size.id, "base_version": 1 })
    )
    .expect("deleted");

    assert_eq!(option_list(&app, hoodie).await["items"], json!([]));
    for (sku, version) in [("HO-S", 3), ("HO-M", 2)] {
        let variant = get(&app, sku).await;
        assert_eq!(variant["option_values"], json!({}), "{sku}");
        assert_eq!(variant["version"], version, "{sku}");
    }
}

#[laravel::test]
async fn an_option_delete_on_an_older_version_is_stale() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let size = option(&app, hoodie, "size", &["s"]).await;
    dispatch!(
        &app,
        UpdateOption,
        json!({ "option": size.id, "base_version": 1, "label": "Size" })
    )
    .expect("relabelled");

    let error = dispatch!(
        &app,
        DeleteOption,
        json!({ "option": size.id, "base_version": 1 })
    )
    .expect_err("stale");

    assert_eq!(error.kind, ErrorKind::StaleVersion);
    assert_eq!(error.to_json()["error"]["current_version"], 2);
}

#[laravel::test]
async fn an_option_update_relabels_adds_and_moves_values() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let size = option(&app, hoodie, "size", &["s", "m"]).await;

    let updated = dispatch!(
        &app,
        UpdateOption,
        json!({
            "option": size.id,
            "base_version": 1,
            "label": "Size",
            "values": [
                { "handle": "m", "label": "Medium" },
                { "handle": "l", "label": "Large" },
            ],
        })
    )
    .expect("updated");

    assert!(updated.changed);
    let output = json_of(&updated.output);
    assert_eq!(output["label"], "Size");
    assert_eq!(output["version"], 2);
    let values: Vec<Value> = output["values"]
        .as_array()
        .expect("values")
        .iter()
        .map(|value| json!([value["handle"], value["label"], value["position"]]))
        .collect();
    assert_eq!(
        values,
        [json!(["m", "Medium", 0]), json!(["l", "Large", 1])]
    );
}

#[laravel::test]
async fn an_option_update_moves_values_that_keep_their_labels() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let size = option(&app, hoodie, "size", &["s", "m"]).await;

    let updated = dispatch!(
        &app,
        UpdateOption,
        json!({
            "option": size.id,
            "base_version": 1,
            "values": [{ "handle": "m", "label": "m" }, { "handle": "s", "label": "s" }],
        })
    )
    .expect("updated");

    let listed = option_list(&app, hoodie).await;
    let values: Vec<Value> = listed["items"][0]["values"]
        .as_array()
        .expect("values")
        .iter()
        .map(|value| json!([value["handle"], value["position"]]))
        .collect();
    assert_eq!(values, [json!(["m", 0]), json!(["s", 1])]);
    assert_eq!(json_of(&updated.output)["version"], 2);
}

#[laravel::test]
async fn an_option_update_that_changes_nothing_is_a_no_op() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let size = option(&app, hoodie, "size", &["s"]).await;

    let outcome = dispatch!(
        &app,
        UpdateOption,
        json!({ "option": size.id, "base_version": 1, "label": "size", "values": [{ "handle": "s", "label": "s" }] })
    )
    .expect("no-op");

    assert!(!outcome.changed);
    assert_eq!(json_of(&outcome.output)["version"], 1);
}

#[laravel::test]
async fn a_value_a_variant_has_cannot_be_removed() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let size = option(&app, hoodie, "size", &["s", "m"]).await;
    variant(&app, hoodie, "HO-S", json!({ "size": "s" })).await;

    let error = dispatch!(
        &app,
        UpdateOption,
        json!({ "option": size.id, "base_version": 1, "values": [{ "handle": "m", "label": "m" }] })
    )
    .expect_err("in use");

    assert_eq!(error.kind, ErrorKind::InUse);
    assert_eq!(error.to_json()["error"]["usages"][0]["sku"], "HO-S");
}

#[laravel::test]
async fn an_option_handle_is_unique_on_its_leaf_and_its_values_are_checked() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    option(&app, hoodie, "size", &["s"]).await;

    let error = dispatch!(
        &app,
        CreateOption,
        json!({
            "leaf": hoodie,
            "handle": "size",
            "label": " ",
            "values": [{ "handle": "s", "label": "S" }, { "handle": "s", "label": "" }],
        })
    )
    .expect_err("refused");

    let paths: Vec<(Value, Value)> = problems(&error)
        .as_array()
        .expect("problems")
        .iter()
        .map(|problem| (problem["path"].clone(), problem["key"].clone()))
        .collect();
    assert_eq!(
        paths,
        [
            (json!("label"), json!("validation.required")),
            (json!("values.1.handle"), json!("validation.duplicate")),
            (json!("values.1.label"), json!("validation.required")),
            (json!("handle"), json!("commerce.handle.taken")),
        ]
    );
}

#[laravel::test]
async fn an_option_without_values_is_refused() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;

    let error = dispatch!(
        &app,
        CreateOption,
        json!({ "leaf": hoodie, "handle": "size", "label": "Size", "values": [] })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("values", "validation.required")
    );
}

#[laravel::test]
async fn option_values_name_only_options_and_values_of_the_leaf() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    option(&app, hoodie, "size", &["s"]).await;

    let error = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie, "sku": "HO-1", "option_values": { "size": "xl", "fit": "slim" } })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        json!([
            { "path": "option_values.size", "key": "commerce.option_value.unknown", "args": {}, "tier": "save" },
            { "path": "option_values.fit", "key": "commerce.option.unknown", "args": {}, "tier": "save" },
        ])
    );
}

#[laravel::test]
async fn a_measure_below_zero_is_refused() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;

    let error = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie, "sku": "HO-1", "weight_g": 0, "height_mm": -1 })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        json!([{ "path": "height_mm", "key": "validation.intMin", "args": { "min": 0 }, "tier": "save" }])
    );
}

#[laravel::test]
async fn an_update_to_the_values_of_another_variant_is_a_duplicate() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let blue = id_of(&app, "HO-BLUE").await;

    let error = dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": blue, "base_version": 1, "option_values": { "colour": "red" } })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("option_values", "commerce.variant.duplicate_combination")
    );
}

#[laravel::test]
async fn an_update_writes_the_fields_it_names_and_keeps_the_others() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let blue = id_of(&app, "HO-BLUE").await;
    dispatch!(
        &app,
        CreateOption,
        json!({ "leaf": leaf(&app, "product.hoodie"), "handle": "size", "label": "Size", "values": [{ "handle": "m", "label": "M" }, { "handle": "l", "label": "L" }] })
    )
    .expect("size");

    let updated = dispatch!(
        &app,
        UpdateVariant,
        json!({
            "variant": blue,
            "base_version": 2,
            "sku": "HO-NAVY",
            "status": "inactive",
            "option_values": { "colour": "blue", "size": "l" },
            "weight_g": null,
            "length_mm": 700,
            "width_mm": 550,
            "height_mm": 30,
        })
    )
    .expect("updated");

    let output = json_of(&updated.output);
    assert_eq!(
        (
            &output["sku"],
            &output["status"],
            &output["sellable"],
            &output["option_values"],
            &output["weight_g"],
            &output["length_mm"],
            &output["width_mm"],
            &output["height_mm"],
            &output["version"],
        ),
        (
            &json!("HO-NAVY"),
            &json!("inactive"),
            &json!(false),
            &json!({ "colour": "blue", "size": "l" }),
            &json!(null),
            &json!(700),
            &json!(550),
            &json!(30),
            &json!(3),
        )
    );
    assert_eq!(
        updated.audit.details,
        json!({
            "changed": [
                "sku", "status", "weight_g", "length_mm", "width_mm", "height_mm", "option_values",
            ],
        })
    );
}

#[laravel::test]
async fn an_update_that_changes_nothing_is_a_no_op() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let red = id_of(&app, "HO-RED").await;

    let outcome = dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": red, "base_version": 1, "sku": "HO-RED", "weight_g": 450, "option_values": { "colour": "red" } })
    )
    .expect("no-op");

    assert!(!outcome.changed);
    assert_eq!(get(&app, "HO-RED").await["version"], 1);
}

#[laravel::test]
async fn an_update_cannot_take_the_sku_of_another_variant() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let red = id_of(&app, "HO-RED").await;

    let error = dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": red, "base_version": 1, "sku": "HO-BLUE" })
    )
    .expect_err("refused");

    assert_eq!(problems(&error), one_problem("sku", "commerce.sku.taken"));
}

#[laravel::test]
async fn an_archived_variant_keeps_its_status_until_it_is_unarchived() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let red = id_of(&app, "HO-RED").await;
    dispatch!(
        &app,
        ArchiveVariant,
        json!({ "variant": red, "base_version": 1 })
    )
    .expect("archived");

    let error = dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": red, "base_version": 2, "status": "active" })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("status", "commerce.variant.archived")
    );
}

#[laravel::test]
async fn archiving_an_archived_variant_is_a_no_op() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let red = id_of(&app, "HO-RED").await;
    dispatch!(
        &app,
        ArchiveVariant,
        json!({ "variant": red, "base_version": 1 })
    )
    .expect("archived");

    let again = dispatch!(
        &app,
        ArchiveVariant,
        json!({ "variant": red, "base_version": 2 })
    )
    .expect("no-op");
    let unarchive_live = dispatch!(
        &app,
        UnarchiveVariant,
        json!({ "variant": id_of(&app, "HO-BLUE").await, "base_version": 1 })
    )
    .expect("no-op");

    assert!(!again.changed);
    assert!(!unarchive_live.changed);
    assert_eq!(get(&app, "HO-RED").await["version"], 2);
}

#[laravel::test]
async fn a_variant_whose_values_another_live_variant_has_stays_archived() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let first = variant(&app, hoodie, "HO-1", json!({})).await;
    dispatch!(
        &app,
        ArchiveVariant,
        json!({ "variant": first.id, "base_version": 1 })
    )
    .expect("archived");
    variant(&app, hoodie, "HO-2", json!({})).await;

    let error = dispatch!(
        &app,
        UnarchiveVariant,
        json!({ "variant": first.id, "base_version": 2 })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("variant", "commerce.variant.duplicate_combination")
    );
}

#[laravel::test]
async fn a_reorder_names_every_variant_of_the_leaf_once() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let hoodie = leaf(&app, "product.hoodie");
    let red = id_of(&app, "HO-RED").await;

    let blue = id_of(&app, "HO-BLUE").await;
    let unknown = "0b7c0000-0000-4000-8000-0000000000ff";

    for variants in [json!([red]), json!([red, red]), json!([red, blue, unknown])] {
        let error = dispatch!(
            &app,
            ReorderVariants,
            json!({ "leaf": hoodie, "variants": variants })
        )
        .expect_err("refused");

        assert_eq!(
            problems(&error),
            one_problem("variants", "commerce.variant.order_incomplete"),
            "{variants}"
        );
    }
}

#[laravel::test]
async fn a_reorder_to_the_stored_order_is_a_no_op() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let hoodie = leaf(&app, "product.hoodie");
    let (red, blue) = (id_of(&app, "HO-RED").await, id_of(&app, "HO-BLUE").await);

    let outcome = dispatch!(
        &app,
        ReorderVariants,
        json!({ "leaf": hoodie, "variants": [red, blue] })
    )
    .expect("no-op");

    assert!(!outcome.changed);
    assert_eq!(get(&app, "HO-RED").await["version"], 1);
}

#[laravel::test]
async fn a_missing_variant_is_not_found() {
    let app = fixture::catalog().await;
    let missing = "0b7c0000-0000-4000-8000-0000000000ff";
    let get: VariantGet = decode(json!({ "variant": missing })).expect("decodes");

    let error = app
        .scope(async || {
            get.run(&app.resolve::<CommerceSettings>(), Where::AnyMarket)
                .await
        })
        .await
        .expect_err("missing");

    assert_eq!(error.kind, ErrorKind::NotFound);
    assert_eq!(error.to_json()["error"]["resource"], "variant");
}

#[laravel::test]
async fn an_archived_variant_does_not_hold_its_combination() {
    let app = fixture::catalog().await;
    let hoodie = hoodie(&app).await;
    let first = variant(&app, hoodie, "HO-1", json!({})).await;
    dispatch!(
        &app,
        ArchiveVariant,
        json!({ "variant": first.id, "base_version": 1 })
    )
    .expect("archived");

    let second = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie, "sku": "HO-2" })
    )
    .map(|outcome| outcome.output.sku);

    assert_eq!(second, Ok("HO-2".to_owned()));
}

#[laravel::test]
async fn a_variant_of_a_trashed_leaf_is_not_sellable() {
    let app = fixture::catalog().await;
    fixture::live_hoodie_with_variants(&app).await;
    let red = id_of(&app, "HO-RED").await;
    app.scope(async || {
        laravel::db::table("commerce_variants")
            .filter(laravel::db::col("sku").eq("HO-RED"))
            .update(laravel::db::values! { leaf_state: "trashed" })
            .await
    })
    .await
    .expect("the leaf state is set");

    let sellable = variant_list(&app, json!({ "sellable": true })).await;
    let not_sellable = variant_list(&app, json!({ "sellable": false })).await;

    assert_eq!(skus(&sellable), ["HO-BLUE"]);
    assert_eq!(skus(&not_sellable), ["HO-RED"]);
    assert_eq!(not_sellable["items"][0]["id"], red);
    assert_eq!(not_sellable["items"][0]["sellable"], false);
}

/// `read` with `input`, as ada.
async fn read_as_ada(app: &TestApp, read: &str, input: Value) -> Result<Value, oxleaf::Error> {
    app.as_user("ada").read_json(read, input).await
}

/// Whether `commerce_variant_get` finds the variant `variant` sellable, on `site` when given.
async fn sellable_on(app: &TestApp, variant: &Value, site: Option<&str>) -> Value {
    let input = match site {
        Some(site) => json!({ "variant": variant, "site": site }),
        None => json!({ "variant": variant }),
    };
    read_as_ada(app, "commerce_variant_get", input)
        .await
        .expect("ada reads the variant")["sellable"]
        .clone()
}

/// Creates the variant `sku` of `product.hoodie` without option values; returns its id.
async fn hoodie_variant(app: &TestApp, sku: &str) -> Value {
    let created = dispatch!(
        app,
        CreateVariant,
        json!({ "leaf": leaf(app, "product.hoodie"), "sku": sku })
    )
    .expect("the variant is created")
    .output;
    json!(created.id)
}

#[laravel::test]
async fn ac_csell_01_a_variant_of_a_draft_leaf_is_not_sellable() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;

    let green = hoodie_variant(&app, "HO-GREEN").await;

    assert_eq!(sellable_on(&app, &green, None).await, false);
    assert_eq!(sellable_on(&app, &green, Some("demo-en")).await, false);
    let listed = read_as_ada(&app, "commerce_variant_list", json!({ "sellable": true }))
        .await
        .expect("ada lists the sellable variants");
    assert_eq!(skus(&listed), Vec::<String>::new());
}

#[laravel::test]
async fn ac_csell_05_a_variant_of_a_leaf_published_before_it_is_sellable_at_once() {
    let app = fixture::catalog().await;
    fixture::live_hoodie(&app).await;

    let green = hoodie_variant(&app, "HO-GREEN").await;

    assert_eq!(sellable_on(&app, &green, Some("demo-en")).await, true);
}

#[laravel::test]
async fn ac_csell_06_a_site_in_no_market_sells_nothing() {
    let app = fixture::catalog().await;
    fixture::hoodie_on(&app, "brand-b-en", None).await;
    fixture::publish(&app, "product.hoodie", "brand-b-en").await;
    let green = hoodie_variant(&app, "HO-GREEN").await;

    assert_eq!(sellable_on(&app, &green, None).await, false);
    assert_eq!(sellable_on(&app, &green, Some("brand-b-en")).await, false);
}

#[laravel::test]
async fn a_site_the_installation_does_not_have_is_not_found() {
    let app = fixture::catalog().await;
    fixture::live_hoodie(&app).await;
    let green = hoodie_variant(&app, "HO-GREEN").await;

    for (read, input) in [
        (
            "commerce_variant_get",
            json!({ "variant": green, "site": "demo-fr" }),
        ),
        ("commerce_variant_list", json!({ "site": "demo-fr" })),
    ] {
        let error = read_as_ada(&app, read, input).await.expect_err(read);

        assert_eq!(error.kind, ErrorKind::NotFound, "{read}");
        assert_eq!(
            (
                &error.to_json()["error"]["resource"],
                &error.to_json()["error"]["id"]
            ),
            (&json!("site"), &json!("demo-fr")),
            "{read}"
        );
    }
}

#[laravel::test]
async fn the_sellable_filter_and_member_follow_the_site() {
    let app = fixture::catalog().await;
    fixture::live_hoodie(&app).await;
    let green = hoodie_variant(&app, "HO-GREEN").await;
    let draft_cap = cap(&app).await;
    variant(&app, draft_cap, "CA-1", json!({})).await;

    let on = |site: &'static str, sellable: bool| json!({ "site": site, "sellable": sellable });
    let on_en = read_as_ada(&app, "commerce_variant_list", on("demo-en", true))
        .await
        .expect("listed on demo-en");
    let not_on_nl = read_as_ada(&app, "commerce_variant_list", on("demo-nl", false))
        .await
        .expect("listed on demo-nl");

    assert_eq!(skus(&on_en), ["HO-GREEN"]);
    assert_eq!(on_en["items"][0]["sellable"], true);
    assert_eq!(skus(&not_on_nl), ["CA-1", "HO-GREEN"]);
    assert_eq!(not_on_nl["items"][0]["sellable"], false);
    assert_eq!(sellable_on(&app, &green, Some("demo-nl")).await, false);
}

#[laravel::test]
async fn the_sellable_member_is_per_variant() {
    let app = fixture::catalog().await;
    fixture::live_hoodie(&app).await;
    let hoodie = leaf(&app, "product.hoodie");
    option(&app, hoodie, "colour", &["green", "grey"]).await;
    variant(&app, hoodie, "HO-GREEN", json!({ "colour": "green" })).await;
    dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie, "sku": "HO-GREY", "option_values": { "colour": "grey" }, "status": "inactive" })
    )
    .expect("the inactive variant is created");
    let draft_cap = cap(&app).await;
    variant(&app, draft_cap, "CA-1", json!({})).await;

    let listed = read_as_ada(
        &app,
        "commerce_variant_list",
        json!({ "site": "demo-en", "sort": "sku" }),
    )
    .await
    .expect("listed on demo-en");
    let sellable: Vec<(&str, &Value)> = listed["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| (item["sku"].as_str().expect("a sku"), &item["sellable"]))
        .collect();

    assert_eq!(
        sellable,
        [
            ("CA-1", &json!(false)),
            ("HO-GREEN", &json!(true)),
            ("HO-GREY", &json!(false)),
        ]
    );
}

#[laravel::test]
async fn a_second_variant_leaves_the_rows_of_its_leaf_to_the_sync() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;
    let hoodie = leaf(&app, "product.hoodie");
    option(&app, hoodie, "colour", &["red", "green"]).await;
    let red = json!(
        variant(&app, hoodie, "HO-RED", json!({ "colour": "red" }))
            .await
            .id
    );
    fixture::publish(&app, "product.hoodie", "demo-en").await;

    let green = json!(
        variant(&app, hoodie, "HO-GREEN", json!({ "colour": "green" }))
            .await
            .id
    );

    assert_eq!(sellable_on(&app, &red, Some("demo-en")).await, false);
    assert_eq!(sellable_on(&app, &green, Some("demo-en")).await, false);
}

/// The catalog fixture with the tax categories `reduced` and `zero`.
async fn catalog_with_tax_categories() -> TestApp {
    fixture::builder(|c| {
        fixture::configure(c);
        c.tax_category("reduced", Label::new("Reduced").with("nl", "Verlaagd"))
            .tax_category("zero", Label::new("Zero").with("nl", "Nul"));
    })
    .build()
    .await
}

#[laravel::test]
async fn ac_tax_14_an_update_sets_a_configured_tax_category_and_refuses_another() {
    let app = catalog_with_tax_categories().await;
    fixture::hoodie_with_variants(&app).await;
    let red = id_of(&app, "HO-RED").await;

    let updated = dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": red, "base_version": 1, "tax_category": "reduced" })
    )
    .expect("updated");
    let error = dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": red, "base_version": 2, "tax_category": "luxury" })
    )
    .expect_err("refused");

    let output = json_of(&updated.output);
    assert_eq!(
        (&output["tax_category"], &output["version"]),
        (&json!("reduced"), &json!(2))
    );
    assert_eq!(
        updated.audit.details,
        json!({ "changed": ["tax_category"] })
    );
    assert_eq!(get(&app, "HO-RED").await["tax_category"], "reduced");
    assert_eq!(
        problems(&error),
        one_problem("tax_category", "commerce.variant.taxCategory.unknown")
    );
}

#[laravel::test]
async fn a_variant_is_created_in_standard_or_in_the_configured_category_it_names() {
    let app = catalog_with_tax_categories().await;
    let hoodie = hoodie(&app).await;

    let cap = cap(&app).await;

    let standard = variant(&app, hoodie, "HO-RED", json!({})).await;
    let zero = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": cap, "sku": "CA-1", "tax_category": "zero" })
    )
    .expect("the variant is created")
    .output;
    let error = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": cap, "sku": "CA-2", "tax_category": "luxury" })
    )
    .expect_err("refused");

    assert_eq!(standard.tax_category, "standard");
    assert_eq!(zero.tax_category, "zero");
    assert_eq!(
        problems(&error),
        one_problem("tax_category", "commerce.variant.taxCategory.unknown")
    );
}

#[laravel::test]
async fn an_update_to_the_stored_tax_category_is_a_no_op() {
    let app = catalog_with_tax_categories().await;
    fixture::hoodie_with_variants(&app).await;
    let red = id_of(&app, "HO-RED").await;

    let outcome = dispatch!(
        &app,
        UpdateVariant,
        json!({ "variant": red, "base_version": 1, "tax_category": "standard" })
    )
    .expect("no-op");

    assert!(!outcome.changed);
    assert_eq!(get(&app, "HO-RED").await["version"], 1);
}

#[laravel::test]
async fn ac_cart_06_stock_can_be_set_kept_and_cleared_but_never_set_negative() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;
    let ada = app.as_user("ada");
    let variant = ada
        .dispatch_json(
            "commerce_variant_create",
            json!({
                "leaf": app.id("product.hoodie"), "sku": "HO-RED", "stock": 3
            }),
        )
        .await
        .expect("create with stock");
    let id = &variant["id"];
    assert_eq!(variant["stock"], 3);
    for (version, edit, stock) in [
        (1, json!({"weight_g": 450}), json!(3)),
        (2, json!({"stock": 0}), json!(0)),
        (3, json!({"stock": null}), Value::Null),
    ] {
        let mut input = edit;
        input["variant"] = id.clone();
        input["base_version"] = json!(version);
        ada.dispatch_json("commerce_variant_update", input)
            .await
            .expect("change variant");
        let read = ada
            .read_json("commerce_variant_get", json!({"variant": id}))
            .await
            .expect("get variant");
        assert_eq!(read.get("stock"), Some(&stock));
        assert_eq!(read["version"], version + 1);
    }
    let failure = ada
        .dispatch_json(
            "commerce_variant_update",
            json!({
                "variant": id, "base_version": 4, "stock": -1
            }),
        )
        .await
        .expect_err("cannot enter negative stock");
    assert_eq!(problems(&failure)[0]["path"], "stock");
    let list = ada
        .read_json("commerce_variant_list", json!({}))
        .await
        .expect("list variants");
    assert_eq!(list["items"][0]["version"], 4);
    assert_eq!(list["items"][0].get("stock"), Some(&Value::Null));
}
