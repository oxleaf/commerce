//! Acceptance tests for the variant and stock screens.

use oxleaf::ErrorKind;
use oxleaf::testing::{TestApp, seed::By};
use serde_json::{Value, json};

use super::{fixture, product_admin};

#[laravel::test]
async fn ac_padmin_06_variants_follow_the_product_search_order_and_site() {
    let app = product_admin::app().await;
    fixture::live_hoodie_with_variants(&app).await;
    let cap = cap(&app).await;
    app.as_user("ada")
        .dispatch_json(
            "commerce_variant_create",
            json!({ "leaf": cap, "sku": "HO-CAP" }),
        )
        .await
        .expect("another variant with the same SKU prefix");

    for (site, sellable) in [("demo-en", true), ("demo-nl", false)] {
        let first = variants(&app, site, "HO-", 1).await;
        let second = variants(&app, site, "HO-", 2).await;
        assert_eq!(first["total"], 2);
        assert_eq!(first["per_page"], 1);
        assert_eq!(first["items"][0]["sku"], "HO-RED");
        assert_eq!(second["items"][0]["sku"], "HO-BLUE");
        assert_eq!(first["items"][0]["sellable"], sellable);
        assert_eq!(second["items"][0]["sellable"], sellable);
    }

    let red = variants(&app, "demo-en", "HO-R", 1).await;
    assert_eq!(red["total"], 1);
    assert_eq!(red["items"][0]["sku"], "HO-RED");
}

async fn variants(app: &TestApp, site: &str, prefix: &str, page: u32) -> Value {
    app.as_user("ada")
        .read_json(
            "commerce_admin_variant_list",
            json!({
                "leaf": app.id("product.hoodie"),
                "site": site,
                "q": prefix,
                "page": page,
                "per_page": 1,
            }),
        )
        .await
        .expect("variants in the product editor")
}

#[laravel::test]
async fn ac_padmin_07_new_variants_are_active_and_untracked_on_a_draft() {
    let app = product_admin::app().await;
    fixture::hoodie(&app).await;
    let cap = cap(&app).await;
    let ada = app.as_user("ada");

    let red = ada
        .dispatch_json(
            "commerce_admin_variant_create",
            json!({
                "leaf": app.id("product.hoodie"),
                "sku": "HO-RED",
                "weight_g": null,
                "length_mm": null,
                "width_mm": null,
                "height_mm": null,
            }),
        )
        .await
        .expect("create an active variant on a draft product");
    let inactive = ada
        .dispatch_json(
            "commerce_admin_variant_create",
            json!({ "leaf": cap, "sku": "CA-1", "status": "inactive" }),
        )
        .await
        .expect("create an inactive variant");

    assert_eq!(red["status"], "active");
    assert_eq!(inactive["status"], "inactive");
    let listed = variants(&app, "demo-en", "HO-", 1).await;
    assert_eq!(listed["items"][0]["id"], red["id"]);
    assert_eq!(listed["items"][0]["sellable"], false);
    assert_eq!(listed["items"][0].get("stock"), Some(&Value::Null));
}

#[laravel::test]
async fn ac_padmin_09_variant_choices_display_codes_and_validate_each_combination() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    let ada = app.as_user("ada");
    let leaf = app.id("product.hoodie");
    let choice = |uid: &str, option: &str, value: &str| json!({ "_uid": uid, "option": option, "value": value });
    let first = "a41e6640-765e-4e31-af40-9c70cc4fb761";
    let second = "117b2a46-ea34-486a-b950-fd3c27fd0053";
    let read = variants(&app, "demo-en", "MISSING-SKU", 1).await;
    assert_eq!(read["items"], json!([]));
    assert_eq!(
        read["available"],
        "Colour (colour) — Red (red), Blue (blue)"
    );
    for (choices, path, key) in [
        (
            json!([]),
            "option_values".to_owned(),
            "commerce.admin.variant.optionRequired",
        ),
        (
            json!([choice(first, "colour", "magenta")]),
            format!("option_values.{first}.value"),
            "commerce.option_value.unknown",
        ),
        (
            json!([
                choice(first, "colour", "red"),
                choice(second, "fabric", "linen")
            ]),
            format!("option_values.{second}.option"),
            "commerce.option.unknown",
        ),
        (
            json!([
                choice(first, "colour", "red"),
                choice(second, "colour", "blue")
            ]),
            format!("option_values.{second}.option"),
            "validation.duplicate",
        ),
        (
            json!([choice(first, "colour", "red")]),
            "option_values".to_owned(),
            "commerce.variant.duplicate_combination",
        ),
    ] {
        let error = ada
            .dispatch_json(
                "commerce_admin_variant_create",
                json!({ "leaf": leaf, "sku": "HO-NEW", "option_values": choices }),
            )
            .await
            .expect_err("the invalid combination is rejected");
        assert_eq!(error.kind, ErrorKind::ValidationFailed);
        assert_eq!(error.to_json()["error"]["problems"][0]["path"], path);
        assert_eq!(error.to_json()["error"]["problems"][0]["key"], key);
    }
    fixture::green(&app).await;
    let added = ada
        .dispatch_json(
            "commerce_admin_variant_create",
            json!({
                "leaf": leaf, "sku": "HO-GREEN",
                "option_values": [choice(first, "colour", "green")],
            }),
        )
        .await
        .expect("the correctly configured variant");
    assert_eq!(added["option_values"], json!({ "colour": "green" }));
}

