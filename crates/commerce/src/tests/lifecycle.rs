//! `SyncLeafVariants` (spec `catalog.md` 13) on the `catalog` fixture, run as commerce's own
//! principal after core moved a leaf into the trash, out of it or purged it: its state changes,
//! audit, idempotence, and the reconcile of descendants. Core's lifecycle events are faked here,
//! so commerce's listeners stay out of the way and each test runs the sync itself; the
//! acceptance tests through the listeners are in `ac_lifecycle`.

use std::time::Duration;

use laravel::db::{self, col};
use laravel::event::{self, EventFake};
use laravel::time::Timestamp;
use oxleaf::action::events::{LeafPurged, LeafRestored, LeafTrashed, TrashEmptied};
use oxleaf::action::{Actor, AuditTargetDraft, Outcome};
use oxleaf::audit::TargetKind;
use oxleaf::editorial::{DeleteLeaf, EmptyTrash, RestoreLeaf};
use oxleaf::id::LeafId;
use oxleaf::testing::TestApp;
use oxleaf::testing::seed::By;
use serde_json::{Value, json};

use super::fixture::{self, dispatch, run_named};
use crate::catalog::lifecycle::{SyncLeafVariants, SyncedVariants};
use crate::catalog::reads::VariantList;
use crate::catalog::variants::CreateVariant;
use crate::models::Variant;
use crate::ops::decode::decode;

/// The `catalog` fixture with core's lifecycle events faked for as long as the fake lives, so
/// commerce's listeners do not sync the variants before a test does.
async fn catalog() -> (TestApp, EventFake) {
    let app = fixture::catalog().await;
    let events = app
        .scope(async || {
            event::fake()
                .only::<LeafTrashed>()
                .only::<LeafRestored>()
                .only::<LeafPurged>()
                .only::<TrashEmptied>()
        })
        .await;
    (app, events)
}

fn leaf(app: &TestApp, name: &str) -> LeafId {
    LeafId::from_uuid(app.id(name)).expect("a leaf id")
}

/// Runs `SyncLeafVariants` with `change` as commerce's principal, as its listeners do.
async fn sync(app: &TestApp, change: Value) -> Outcome<SyncedVariants> {
    let input: SyncLeafVariants = decode(json!({ "change": change })).expect("the input decodes");
    run_named(
        app,
        Actor::Extension {
            namespace: "commerce",
        },
        "SyncLeafVariants",
        async move |cx| {
            input.validate(&cx).await?;
            input.execute(&cx).await
        },
    )
    .await
    .expect("the sync runs")
}

/// The stored row of the variant with the SKU `sku`.
async fn stored(app: &TestApp, sku: &str) -> Variant {
    let sku = sku.to_owned();
    app.scope(async || {
        Variant::query()
            .use_write_connection()
            .filter(Variant::sku.eq(sku))
            .first_or_fail()
            .await
    })
    .await
    .expect("the variant is stored")
}

/// The stored `status` and `leaf_state` of the variant with the SKU `sku`, as their wire form.
async fn state(app: &TestApp, sku: &str) -> (Value, Value) {
    let variant = stored(app, sku).await;
    (json!(variant.status), json!(variant.leaf_state))
}

/// The SKUs `commerce_variant_list` with `sellable: true` returns.
async fn sellable(app: &TestApp) -> Vec<String> {
    let list: VariantList =
        decode(json!({ "sellable": true, "sort": "sku" })).expect("the input decodes");
    let page = app
        .scope(async || list.run().await)
        .await
        .expect("the list runs");
    page.items.into_iter().map(|variant| variant.sku).collect()
}

/// The SKUs of the variants a sync changed.
fn skus(outcome: &Outcome<SyncedVariants>) -> Vec<&str> {
    outcome
        .output
        .variants
        .iter()
        .map(|variant| variant.sku.as_str())
        .collect()
}

async fn delete(app: &TestApp, name: &str) {
    app.as_user("ada")
        .dispatch(DeleteLeaf {
            leaf: leaf(app, name),
        })
        .await
        .expect("the leaf goes to the trash");
}

async fn restore(app: &TestApp, name: &str) {
    app.as_user("ada")
        .dispatch(RestoreLeaf {
            leaf: leaf(app, name),
        })
        .await
        .expect("the leaf comes back");
}

