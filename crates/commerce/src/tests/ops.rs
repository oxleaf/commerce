//! The shared parts of the operations on the `catalog` fixture: the purchasable-leaf check, the
//! errors of a write that lost a race with a concurrent one, and the input schemas of the fields
//! `null` clears.

use laravel::db::{self, col, values};
use laravel::time::Timestamp;
use oxleaf::action::{Actor, ErrorKind, EventMeta, Source};
use oxleaf::id::{LeafId, UserId};
use oxleaf::storage::Version;
use oxleaf::testing::TestApp;
use oxleaf::testing::seed::By;
use serde_json::json;

use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde_json::Value;

use super::fixture::{self, run_op, run_op_as};
use crate::catalog::variants::UpdateVariant;
use crate::catalog::{SKU_INDEX, taken_or_failed};
use crate::customers::companies::UpdateCompany;
use crate::customers::groups::UpdateCustomerGroup;
use crate::messages;
use crate::ops::decode::non_nullable;
use crate::ops::errors::{internal, problem, validation_failed};
use crate::ops::input::lost_race;
use crate::ops::leaves::purchasable_leaf;
use crate::prices::lists::UpdatePriceList;
use crate::prices::set_prices::SetPrices;

fn leaf(app: &TestApp, name: &str) -> LeafId {
    LeafId::from_uuid(app.id(name)).expect("a leaf id")
}

#[laravel::test]
async fn a_leaf_of_a_purchasable_type_can_have_variants() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;
    let hoodie = leaf(&app, "product.hoodie");

    let found = run_op(&app, async |cx| {
        purchasable_leaf(&cx, hoodie)
            .await
            .map(|check| check.problem)
    })
    .await;

    assert_eq!(found, Ok(None));
}

#[laravel::test]
async fn a_leaf_of_another_type_is_not_purchasable() {
    let app = fixture::catalog().await;
    let contact = leaf(&app, "leaf.contact");

    let found = run_op(&app, async |cx| {
        purchasable_leaf(&cx, contact)
            .await
            .map(|check| check.problem)
    })
    .await;

    assert_eq!(
        found,
        Ok(Some(problem("leaf", "commerce.leaf.not_purchasable")))
    );
}

#[laravel::test]
async fn a_trashed_leaf_cannot_have_variants() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;
    app.seed()
        .trash_leaf("product.hoodie", By::User("user.ada"))
        .await;
    let hoodie = leaf(&app, "product.hoodie");

    let found = run_op(&app, async |cx| {
        purchasable_leaf(&cx, hoodie)
            .await
            .map(|check| check.problem)
    })
    .await;

    assert_eq!(found, Ok(Some(problem("leaf", "commerce.leaf.trashed"))));
}

#[laravel::test]
async fn a_leaf_trashed_in_the_callers_transaction_is_trashed() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;
    let hoodie = leaf(&app, "product.hoodie");
    let id = hoodie.as_uuid();

    let found = run_op(&app, async |cx| {
        db::query!("UPDATE oxleaf_leaves SET trashed_in = {id} WHERE id = {id}")
            .update()
            .await
            .map_err(internal)?;
        purchasable_leaf(&cx, hoodie)
            .await
            .map(|check| check.problem)
    })
    .await;

    assert_eq!(found, Ok(Some(problem("leaf", "commerce.leaf.trashed"))));
}

#[laravel::test]
async fn a_leaf_no_site_has_is_not_found() {
    let app = fixture::catalog().await;
    let missing: LeafId = "0b7c0000-0000-4000-8000-0000000000ff"
        .parse()
        .expect("a leaf id");

    let error = run_op(&app, async |cx| purchasable_leaf(&cx, missing).await)
        .await
        .expect_err("no such leaf");

    assert_eq!(error.kind, ErrorKind::NotFound);
    assert_eq!(
        error.to_json()["error"],
        json!({
            "kind": "not_found",
            "message": "There is no leaf 0b7c0000-0000-4000-8000-0000000000ff.",
            "resource": "leaf",
            "id": "0b7c0000-0000-4000-8000-0000000000ff",
        })
    );
}

#[laravel::test]
async fn a_guarded_write_that_lost_a_race_is_stale_when_the_row_moved() {
    let app = fixture::catalog().await;
    let id = fixture::dealers(&app).await.id.0;
    let read = Version::new(1).expect("a version");

    let error = run_op(&app, async |_cx| {
        db::table("commerce_customer_groups")
            .filter(col("id").eq(id))
            .update(values! { version: 2 })
            .await
            .map_err(internal)?;
        Err::<(), _>(lost_race("commerce_customer_groups", "customer_group", id, read).await)
    })
    .await
    .expect_err("stale");

    assert_eq!(error.kind, ErrorKind::StaleVersion);
    assert_eq!(error.to_json()["error"]["current_version"], 2);
}

