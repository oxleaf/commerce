//! The Options tab through the registered Commerce operations.

use oxleaf::action::ErrorKind;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::{fixture, product_admin};

async fn colour_option(app: &TestApp) -> Value {
    let rows = app
        .as_user("ada")
        .read_json(
            "commerce_admin_option_list",
            json!({ "leaf": app.id("product.hoodie") }),
        )
        .await
        .expect("the product's options");
    let option = rows["items"][0].clone();
    assert_eq!(option["handle"], "colour");
    option
}

#[laravel::test]
async fn ac_padmin_13_options_are_scoped_and_in_order_and_assign_first_values() {
    let app = product_admin::app().await;
    fixture::hoodie_in_range(&app).await;
    let hoodie = app.id("product.hoodie");
    let range = app.id("product.range");
    let ada = app.as_user("ada");

    ada.dispatch_json(
        "commerce_admin_option_create",
        json!({
            "leaf": range,
            "handle": "material",
            "label": "Material",
            "values": [{
                "_uid": "60000000-0000-4000-8000-000000000001",
                "handle": "wool",
                "label": "Wool"
            }]
        }),
    )
    .await
    .expect("an option on another product");
    ada.dispatch_json(
        "commerce_admin_option_create",
        json!({
            "leaf": hoodie,
            "handle": "size",
            "label": "Size",
            "values": [
                { "_uid": "60000000-0000-4000-8000-000000000002", "handle": "small", "label": "Small" },
                { "_uid": "60000000-0000-4000-8000-000000000003", "handle": "large", "label": "Large" }
            ]
        }),
    )
    .await
    .expect("the size option");

    let page = ada
        .read_json(
            "commerce_admin_option_list",
            json!({ "leaf": hoodie, "page": 2, "per_page": 1 }),
        )
        .await
        .expect("the second page of the hoodie's options");
    assert_eq!(page["total"], 2);
    assert_eq!(page["page"], 2);
    assert_eq!(page["per_page"], 1);
    assert_eq!(page["items"][0]["handle"], "size");
    let values = page["items"][0]["values"].as_array().expect("form values");
    let handles: Vec<_> = values
        .iter()
        .map(|value| value["handle"].as_str().expect("value handle"))
        .collect();
    assert_eq!(handles, ["small", "large"]);

    let variants = ada
        .read_json("commerce_variant_list", json!({ "leaf": hoodie }))
        .await
        .expect("the hoodie's variants");
    let items = variants["items"].as_array().expect("variant rows");
    assert_eq!(items.len(), 2);
    assert!(
        items
            .iter()
            .all(|variant| variant["option_values"]["size"] == "small")
    );

    let standalone = ada
        .read_json("commerce_admin_option_list", json!({}))
        .await
        .expect("the standalone options page");
    assert_eq!(standalone["total"], 0);
    assert_eq!(standalone["items"], json!([]));
}

#[laravel::test]
async fn ac_padmin_14_editing_and_reordering_values_keeps_their_ids() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    let ada = app.as_user("ada");
    let option = colour_option(&app).await;
    let red = &option["values"][0]["_uid"];
    let blue = &option["values"][1]["_uid"];

    ada.dispatch_json(
        "commerce_admin_option_update",
        json!({
            "option": option["id"],
            "base_version": option["version"],
            "label": "Item colour",
            "values": [
                { "_uid": blue, "handle": "blue", "label": "Sky blue" },
                { "_uid": red, "handle": "red", "label": "Brick red" },
                { "_uid": "60000000-0000-4000-8000-000000000004", "handle": "green", "label": "Green" }
            ]
        }),
    )
    .await
    .expect("updated colours");

    let current = ada
        .read_json(
            "commerce_admin_option_get",
            json!({ "option": option["id"] }),
        )
        .await
        .expect("the option can be reloaded");
    assert_eq!(current["label"], "Item colour");
    assert_eq!(current["version"], 2);
    assert_eq!(
        current["values"][0],
        json!({ "_uid": blue, "handle": "blue", "label": "Sky blue" })
    );
    assert_eq!(
        current["values"][1],
        json!({ "_uid": red, "handle": "red", "label": "Brick red" })
    );
    assert_eq!(current["values"][2]["handle"], "green");
    assert_eq!(current["values"][2]["label"], "Green");
}