async fn empty_trash(app: &TestApp) {
    app.as_user("ada")
        .dispatch(EmptyTrash {})
        .await
        .expect("the trash is emptied");
}

/// Seeds the leaf `product.range` on `demo-en` and its child `product.child`, both purchasable,
/// and the child's variant `CH-ONE`.
async fn range_with_child(app: &TestApp) {
    app.seed()
        .leaf(
            "product.range",
            "product",
            None,
            "demo-en",
            "range",
            json!({ "title": "Range" }),
            By::User("user.ada"),
        )
        .await;
    app.seed()
        .leaf(
            "product.child",
            "product",
            Some("product.range"),
            "demo-en",
            "child",
            json!({ "title": "Child" }),
            By::User("user.ada"),
        )
        .await;
    dispatch!(
        app,
        CreateVariant,
        json!({ "leaf": app.id("product.child"), "sku": "CH-ONE" })
    )
    .expect("the child's variant");
}

/// The hoodie with its variants, trashed by core and followed by commerce.
async fn trashed_hoodie(app: &TestApp) {
    fixture::hoodie_with_variants(app).await;
    delete(app, "product.hoodie").await;
    sync(
        app,
        json!({ "kind": "trashed", "leaf": app.id("product.hoodie"), "child_count": 0 }),
    )
    .await;
}

#[laravel::test]
async fn the_variants_of_a_trashed_leaf_become_trashed_and_unsellable() {
    let (app, _events) = catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let at: Timestamp = "2026-12-11T09:00:00Z".parse().expect("a time");
    delete(&app, "product.hoodie").await;
    app.clock().set(at);

    let outcome = sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.hoodie"), "child_count": 0 }),
    )
    .await;

    assert!(outcome.changed);
    assert_eq!(skus(&outcome), ["HO-BLUE", "HO-RED"]);
    for sku in ["HO-RED", "HO-BLUE"] {
        let variant = stored(&app, sku).await;
        assert_eq!(
            (json!(variant.status), json!(variant.leaf_state)),
            (json!("active"), json!("trashed")),
            "{sku}"
        );
        assert_eq!(variant.version, 2, "{sku}");
        assert_eq!(variant.updated_at, at, "{sku}");
        assert_eq!(variant.updated_by_kind, "extension", "{sku}");
        assert_eq!(variant.updated_by_id, None, "{sku}");
    }
    assert_eq!(sellable(&app).await, Vec::<String>::new());
}

#[laravel::test]
async fn a_sync_audits_the_changed_variants_and_emits_leaf_variants_synced() {
    let (app, _events) = catalog().await;
    fixture::hoodie_with_variants(&app).await;
    delete(&app, "product.hoodie").await;
    let hoodie = app.id("product.hoodie");
    let red = fixture::variant_id(&app, "HO-RED").await;
    let blue = fixture::variant_id(&app, "HO-BLUE").await;

    let outcome = sync(
        &app,
        json!({ "kind": "trashed", "leaf": hoodie, "child_count": 0 }),
    )
    .await;

    assert!(outcome.audit_entry);
    assert_eq!(
        outcome.audit.target,
        Some(AuditTargetDraft {
            kind: TargetKind::extension("commerce.variant"),
            id: None,
            label: "HO-BLUE, HO-RED".to_owned(),
        })
    );
    assert_eq!(
        outcome.audit.details,
        json!({
            "change": "trashed",
            "leaves": [hoodie],
            "variants": [
                { "id": blue, "sku": "HO-BLUE", "status": "active", "leaf_state": "trashed" },
                { "id": red, "sku": "HO-RED", "status": "active", "leaf_state": "trashed" },
            ],
        })
    );
    let events: Vec<Value> = outcome.events.iter().map(|event| event.to_json()).collect();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event"], "LeafVariantsSynced");
    assert_eq!(events[0]["action"], "SyncLeafVariants");
    assert_eq!(
        events[0]["actor"],
        json!({ "kind": "extension", "namespace": "commerce" })
    );
    assert_eq!(events[0]["leaves"], json!([hoodie]));
    assert_eq!(events[0]["variants"], json!([blue, red]));
}

