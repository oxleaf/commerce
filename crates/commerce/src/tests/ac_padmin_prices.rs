//! Prices in the product editor through the registered reads and actions.

use laravel::str::Uuid;
use oxleaf::testing::TestApp;
use oxleaf::{Error, ErrorKind};
use oxleaf_commerce_pricing::PriceListId;
use serde_json::{Value, json};

use super::{fixture, product_admin};

#[laravel::test]
async fn ac_padmin_17_the_product_prices_include_visible_lists_and_fixed_currencies() {
    let app = product_admin::app().await;
    let [retail, ..] = fixture::access_content(&app).await;
    let ada = app.as_user("ada");
    let red = fixture::variant_id(&app, "HO-RED").await;
    ada.dispatch_json(
        "commerce_price_list_update",
        json!({
            "price_list": retail.id, "base_version": retail.version,
            "currencies": {
                "USD": { "mode": "derived", "rounding": { "kind": "minor" } },
                "GBP": { "mode": "fixed", "rounding": { "kind": "minor" } }
            }
        }),
    )
    .await
    .expect("offer a fixed GBP price");
    ada.dispatch_json(
        "commerce_prices_set",
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "GBP", "amount": 0 }]
        }),
    )
    .await
    .expect("set the zero price");

    let page = ada
        .read_json(
            "commerce_admin_price_list",
            json!({ "leaf": app.id("product.hoodie") }),
        )
        .await
        .expect("the product prices");
    let rows = page["items"].as_array().expect("price rows");
    let matching = |sku: &str, list: &str, currency: &str, quantity: &str| {
        rows.iter()
            .find(|row| {
                row["sku"] == sku
                    && row["list_name"] == list
                    && row["currency"] == currency
                    && row["min_quantity"] == quantity
            })
            .expect("the named product price")
    };
    assert_eq!(page["total"], 11);
    assert_eq!(matching("HO-RED", "Retail", "EUR", "10")["amount"], "17.50");
    assert_eq!(matching("HO-RED", "Retail", "GBP", "1")["amount"], "0.00");
    assert_eq!(
        matching("HO-BLUE", "Retail", "GBP", "1")["amount"],
        json!(null)
    );
    assert_eq!(
        matching("HO-RED", "Retail", "EUR", "1")["prices_include_tax"],
        true
    );
    assert_eq!(
        matching("HO-RED", "dealers", "EUR", "1")["prices_include_tax"],
        false
    );
    assert_eq!(matching("HO-RED", "acme", "EUR", "1")["amount"], "11.00");
    assert_eq!(
        matching("HO-RED", "UK retail", "GBP", "1")["amount"],
        json!(null)
    );
    assert!(rows.iter().all(|row| row["currency"] != "USD"));
}

#[laravel::test]
async fn ac_padmin_18_price_visibility_and_management_follow_all_list_sites() {
    let app = product_admin::app().await;
    let [retail, .., uk] = fixture::access_content(&app).await;
    let leaf = app.id("product.hoodie");
    let red = fixture::variant_id(&app, "HO-RED").await;
    let input = json!({ "leaf": leaf, "page": 2, "per_page": 2 });
    for who in ["sam", "vera", "max"] {
        let output = app
            .as_user(who)
            .read_json("commerce_admin_price_list", input.clone())
            .await
            .expect("the EU lists are visible");
        assert_eq!(output["total"], 7);
        assert_eq!(output["page"], 2);
        let rows = output["items"].as_array().expect("price rows");
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_ne!(row["price_list"], json!(uk.id));
            assert_eq!(row["can_manage"], who == "max");
        }
    }

    let retail_input = price_input(&app, retail.id, red, "EUR", "1", "3,50");
    let sam_error = app
        .as_user("sam")
        .dispatch_json("commerce_admin_price_set", retail_input.clone())
        .await
        .expect_err("Sam does not manage the list on the Dutch site");
    assert_eq!(sam_error.kind, ErrorKind::PermissionDenied);
    assert_eq!(sam_error.to_json()["error"]["site"], "demo-nl");
    let vera_error = app
        .as_user("vera")
        .dispatch_json(
            "commerce_admin_price_delete",
            price_key(&app, retail.id, red, "EUR", "10"),
        )
        .await
        .expect_err("a price viewer cannot delete");
    assert_eq!(vera_error.kind, ErrorKind::PermissionDenied);
    let mut other_leaf = retail_input.clone();
    other_leaf["leaf"] = json!(Uuid::new_v4());
    let other_leaf_error = app
        .as_user("max")
        .dispatch_json("commerce_admin_price_set", other_leaf)
        .await
        .expect_err("the variant belongs to a different product");
    assert!(matches!(
        other_leaf_error.kind,
        ErrorKind::NotFound | ErrorKind::ValidationFailed
    ));
    app.as_user("max")
        .dispatch_json("commerce_admin_price_set", retail_input)
        .await
        .expect("Max can manage every site of the list");
}