#[laravel::test]
async fn ac_padmin_15_invalid_codes_and_in_use_values_preserve_the_option() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    let ada = app.as_user("ada");
    let option = colour_option(&app).await;
    let first = &option["values"][0];
    let second = &option["values"][1];
    let second_handle = format!(
        "values.{}.handle",
        second["_uid"].as_str().expect("the list row's identity")
    );

    for (values, path, key) in [
        (
            json!([first, { "_uid": second["_uid"], "handle": "", "label": "Blue" }]),
            second_handle.as_str(),
            "commerce.handle.invalid",
        ),
        (
            json!([first, { "_uid": second["_uid"], "handle": "red", "label": "Blue" }]),
            second_handle.as_str(),
            "validation.duplicate",
        ),
        (json!([]), "values", "validation.required"),
    ] {
        let error = ada
            .dispatch_json(
                "commerce_admin_option_update",
                json!({
                    "option": option["id"],
                    "base_version": option["version"],
                    "label": "Should not be saved",
                    "values": values
                }),
            )
            .await
            .expect_err("the invalid option is refused");
        assert_eq!(error.kind, ErrorKind::ValidationFailed);
        let wire = error.to_json();
        assert_eq!(wire["error"]["problems"][0]["path"], path);
        assert_eq!(wire["error"]["problems"][0]["key"], key);
    }

    let error = ada
        .dispatch_json(
            "commerce_admin_option_update",
            json!({
                "option": option["id"],
                "base_version": option["version"],
                "label": "Should not be saved",
                "values": [first]
            }),
        )
        .await
        .expect_err("the blue variant still uses the blue value");
    assert_eq!(error.kind, ErrorKind::InUse);
    assert_eq!(error.to_json()["error"]["usages"][0]["sku"], "HO-BLUE");

    let error = ada
        .dispatch_json(
            "commerce_admin_option_create",
            json!({
                "leaf": app.id("leaf.contact"),
                "handle": "colour",
                "label": "Colour",
                "values": [first]
            }),
        )
        .await
        .expect_err("a non-purchasable leaf does not accept options");
    assert_eq!(error.kind, ErrorKind::ValidationFailed);
    assert_eq!(
        error.to_json()["error"]["problems"][0]["key"],
        "commerce.leaf.not_purchasable"
    );
    assert_eq!(colour_option(&app).await, option);
}

#[laravel::test]
async fn ac_padmin_16_deletion_confirms_checks_usage_and_refuses_stale_versions() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    let ada = app.as_user("ada");
    let option = colour_option(&app).await;
    let described = product_admin::describe(&app, "ada").await;
    let resource = described["resources"]
        .as_array()
        .expect("resources")
        .iter()
        .find(|resource| resource["handle"] == "commerce.options")
        .expect("the Options resource");
    let remove = resource["index"]["row_controls"]
        .as_array()
        .expect("row controls")
        .iter()
        .find(|control| control["action"] == "commerce_option_delete")
        .expect("the Delete option control");
    assert_eq!(remove["confirm"]["danger"], true);
    assert_eq!(remove["input"]["base_version"], json!({ "row": "version" }));

    let error = ada
        .dispatch_json(
            "commerce_option_delete",
            json!({ "option": option["id"], "base_version": option["version"] }),
        )
        .await
        .expect_err("two variants still use the option");
    assert_eq!(error.kind, ErrorKind::InUse);
    assert_eq!(error.to_json()["error"]["total"], 2);

    ada.dispatch_json(
        "commerce_admin_option_update",
        json!({
            "option": option["id"],
            "base_version": option["version"],
            "label": "Item colour",
            "values": option["values"]
        }),
    )
    .await
    .expect("an intervening option edit");
    let error = ada
        .dispatch_json(
            "commerce_option_delete",
            json!({ "option": option["id"], "base_version": option["version"] }),
        )
        .await
        .expect_err("the deletion is stale");
    assert_eq!(error.kind, ErrorKind::StaleVersion);
    assert_eq!(error.to_json()["error"]["current_version"], 2);
    let error = ada
        .dispatch_json(
            "commerce_admin_option_update",
            json!({
                "option": option["id"],
                "base_version": option["version"],
                "label": "Old colour",
                "values": option["values"]
            }),
        )
        .await
        .expect_err("the edit is stale as well");
    assert_eq!(error.kind, ErrorKind::StaleVersion);
    assert_eq!(colour_option(&app).await["label"], "Item colour");

    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    ada.dispatch_json(
        "commerce_variant_archive",
        json!({ "variant": blue, "base_version": 1 }),
    )
    .await
    .expect("the blue variant is archived");
    ada.dispatch_json(
        "commerce_option_delete",
        json!({ "option": option["id"], "base_version": 2 }),
    )
    .await
    .expect("one active variant remains");
    let rows = ada
        .read_json(
            "commerce_admin_option_list",
            json!({ "leaf": app.id("product.hoodie") }),
        )
        .await
        .expect("the Options tab reloads");
    assert_eq!(rows["items"], json!([]));
}