#[laravel::test]
async fn ac_padmin_08_variant_details_can_change_without_touching_stock_or_prices() {
    let app = product_admin::app().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    fixture::green(&app).await;
    let red = json!(fixture::variant_id(&app, "HO-RED").await);
    let current = detail(&app, &red).await;
    let ada = app.as_user("ada");
    let set = ada
        .dispatch_json(
            "commerce_variant_update",
            json!({ "variant": red, "base_version": current["version"], "stock": 9 }),
        )
        .await
        .expect("seed existing stock");

    let edited = ada
        .dispatch_json(
            "commerce_admin_variant_update",
            json!({
                "variant": red, "base_version": set["version"], "sku": "HO-GREEN",
                "status": "inactive", "tax_category": "reduced", "weight_g": 500,
                "length_mm": 80, "width_mm": 60, "height_mm": 20,
                "option_values": [{
                    "_uid": "a41e6640-765e-4e31-af40-9c70cc4fb761", "option": "colour", "value": "green"
                }]
            }),
        )
        .await
        .expect("edit variant");
    let saved = detail(&app, &red).await;
    assert_eq!(saved["sku"], "HO-GREEN");
    assert_eq!(saved["status"], "inactive");
    assert_eq!(saved["tax_category"], "reduced");
    assert_eq!(saved["stock"], "9");
    assert_eq!(saved["weight_g"], 500);
    assert_eq!(saved["length_mm"], 80);
    assert_eq!(saved["width_mm"], 60);
    assert_eq!(saved["height_mm"], 20);
    assert_eq!(saved["option_values"][0]["option"], "colour");
    assert_eq!(saved["option_values"][0]["value"], "green");
    let prices = ada
        .read_json(
            "commerce_price_list_prices",
            json!({ "price_list": retail.id, "variant": red }),
        )
        .await
        .expect("the original price tiers");
    assert_eq!(prices["total"], 2);
    assert_eq!(prices["items"][0]["amount"], 1995);
    assert_eq!(prices["items"][1]["amount"], 1750);

    for (field, invalid, path) in [
        ("sku", json!("BAD SKU"), "sku"),
        ("sku", json!("HO-BLUE"), "sku"),
        ("weight_g", json!(-10), "weight_g"),
    ] {
        let mut input = json!({
            "variant": red, "base_version": edited["version"], "status": "active",
        });
        input[field] = invalid;
        let error = ada
            .dispatch_json("commerce_admin_variant_update", input)
            .await
            .expect_err("the invalid edit is rejected");
        assert_eq!(error.kind, ErrorKind::ValidationFailed);
        assert_eq!(error.to_json()["error"]["problems"][0]["path"], path);
    }

    assert_eq!(detail(&app, &red).await, saved);
}