#[laravel::test]
async fn ac_padmin_19_decimal_prices_use_the_currency_precision_exactly() {
    let app = product_admin::app().await;
    let [retail, ..] = fixture::access_content(&app).await;
    let ada = app.as_user("ada");
    let red = fixture::variant_id(&app, "HO-RED").await;
    ada.dispatch_json(
        "commerce_price_list_update",
        json!({
            "price_list": retail.id, "base_version": retail.version,
            "currencies": { "JPY": { "mode": "fixed" }, "KWD": { "mode": "fixed" } }
        }),
    )
    .await
    .expect("offer currencies with zero and three minor-unit places");

    for (currency, text, amount) in [
        ("EUR", "14,95", 1495),
        ("EUR", "14.95", 1495),
        ("EUR", "0", 0),
        ("JPY", "123", 123),
        ("KWD", "1.235", 1235),
        ("EUR", "92233720368547758.07", i64::MAX),
    ] {
        ada.dispatch_json(
            "commerce_admin_price_set",
            price_input(&app, retail.id, red, currency, "1", text),
        )
        .await
        .expect("an exact major-unit price");
        assert_eq!(
            minor_price(&app, retail.id, red, currency, 1).await,
            json!(amount)
        );
    }
}

#[laravel::test]
async fn ac_padmin_20_invalid_amounts_and_derived_currency_cannot_be_saved() {
    let app = product_admin::app().await;
    let [retail, ..] = fixture::access_content(&app).await;
    let ada = app.as_user("ada");
    let red = fixture::variant_id(&app, "HO-RED").await;
    for text in ["1.234,56", "", "-0.01", "14.951", "92233720368547758.08"] {
        let error = ada
            .dispatch_json(
                "commerce_admin_price_set",
                price_input(&app, retail.id, red, "EUR", "1", text),
            )
            .await
            .expect_err("the amount is not a valid exact price");
        assert_problem(&error, "amount");
    }
    let unknown = ada
        .dispatch_json(
            "commerce_admin_price_set",
            price_input(&app, retail.id, red, "???", "1", "14.95"),
        )
        .await
        .expect_err("the currency is unknown");
    assert!(matches!(
        unknown.kind,
        ErrorKind::InvalidInput | ErrorKind::ValidationFailed
    ));
    let derived = ada
        .dispatch_json(
            "commerce_admin_price_set",
            price_input(&app, retail.id, red, "USD", "1", "14.95"),
        )
        .await
        .expect_err("a derived amount is never stored");
    assert_problem(&derived, "currency");
    assert_eq!(minor_price(&app, retail.id, red, "EUR", 1).await, 1995);
    assert_eq!(
        minor_price(&app, retail.id, red, "USD", 1).await,
        json!(null)
    );
}

#[laravel::test]
async fn ac_padmin_21_a_quantity_tier_changes_only_its_named_price() {
    let app = product_admin::app().await;
    let [retail, dealers, ..] = fixture::access_content(&app).await;
    let ada = app.as_user("ada");
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;
    ada.dispatch_json(
        "commerce_price_list_update",
        json!({
            "price_list": retail.id, "base_version": retail.version,
            "currencies": { "GBP": { "mode": "fixed" } }
        }),
    )
    .await
    .expect("offer a fixed GBP price");
    ada.dispatch_json(
        "commerce_prices_set",
        json!({
            "price_list": retail.id,
            "prices": [
                { "variant": blue, "currency": "EUR", "amount": 1800 },
                { "variant": red, "currency": "GBP", "amount": 1500 }
            ]
        }),
    )
    .await
    .expect("seed unaffected prices on another variant and currency");
    for text in ["12,25", "12.50"] {
        ada.dispatch_json(
            "commerce_admin_price_set",
            price_input(&app, retail.id, red, "EUR", "50", text),
        )
        .await
        .expect("set the price for 50 or more");
    }
    let error = ada
        .dispatch_json(
            "commerce_admin_price_set",
            price_input(&app, retail.id, red, "EUR", "0", "7.00"),
        )
        .await
        .expect_err("quantity tiers begin at one");
    assert_problem(&error, "min_quantity");
    assert_eq!(minor_price(&app, retail.id, red, "EUR", 50).await, 1250);
    assert_eq!(minor_price(&app, retail.id, red, "EUR", 10).await, 1750);
    assert_eq!(minor_price(&app, retail.id, red, "EUR", 1).await, 1995);
    assert_eq!(minor_price(&app, dealers.id, red, "EUR", 1).await, 1200);
    assert_eq!(minor_price(&app, retail.id, blue, "EUR", 1).await, 1800);
    assert_eq!(minor_price(&app, retail.id, red, "GBP", 1).await, 1500);
}