#[laravel::test]
async fn a_sync_of_one_variant_names_it_as_the_audit_target() {
    let (app, _events) = catalog().await;
    range_with_child(&app).await;
    delete(&app, "product.child").await;
    let one = fixture::variant_id(&app, "CH-ONE").await;

    let outcome = sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.child"), "child_count": 0 }),
    )
    .await;

    let target = outcome.audit.target.expect("a target");
    assert_eq!(target.id, Some(one));
    assert_eq!(target.label, "CH-ONE");
}

#[laravel::test]
async fn a_second_sync_of_the_same_change_changes_nothing() {
    let (app, _events) = catalog().await;
    trashed_hoodie(&app).await;

    let outcome = sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.hoodie"), "child_count": 0 }),
    )
    .await;

    assert!(!outcome.changed);
    assert!(!outcome.audit_entry);
    assert!(outcome.events.is_empty());
    assert_eq!(outcome.output, SyncedVariants::default());
    assert_eq!(stored(&app, "HO-RED").await.version, 2);
}

#[laravel::test]
async fn a_change_of_a_leaf_without_variants_changes_nothing() {
    let (app, _events) = catalog().await;
    fixture::hoodie(&app).await;
    range_with_child(&app).await;
    delete(&app, "product.hoodie").await;

    let outcome = sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.hoodie"), "child_count": 0 }),
    )
    .await;

    assert!(!outcome.changed);
    assert_eq!(
        state(&app, "CH-ONE").await,
        (json!("active"), json!("present"))
    );
}

#[laravel::test]
async fn the_variants_of_a_restored_leaf_become_present_and_sellable_again() {
    let (app, _events) = catalog().await;
    trashed_hoodie(&app).await;
    restore(&app, "product.hoodie").await;

    let outcome = sync(
        &app,
        json!({ "kind": "restored", "leaf": app.id("product.hoodie"), "child_count": 0 }),
    )
    .await;

    assert_eq!(skus(&outcome), ["HO-BLUE", "HO-RED"]);
    assert_eq!(outcome.audit.details["change"], "restored");
    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            state(&app, sku).await,
            (json!("active"), json!("present")),
            "{sku}"
        );
    }
    assert_eq!(sellable(&app).await, ["HO-BLUE", "HO-RED"]);
}

/// A restore that brought back no descendants (`child_count` 0) syncs only its own leaf: it does
/// not scan the other trashed variants (decided 2026-12-14).
#[laravel::test]
async fn a_restore_without_descendants_syncs_only_its_own_leaf() {
    let (app, _events) = catalog().await;
    trashed_hoodie(&app).await;
    restore(&app, "product.hoodie").await;
    range_with_child(&app).await;
    delete(&app, "product.child").await;
    sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.child"), "child_count": 0 }),
    )
    .await;
    restore(&app, "product.child").await;

    let outcome = sync(
        &app,
        json!({ "kind": "restored", "leaf": app.id("product.child"), "child_count": 0 }),
    )
    .await;

    assert_eq!(skus(&outcome), ["CH-ONE"]);
    assert_eq!(
        state(&app, "HO-RED").await,
        (json!("active"), json!("trashed"))
    );
}

#[laravel::test]
async fn the_variant_of_a_child_becomes_trashed_with_its_parent() {
    let (app, _events) = catalog().await;
    fixture::hoodie_with_variants(&app).await;
    range_with_child(&app).await;
    delete(&app, "product.range").await;

    let outcome = sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.range"), "child_count": 1 }),
    )
    .await;

    assert_eq!(skus(&outcome), ["CH-ONE"]);
    assert_eq!(
        outcome.audit.details["leaves"],
        json!([app.id("product.child")])
    );
    assert_eq!(
        state(&app, "CH-ONE").await,
        (json!("active"), json!("trashed"))
    );
    assert_eq!(
        state(&app, "HO-RED").await,
        (json!("active"), json!("present"))
    );
}

#[laravel::test]
async fn the_variants_of_a_purged_leaf_are_archived_and_keep_their_prices() {
    let (app, _events) = catalog().await;
    fixture::price_lists(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;
    let prices = async || -> usize {
        app.scope(async || {
            db::table("commerce_prices")
                .use_write_connection()
                .filter(col("variant_id").eq(red))
                .count()
                .await
        })
        .await
        .expect("the prices are counted")
        .try_into()
        .expect("a count")
    };
    let before = prices().await;
    delete(&app, "product.hoodie").await;
    sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.hoodie"), "child_count": 0 }),
    )
    .await;
    empty_trash(&app).await;

    let outcome = sync(
        &app,
        json!({ "kind": "purged", "leaves": [app.id("product.hoodie")] }),
    )
    .await;

    assert_eq!(skus(&outcome), ["HO-BLUE", "HO-RED"]);
    assert_eq!(outcome.audit.details["change"], "purged");
    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            state(&app, sku).await,
            (json!("archived"), json!("trashed")),
            "{sku}"
        );
    }
    assert_eq!(before, 4);
    assert_eq!(prices().await, before);
}