#[laravel::test]
async fn ac_padmin_10_archive_requires_confirmation_and_preserves_prices() {
    let app = product_admin::app().await;
    let [retail, ..] = fixture::price_lists(&app).await;
    let described = product_admin::describe(&app, "ada").await;
    let resource = described["resources"]
        .as_array()
        .expect("admin resources")
        .iter()
        .find(|resource| resource["handle"] == "commerce.variants")
        .expect("the product variants resource");
    let archive = resource["index"]["row_controls"]
        .as_array()
        .expect("variant controls")
        .iter()
        .find(|control| control["action"] == "commerce_admin_variant_archive")
        .expect("the archive control");
    assert!(archive["confirm"]["title"].is_object());
    assert_eq!(archive["confirm"]["danger"], true);

    let ada = app.as_user("ada");
    let id = json!(fixture::variant_id(&app, "HO-RED").await);
    let maximum = ada
        .dispatch_json(
            "commerce_admin_stock_update",
            json!({ "variant": id, "base_version": 1, "stock": i64::MAX.to_string() }),
        )
        .await
        .expect("record the largest possible stock");
    let archived = ada
        .dispatch_json(
            "commerce_admin_variant_archive",
            json!({ "variant": id, "base_version": maximum["version"] }),
        )
        .await
        .expect("archive the variant");
    assert_eq!(archived["status"], "archived");
    assert_eq!(archived["stock"], i64::MAX.to_string());
    let restored = ada
        .dispatch_json(
            "commerce_admin_variant_unarchive",
            json!({ "variant": id, "base_version": archived["version"] }),
        )
        .await
        .expect("restore the variant");
    assert_eq!(restored["status"], "inactive");
    assert_eq!(restored["stock"], i64::MAX.to_string());
    assert_eq!(restored["id"], id);
    let prices = ada
        .read_json(
            "commerce_price_list_prices",
            json!({ "price_list": retail.id, "variant": id }),
        )
        .await
        .expect("the variant's prices");
    assert_eq!(prices["total"], 2);
    assert_eq!(prices["items"][0]["amount"], 1995);
    assert_eq!(prices["items"][1]["amount"], 1750);
}

#[laravel::test]
async fn ac_padmin_11_stock_uses_exact_text_and_can_correct_oversold_inventory() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    let id = fixture::variant_id(&app, "HO-RED").await;
    let red = json!(id);
    let ada = app.as_user("ada");
    let initial = detail(&app, &red).await;
    assert_eq!(initial.get("stock"), Some(&Value::Null));
    let mut version = initial["version"].clone();

    for (stock, expected) in [
        ("0", json!("0")),
        ("9223372036854775807", json!("9223372036854775807")),
        ("", Value::Null),
    ] {
        let updated = ada
            .dispatch_json(
                "commerce_admin_stock_update",
                json!({ "variant": red, "base_version": version, "stock": stock }),
            )
            .await
            .expect("save valid stock");
        assert_eq!(updated.get("stock"), Some(&expected));
        version = updated["version"].clone();
        let listed = variants(&app, "demo-en", "HO-R", 1).await;
        assert_eq!(listed["items"][0].get("stock"), Some(&expected));
        assert_eq!(detail(&app, &red).await.get("stock"), Some(&expected));
    }

    for stock in ["-1", "9223372036854775808", "1.5"] {
        let error = ada
            .dispatch_json(
                "commerce_admin_stock_update",
                json!({ "variant": red, "base_version": version, "stock": stock }),
            )
            .await
            .expect_err("invalid stock");
        assert_eq!(error.kind, ErrorKind::ValidationFailed);
        assert_eq!(error.to_json()["error"]["problems"][0]["path"], "stock");
    }
    let unchanged = detail(&app, &red).await;
    assert_eq!(unchanged["version"], version);
    assert_eq!(unchanged.get("stock"), Some(&Value::Null));

    // Payment settlement can leave this balance. Seed the balance to exercise its admin editor.
    app.scope(async || {
        use laravel::db::{self, col, values};

        db::table("commerce_variants")
            .filter(col("id").eq(id))
            .update(values! { stock: -2_i64 })
            .await
            .expect("seed a balance left by an oversold order");
    })
    .await;
    let oversold = detail(&app, &red).await;
    assert_eq!(oversold["stock"], "-2");
    ada.dispatch_json(
        "commerce_admin_stock_update",
        json!({ "variant": red, "base_version": oversold["version"], "stock": "7" }),
    )
    .await
    .expect("correct the negative balance");
    assert_eq!(detail(&app, &red).await["stock"], "7");
}