#[laravel::test]
async fn ac_padmin_22_a_removed_price_keeps_the_base_while_higher_tiers_remain() {
    let app = product_admin::app().await;
    let [retail, dealers, ..] = fixture::access_content(&app).await;
    let ada = app.as_user("ada");
    let red = fixture::variant_id(&app, "HO-RED").await;
    let confirm = product_admin::describe(&app, "ada")
        .await
        .get("resources")
        .and_then(Value::as_array)
        .expect("described resources")
        .iter()
        .find(|resource| resource["handle"] == "commerce.prices")
        .expect("the prices resource")["index"]["row_controls"]
        .as_array()
        .expect("price actions")
        .iter()
        .find(|control| control["action"] == "commerce_admin_price_delete")
        .expect("the delete control")["confirm"]
        .clone();
    assert!(confirm.is_object());
    let error = ada
        .dispatch_json(
            "commerce_admin_price_delete",
            price_key(&app, retail.id, red, "EUR", "1"),
        )
        .await
        .expect_err("a higher tier requires the base price");
    assert_problem(&error, "min_quantity");
    ada.dispatch_json(
        "commerce_admin_price_delete",
        price_key(&app, retail.id, red, "EUR", "10"),
    )
    .await
    .expect("remove only the selected quantity tier");
    assert_eq!(
        minor_price(&app, retail.id, red, "EUR", 10).await,
        json!(null)
    );
    assert_eq!(minor_price(&app, retail.id, red, "EUR", 1).await, 1995);
    assert_eq!(minor_price(&app, dealers.id, red, "EUR", 1).await, 1200);
}

#[laravel::test]
async fn ac_padmin_23_the_last_valid_price_save_matches_the_bulk_operation() {
    let app = product_admin::app().await;
    let [retail, ..] = fixture::access_content(&app).await;
    let ada = app.as_user("ada");
    let red = fixture::variant_id(&app, "HO-RED").await;
    let first_save = price_input(&app, retail.id, red, "EUR", "1", "19.45");
    let second_save = price_input(&app, retail.id, red, "EUR", "1", "20.05");
    ada.dispatch_json("commerce_admin_price_set", first_save)
        .await
        .expect("the first form saves");
    ada.dispatch_json(
        "commerce_prices_set",
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "EUR", "amount": 2000 }]
        }),
    )
    .await
    .expect("the bulk action saves in between");
    app.as_user("max")
        .dispatch_json("commerce_admin_price_set", second_save)
        .await
        .expect("the second form saves after the intervening writes");
    assert_eq!(minor_price(&app, retail.id, red, "EUR", 1).await, 2005);
}