#[laravel::test]
async fn a_purge_leaves_the_variants_of_the_purged_leafs_descendants_trashed() {
    let (app, _events) = catalog().await;
    range_with_child(&app).await;
    delete(&app, "product.range").await;
    sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.range"), "child_count": 1 }),
    )
    .await;
    empty_trash(&app).await;

    let outcome = sync(
        &app,
        json!({ "kind": "purged", "leaves": [app.id("product.range")] }),
    )
    .await;

    assert!(!outcome.changed);
    assert_eq!(
        state(&app, "CH-ONE").await,
        (json!("active"), json!("trashed"))
    );
}

#[laravel::test]
async fn a_purge_leaves_the_variants_of_a_leaf_still_in_the_trash_trashed() {
    let (app, _events) = catalog().await;
    range_with_child(&app).await;
    trashed_hoodie(&app).await;
    app.clock().advance(Duration::from_hours(24));
    delete(&app, "product.child").await;
    sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.child"), "child_count": 0 }),
    )
    .await;
    app.clock().advance(Duration::from_hours(29 * 24));
    let purged: Vec<LeafId> = app
        .run_scheduler()
        .await
        .into_iter()
        .filter(|job| job.operation.as_deref() == Some("PurgeTrashItem"))
        .filter_map(|job| job.leaf)
        .collect();
    assert!(purged.contains(&leaf(&app, "product.hoodie")));
    assert!(!purged.contains(&leaf(&app, "product.child")));

    let outcome = sync(
        &app,
        json!({ "kind": "purged", "leaves": [app.id("product.hoodie")] }),
    )
    .await;

    assert_eq!(skus(&outcome), ["HO-BLUE", "HO-RED"]);
    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            state(&app, sku).await,
            (json!("archived"), json!("trashed")),
            "{sku}"
        );
    }
    assert_eq!(
        state(&app, "CH-ONE").await,
        (json!("active"), json!("trashed"))
    );
}

#[laravel::test]
async fn a_descendant_trashed_on_its_own_stays_trashed_when_its_ancestor_is_restored() {
    let (app, _events) = catalog().await;
    range_with_child(&app).await;
    delete(&app, "product.child").await;
    sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.child"), "child_count": 0 }),
    )
    .await;
    delete(&app, "product.range").await;
    restore(&app, "product.range").await;

    let outcome = sync(
        &app,
        json!({ "kind": "restored", "leaf": app.id("product.range"), "child_count": 1 }),
    )
    .await;

    assert!(!outcome.changed);
    assert_eq!(
        state(&app, "CH-ONE").await,
        (json!("active"), json!("trashed"))
    );
}

#[laravel::test]
async fn the_variants_of_a_descendant_come_back_with_their_restored_ancestor() {
    let (app, _events) = catalog().await;
    range_with_child(&app).await;
    delete(&app, "product.range").await;
    sync(
        &app,
        json!({ "kind": "trashed", "leaf": app.id("product.range"), "child_count": 1 }),
    )
    .await;
    restore(&app, "product.range").await;

    let outcome = sync(
        &app,
        json!({ "kind": "restored", "leaf": app.id("product.range"), "child_count": 1 }),
    )
    .await;

    assert_eq!(skus(&outcome), ["CH-ONE"]);
    assert_eq!(
        state(&app, "CH-ONE").await,
        (json!("active"), json!("present"))
    );
}

#[test]
fn a_change_takes_only_the_members_of_its_kind() {
    let leaf = "0b7c0000-0000-4000-8000-000000000001";

    let error = decode::<SyncLeafVariants>(json!({
        "change": { "kind": "purged", "leaf": leaf, "child_count": 0 },
    }))
    .expect_err("leaf and child_count belong to trashed and restored");

    assert_eq!(error.kind, oxleaf::action::ErrorKind::InvalidInput);
}