#[laravel::test]
async fn ac_padmin_12_stale_edits_preserve_current_variant_and_stock_for_reload() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    let red = json!(fixture::variant_id(&app, "HO-RED").await);
    let ada = app.as_user("ada");
    let initial = detail(&app, &red).await;
    let latest = app.as_user("max")
        .dispatch_json(
            "commerce_variant_update",
            json!({ "variant": red, "base_version": initial["version"], "stock": 3, "sku": "NEW-RED" }),
        )
        .await
        .expect("another editor has changed the variant");
    for (action, mut fields) in [
        (
            "commerce_admin_variant_update",
            json!({ "sku": "OLD-FORM" }),
        ),
        ("commerce_admin_stock_update", json!({ "stock": "7" })),
    ] {
        fields["variant"] = red.clone();
        fields["base_version"] = initial["version"].clone();
        let error = ada
            .dispatch_json(action, fields)
            .await
            .expect_err("refuse a stale form");
        assert_eq!(error.kind, ErrorKind::StaleVersion);
        assert_eq!(error.to_json()["error"]["actor"]["name"], "Max Manager");
        assert_eq!(
            error.to_json()["error"]["current_version"],
            latest["version"]
        );
    }
    let reloaded = detail(&app, &red).await;
    assert_eq!(reloaded["sku"], "NEW-RED");
    assert_eq!(reloaded["version"], latest["version"]);
    assert_eq!(reloaded["stock"], "3");
}

#[laravel::test]
async fn correcting_archived_stock_does_not_restore_the_variant() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    let ada = app.as_user("ada");
    let variant = fixture::variant_id(&app, "HO-RED").await;
    let archived = ada
        .dispatch_json(
            "commerce_variant_archive",
            json!({
                "variant": variant, "base_version": 1
            }),
        )
        .await
        .unwrap();
    let description = product_admin::describe(&app, "ada").await;
    let variants = description["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["handle"] == "commerce.variants")
        .unwrap();
    let stock = variants["index"]["row_controls"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["action"] == "commerce_admin_stock_update")
        .unwrap();
    assert_eq!(stock["visible_when"], Value::Null);

    let saved = ada
        .dispatch_json(
            "commerce_admin_stock_update",
            json!({
                "variant": variant, "base_version": archived["version"], "stock": "7"
            }),
        )
        .await
        .unwrap();
    assert_eq!(saved["stock"], "7");
    let stored = detail(&app, &json!(variant)).await;
    assert_eq!(stored["stock"], "7");
    assert_eq!(stored["status"], "archived");
    assert_eq!(stored["sellable"], false);
}

#[laravel::test]
async fn a_sale_during_a_stock_edit_identifies_commerce_in_the_conflict() {
    use super::{ac_orders, payment};
    let builder = ac_orders::shop_builder("test_checkout", |c| {
        c.payment_gateways(ac_orders::EN, &["mollie"]);
    })
    .configure(|ox| {
        oxleaf::testing::ux::configure(ox);
        ox.content_type::<fixture::Product>()
            .extension::<crate::CommerceAdmin<fixture::Product>>();
    });
    let app = Box::pin(ac_orders::boot_shop(builder)).await;
    let mollie = payment::fake(&app).await;
    ac_orders::set_stock(&app, json!(3)).await;
    let variant = json!(fixture::variant_id(&app, "HO-RED").await);
    let before = detail(&app, &variant).await;
    Box::pin(payment::paid(&app, &mollie)).await;
    let error = app
        .as_user("ada")
        .dispatch_json(
            "commerce_admin_stock_update",
            json!({
                "variant": variant, "base_version": before["version"], "stock": "6"
            }),
        )
        .await
        .expect_err("the payment changed the stock");
    assert_eq!(error.kind, ErrorKind::StaleVersion);
    assert_eq!(
        error.to_json()["error"]["actor"],
        json!({"kind":"extension","namespace":"commerce"})
    );
    assert_eq!(detail(&app, &variant).await["stock"], "2");
}

async fn detail(app: &TestApp, variant: &Value) -> Value {
    app.as_user("ada")
        .read_json("commerce_admin_variant_get", json!({ "variant": variant }))
        .await
        .expect("variant detail")
}

async fn cap(app: &TestApp) -> laravel::str::Uuid {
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
    app.id("product.cap")
}