#[laravel::test]
async fn a_stale_version_names_the_actor_that_last_changed_the_record() {
    let app = fixture::catalog().await;
    let id = fixture::dealers(&app).await.id.0;
    let user = UserId::new();
    let update = |base: u64, name: &str| {
        crate::ops::decode::decode::<UpdateCustomerGroup>(json!({
            "customer_group": id,
            "base_version": base,
            "name": name,
        }))
        .expect("the input decodes")
    };
    let renamed = update(1, "Resellers");
    run_op_as(&app, Actor::User { user }, async |cx| {
        renamed.validate(&cx).await?;
        renamed.execute(&cx).await
    })
    .await
    .expect("renamed by the user");

    let stale = update(1, "Wholesale");
    let error = run_op(&app, async |cx| stale.validate(&cx).await)
        .await
        .expect_err("stale");

    assert_eq!(
        error.to_json()["error"]["actor"],
        json!({ "kind": "user", "user": user.to_string() })
    );
}

#[laravel::test]
async fn a_guarded_write_that_lost_a_race_is_not_found_when_the_row_is_gone() {
    let app = fixture::catalog().await;
    let id = fixture::dealers(&app).await.id.0;
    let read = Version::new(1).expect("a version");

    let error = run_op(&app, async |_cx| {
        db::table("commerce_customer_groups")
            .filter(col("id").eq(id))
            .delete()
            .await
            .map_err(internal)?;
        Err::<(), _>(lost_race("commerce_customer_groups", "customer_group", id, read).await)
    })
    .await
    .expect_err("gone");

    assert_eq!(error.kind, ErrorKind::NotFound);
    assert_eq!(error.to_json()["error"]["resource"], "customer_group");
}

#[laravel::test]
async fn a_sku_a_concurrent_write_took_is_taken() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;

    let error = run_op(&app, async |_cx| {
        db::table("commerce_variants")
            .filter(col("sku").eq("HO-BLUE"))
            .update(values! { sku: "HO-RED" })
            .await
            .map_err(taken_or_failed(SKU_INDEX, "sku", messages::SKU_TAKEN))
    })
    .await
    .expect_err("taken");

    assert_eq!(
        error,
        validation_failed(vec![problem("sku", messages::SKU_TAKEN)])
    );
}

#[laravel::test]
async fn a_violation_of_another_unique_index_stays_internal() {
    let app = fixture::catalog().await;
    fixture::dealers(&app).await;

    let error = run_op(&app, async |cx| {
        db::table("commerce_customer_groups")
            .insert(values! {
                id: laravel::str::Uuid::from_u128(0x0b7c_0000_0000_4000_8000_0000_0000_00aa),
                handle: "dealers",
                name: "Dealers",
                version: 1,
                created_at: cx.now,
                updated_at: cx.now,
            })
            .await
            .map_err(taken_or_failed(SKU_INDEX, "sku", messages::SKU_TAKEN))
    })
    .await
    .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::Internal);
}

/// The input schema of `T` as core generates it, before it tidies it.
fn schema_of<T: JsonSchema>() -> Value {
    Value::from(
        SchemaSettings::draft2020_12()
            .into_generator()
            .into_root_schema_for::<T>(),
    )
}

#[test]
fn every_field_that_null_clears_takes_null_in_its_input_schema() {
    let cases = [
        (
            non_nullable::<UpdateVariant>(),
            schema_of::<UpdateVariant>(),
            &["weight_g", "length_mm", "width_mm", "height_mm"][..],
        ),
        (
            non_nullable::<UpdateCompany>(),
            schema_of::<UpdateCompany>(),
            &["vat_number", "customer_group"][..],
        ),
        (
            non_nullable::<UpdatePriceList>(),
            schema_of::<UpdatePriceList>(),
            &["starts_at", "ends_at"][..],
        ),
    ];

    for (never_null, schema, clearable) in cases {
        for field in clearable {
            assert!(!never_null.iter().any(|key| key == field), "{field}");
            assert_eq!(
                schema["properties"][field]["x-oxleaf-nullable"], true,
                "{field}"
            );
        }
    }
}

#[test]
fn a_price_row_needs_its_amount_and_takes_null_to_remove_it() {
    let schema = schema_of::<SetPrices>();
    let row = &schema["$defs"]["PriceInput"];

    assert_eq!(
        row["properties"]["amount"]["type"],
        json!(["integer", "null"])
    );
    assert!(
        row["required"]
            .as_array()
            .is_some_and(|keys| keys.contains(&json!("amount"))),
        "{row}"
    );
}

#[test]
fn a_price_row_without_min_quantity_is_the_tier_from_1_in_its_input_schema() {
    let schema = schema_of::<SetPrices>();
    let row = &schema["$defs"]["PriceInput"];

    assert_eq!(row["properties"]["min_quantity"]["default"], 1, "{row}");
    assert!(
        row["required"]
            .as_array()
            .is_some_and(|keys| !keys.contains(&json!("min_quantity"))),
        "{row}"
    );
}

#[laravel::test]
async fn an_operation_builds_the_event_meta_of_its_action_actor_source_and_now() {
    let app = fixture::catalog().await;
    let at: Timestamp = "2026-12-08T16:00:00Z".parse().expect("a time");
    app.clock().set(at);
    let user = UserId::from_uuid(app.id("user.ada")).expect("a user id");

    let meta = run_op_as(&app, Actor::User { user }, async |cx| Ok(cx.event_meta()))
        .await
        .expect("the meta");

    assert_eq!(
        meta,
        EventMeta {
            action: fixture::OPERATION.to_owned(),
            actor: Actor::User { user },
            source: Source::Admin,
            at,
        }
    );
}
