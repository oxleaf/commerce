//! The acceptance tests of spec `catalog.md` 13 on the `catalog` fixture: core trashes, restores
//! and purges a leaf through its own actions, and commerce's listeners make the leaf's variants
//! follow it before core's dispatch returns.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use laravel::db::{self, col};
use laravel::event::Event;
use oxleaf::action::events::LeafTrashed;
use oxleaf::editorial::{DeleteLeaf, EmptyTrash, RestoreLeaf};
use oxleaf::id::LeafId;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::fixture::{self, dispatch};
use crate::Commerce;
use crate::prices::set_prices::SetPrices;

fn leaf(app: &TestApp, name: &str) -> LeafId {
    LeafId::from_uuid(app.id(name)).expect("a leaf id")
}

/// `commerce_variant_get` of the variant with the SKU `sku`, as ada reads it.
async fn variant(app: &TestApp, sku: &str) -> Value {
    let id = fixture::variant_id(app, sku).await;
    app.as_user("ada")
        .read_json("commerce_variant_get", json!({ "variant": id }))
        .await
        .expect("ada reads the variant")
}

/// The `status` and `leaf_state` of the variant with the SKU `sku`.
async fn state(app: &TestApp, sku: &str) -> Value {
    let variant = variant(app, sku).await;
    json!([variant["status"], variant["leaf_state"]])
}

/// The SKUs `commerce_variant_list` with `sellable: true` returns, by SKU.
async fn sellable(app: &TestApp) -> Vec<String> {
    let page = app
        .as_user("ada")
        .read_json(
            "commerce_variant_list",
            json!({ "sellable": true, "sort": "sku" }),
        )
        .await
        .expect("ada lists the sellable variants");
    page["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|item| item["sku"].as_str().expect("a SKU").to_owned())
        .collect()
}

/// The newest entry of the audit log.
async fn newest_entry(app: &TestApp) -> Value {
    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");
    audit["items"][0].clone()
}

/// How many price rows the variant `variant` has.
async fn price_rows(app: &TestApp, variant: laravel::str::Uuid) -> u64 {
    app.scope(async || {
        db::table("commerce_prices")
            .use_write_connection()
            .filter(col("variant_id").eq(variant))
            .count()
            .await
    })
    .await
    .expect("the price rows are counted")
}

/// AC-CLIFE-01: ada trashes the hoodie through core, writing commerce's tables only through
/// commerce's actions.
async fn trash_hoodie(app: &TestApp) {
    app.assert_writes_in_actions::<Commerce, _>(Box::pin(app.as_user("ada").dispatch(
        DeleteLeaf {
            leaf: leaf(app, "product.hoodie"),
        },
    )))
    .await
    .expect("ada trashes the hoodie");
}

#[laravel::test]
async fn ac_clife_01_trashing_a_leaf_trashes_its_variants_as_commerce() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    assert_eq!(sellable(&app).await, ["HO-BLUE", "HO-RED"]);

    trash_hoodie(&app).await;

    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            variant(&app, sku).await["leaf_state"],
            json!("trashed"),
            "{sku}"
        );
    }
    assert_eq!(sellable(&app).await, Vec::<String>::new());
    let newest = newest_entry(&app).await;
    assert_eq!(
        json!([newest["actor"], newest["code"]]),
        json!([
            { "kind": "extension", "namespace": "commerce" },
            "commerce.leaf_variants_synced",
        ])
    );
}

#[laravel::test]
async fn ac_clife_02_restoring_a_leaf_makes_its_variants_present_and_sellable_again() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    trash_hoodie(&app).await;

    app.assert_writes_in_actions::<Commerce, _>(Box::pin(app.as_user("ada").dispatch(
        RestoreLeaf {
            leaf: leaf(&app, "product.hoodie"),
        },
    )))
    .await
    .expect("ada restores the hoodie");

    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            variant(&app, sku).await["leaf_state"],
            json!("present"),
            "{sku}"
        );
    }
    assert_eq!(sellable(&app).await, ["HO-BLUE", "HO-RED"]);
}

#[laravel::test]
async fn ac_clife_03_trashing_a_parent_trashes_the_variants_of_its_child() {
    let app = fixture::catalog().await;
    fixture::hoodie_in_range(&app).await;

    app.assert_writes_in_actions::<Commerce, _>(Box::pin(app.as_user("ada").dispatch(
        DeleteLeaf {
            leaf: leaf(&app, "product.range"),
        },
    )))
    .await
    .expect("ada trashes the range");

    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            variant(&app, sku).await["leaf_state"],
            json!("trashed"),
            "{sku}"
        );
    }
}

#[laravel::test]
async fn ac_clife_04_purging_a_leaf_archives_its_variants_and_keeps_their_prices() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let retail = fixture::retail(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    dispatch!(
        &app,
        SetPrices,
        json!({
            "price_list": retail.id,
            "prices": [{ "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 1995 }],
        })
    )
    .expect("the retail price of HO-RED");
    trash_hoodie(&app).await;

    app.clock().advance(Duration::from_hours(30 * 24));
    app.assert_writes_in_actions::<Commerce, _>(Box::pin(app.run_scheduler()))
        .await;

    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            state(&app, sku).await,
            json!(["archived", "trashed"]),
            "{sku}"
        );
    }
    assert_eq!(price_rows(&app, red).await, 1);
}

#[laravel::test]
async fn emptying_the_trash_archives_the_variants_of_its_leaves() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    trash_hoodie(&app).await;

    app.assert_writes_in_actions::<Commerce, _>(Box::pin(
        app.as_user("ada").dispatch(EmptyTrash {}),
    ))
    .await
    .expect("ada empties the trash");

    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            state(&app, sku).await,
            json!(["archived", "trashed"]),
            "{sku}"
        );
    }
}

#[laravel::test]
async fn a_failed_sync_is_reported_and_the_events_later_listeners_still_run() {
    let later = Arc::new(AtomicUsize::new(0));
    let counted = later.clone();
    let (app, reports) =
        fixture::with_reports(fixture::builder(fixture::configure).events(move |events| {
            let counted = counted.clone();
            events.listen(move |_: Event<LeafTrashed>| {
                let counted = counted.clone();
                async move {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
            });
        }))
        .await;
    fixture::hoodie_with_variants(&app).await;
    app.scope(async || {
        db::query!("ALTER TABLE commerce_variants RENAME TO commerce_variants_gone")
            .statement()
            .await
    })
    .await
    .expect("the variants table is gone");

    app.as_user("ada")
        .dispatch(DeleteLeaf {
            leaf: leaf(&app, "product.hoodie"),
        })
        .await
        .expect("ada trashes the hoodie");

    assert_eq!(later.load(Ordering::SeqCst), 1);
    assert_eq!(reports.total(), 1);
}