#[laravel::test]
async fn price_admin_distinguishes_lists_with_the_same_name() {
    let app = product_admin::app().await;
    let [_, dealers, ..] = fixture::access_content(&app).await;
    let ada = app.as_user("ada");
    ada.dispatch_json(
        "commerce_price_list_update",
        json!({ "price_list": dealers.id, "base_version": dealers.version, "name": "Retail" }),
    )
    .await
    .expect("different lists may use the same name");
    let page = ada
        .read_json(
            "commerce_admin_price_list",
            json!({ "leaf": app.id("product.hoodie"), "q": "HO-RED" }),
        )
        .await
        .expect("the product prices");
    let rows = page["items"].as_array().expect("rows");
    for (handle, quantity) in [("retail", "1"), ("retail", "10"), ("dealers", "1")] {
        let row = rows
            .iter()
            .find(|row| {
                row["list_name"] == "Retail"
                    && row["list_handle"] == handle
                    && row["currency"] == "EUR"
                    && row["min_quantity"] == quantity
            })
            .expect("identify each list and tier independently");
        assert_eq!(
            row["title"],
            format!("HO-RED · Retail ({handle}) · EUR · {quantity}")
        );
    }

    for whom in ["ada", "noor"] {
        let resource = price_resource(&app, whom).await;
        assert_eq!(resource["title"], "title");
        let table = &resource["index"];
        assert!(
            table["columns"]
                .as_array()
                .expect("columns")
                .iter()
                .any(|column| { column["template"] == "{list_name} ({list_handle})" })
        );
        for control in table["row_controls"].as_array().expect("price controls") {
            let title = control["form"]["title"]["text"]
                .as_str()
                .or_else(|| control["confirm"]["title"]["text"].as_str())
                .expect("dialog or confirmation");
            assert!(title.contains("{list_handle}"), "{title}");
        }
    }
}

#[laravel::test]
async fn price_admin_deleting_last_tier_on_a_page_removes_only_the_disappearing_row() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let ada = app.as_user("ada");
    let red = fixture::variant_id(&app, "HO-RED").await;
    ada.dispatch_json(
        "commerce_prices_set",
        json!({ "price_list": retail.id, "prices": [
            { "variant": red, "currency": "EUR", "amount": 1995 },
            { "variant": red, "currency": "EUR", "min_quantity": 10, "amount": 1750 }
        ] }),
    )
    .await
    .expect("create a higher tier");
    let input = |page| {
        json!({
            "leaf": app.id("product.hoodie"), "q": "HO-RED", "page": page, "per_page": 1
        })
    };
    let second = ada
        .read_json("commerce_admin_price_list", input(2))
        .await
        .expect("the only tier on page two");
    assert_eq!(second["total"], 2);
    assert_eq!(second["items"][0]["min_quantity"], "10");

    let table = &price_resource(&app, "ada").await["index"];
    let deletes: Vec<_> = table["row_controls"]
        .as_array()
        .expect("price controls")
        .iter()
        .filter(|control| control["action"] == "commerce_admin_price_delete")
        .collect();
    assert_eq!(deletes.len(), 2);
    let renderings = deletes
        .iter()
        .map(|control| {
            let after = control["success"]["then"].as_str().expect("native success");
            let terms = control["visible_when"]["all"]
                .as_array()
                .expect("row state conditions");
            assert_eq!(
                control["input"]["min_quantity"],
                json!({ "row": "min_quantity" })
            );
            assert!(control["confirm"].is_object());
            (after, terms)
        })
        .collect::<Vec<_>>();
    assert!(renderings.iter().any(|(after, terms)| *after == "reload"
        && terms.contains(&json!({ "eq": [{ "row": "min_quantity" }, "1"] }))));
    assert!(
        renderings
            .iter()
            .any(|(after, terms)| *after == "remove_row"
                && terms.contains(&json!({ "ne": [{ "row": "min_quantity" }, "1"] })))
    );
    assert!(
        table["filtered_empty"]["text"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert_ne!(
        table["filtered_empty"]["text"],
        price_resource(&app, "noor").await["index"]["filtered_empty"]["text"],
    );

    for quantity in ["10", "1"] {
        ada.dispatch_json(
            "commerce_admin_price_delete",
            price_key(&app, retail.id, red, "EUR", quantity),
        )
        .await
        .expect("remove the selected tier");
        let first = ada
            .read_json("commerce_admin_price_list", input(1))
            .await
            .expect("reload the previous page or missing base price");
        assert_eq!(first["total"], 1);
        assert_eq!(
            first["items"][0]["id"]
                .as_str()
                .and_then(|id| id.rsplit(':').next()),
            Some("1")
        );
        assert_eq!(
            first["items"][0]["amount"],
            if quantity == "10" {
                json!("19.95")
            } else {
                Value::Null
            },
        );
    }
}

#[laravel::test]
async fn price_admin_permission_queries_do_not_grow_with_the_number_of_lists() {
    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    fixture::retail(&app).await;
    let queries = fixture::Queries::listen(&app).await;
    let manager = app.as_user("max");
    let shop = app.as_user("ada");
    let input = json!({ "leaf": app.id("product.hoodie"), "q": "HO-RED" });
    let read = || manager.read_json("commerce_admin_price_list", input.clone());
    read().await.expect("warm the reader");
    let (one, before) = queries.during(read).await;
    assert_eq!(one.expect("one visible list")["total"], 1);
    for handle in ["seasonal", "regional", "launch"] {
        shop.dispatch_json(
            "commerce_price_list_create",
            json!({
                "handle": handle, "name": handle, "kind": "default", "base_currency": "EUR",
                "prices_include_tax": true, "markets": ["eu"],
            }),
        )
        .await
        .expect("add a price list in the same market");
    }
    let (many, after) = queries.during(read).await;
    let many = many.expect("four visible lists");
    assert_eq!(many["total"], 4);
    assert!(
        many["items"]
            .as_array()
            .expect("price rows")
            .iter()
            .all(|row| row["can_manage"] == true)
    );
    let price_queries = |sql: &[String]| {
        sql.iter()
            .filter(|statement| statement.contains("commerce_price_list"))
            .count()
    };
    assert_eq!(price_queries(&before), price_queries(&after));
    assert_eq!(before.len(), after.len());
}

#[laravel::test]
async fn price_admin_requires_management_everywhere_for_removed_markets() {
    let app = product_admin::app().await;
    let [retail, dealers, _, uk] = fixture::access_content(&app).await;
    super::ac_access::on_a_removed_market(
        &app,
        &json!({ "id": retail.id }),
        &json!({ "id": uk.id }),
    )
    .await;
    let manager = app.as_user("reader-manager");
    let input = json!({ "leaf": app.id("product.hoodie"), "q": "HO-RED" });
    let page = manager
        .read_json("commerce_admin_price_list", input)
        .await
        .expect("someone who can view every site can still see the list");
    let rows = page["items"].as_array().expect("price rows");
    let can_manage = |list: PriceListId| {
        rows.iter()
            .find(|row| row["price_list"] == json!(list))
            .expect("the list is viewable")["can_manage"]
            .clone()
    };
    assert_eq!(can_manage(retail.id), false);
    assert_eq!(can_manage(uk.id), false);
    assert_eq!(can_manage(dealers.id), true);

    let red = fixture::variant_id(&app, "HO-RED").await;
    let error = manager
        .dispatch_json(
            "commerce_admin_price_set",
            price_input(&app, retail.id, red, "EUR", "1", "3,50"),
        )
        .await
        .expect_err("the removed market requires management on every site");
    assert_eq!(error.kind, ErrorKind::PermissionDenied);
    assert_eq!(error.to_json()["error"]["site"], "brand-b-en");
}

async fn price_resource(app: &TestApp, user: &str) -> Value {
    product_admin::describe(app, user).await["resources"]
        .as_array()
        .expect("described resources")
        .iter()
        .find(|resource| resource["handle"] == "commerce.prices")
        .expect("the prices resource")
        .clone()
}

fn price_key(
    app: &TestApp,
    list: PriceListId,
    variant: Uuid,
    currency: &str,
    quantity: &str,
) -> Value {
    json!({
        "leaf": app.id("product.hoodie"),
        "price_list": list,
        "variant": variant,
        "currency": currency,
        "min_quantity": quantity
    })
}

fn price_input(
    app: &TestApp,
    list: PriceListId,
    variant: Uuid,
    currency: &str,
    quantity: &str,
    amount: &str,
) -> Value {
    let mut input = price_key(app, list, variant, currency, quantity);
    input["amount"] = json!(amount);
    input
}

async fn minor_price(
    app: &TestApp,
    list: PriceListId,
    variant: Uuid,
    currency: &str,
    quantity: i64,
) -> Value {
    let page = app
        .as_user("ada")
        .read_json(
            "commerce_price_list_prices",
            json!({ "price_list": list, "variant": variant, "currency": currency }),
        )
        .await
        .expect("the canonical stored prices");
    page["items"]
        .as_array()
        .expect("the canonical price rows")
        .iter()
        .find(|price| price["min_quantity"] == quantity)
        .map_or(Value::Null, |price| price["amount"].clone())
}

fn assert_problem(error: &Error, path: &str) {
    assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
    let body = error.to_json();
    let problems = body["error"]["problems"]
        .as_array()
        .expect("validation problems");
    assert!(
        problems.iter().any(|problem| problem["path"] == path),
        "{error:?}"
    );
}
