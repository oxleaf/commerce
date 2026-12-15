//! `SyncLeafVariants` on the `catalog` fixture, run as commerce's own principal after core moved a
//! leaf into the trash, out of it, purged it or changed where it is live: its state changes and
//! rows of `commerce_leaf_sites`, audit, idempotence, and the reconcile of descendants. Core's
//! lifecycle events are faked here, so commerce's listeners stay out of the way and each test runs
//! the sync itself; the acceptance tests through the listeners are in `ac_lifecycle`.

use std::time::Duration;

use laravel::db::{self, col};
use laravel::event::{self, EventFake};
use laravel::time::Timestamp;
use oxleaf::action::events::{
    LeafDisabled, LeafEnabled, LeafPublished, LeafPurged, LeafRestored, LeafTrashed,
    LeafUnpublished, TrashEmptied,
};
use oxleaf::action::{Actor, AuditTargetDraft, Outcome};
use oxleaf::audit::TargetKind;
use oxleaf::editorial::{DeleteLeaf, EmptyTrash, RestoreLeaf, ScheduleLeaf, Status};
use oxleaf::id::LeafId;
use oxleaf::testing::TestApp;
use oxleaf::testing::seed::By;
use serde_json::{Value, json};

use super::fixture::{self, dispatch, run_named};
use crate::catalog::lifecycle::{SyncLeafVariants, SyncedVariants};
use crate::catalog::reads::VariantList;
use crate::catalog::sellable::SyncedSite;
use crate::catalog::sellable::Where;
use crate::catalog::variants::CreateVariant;
use crate::markets::CommerceSettings;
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
                .only::<LeafPublished>()
                .only::<LeafUnpublished>()
                .only::<LeafEnabled>()
                .only::<LeafDisabled>()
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
        .scope(async || {
            list.run(&app.resolve::<CommerceSettings>(), Where::AnyMarket)
                .await
        })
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
    fixture::live_hoodie_with_variants(app).await;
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
            "sites": [],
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
/// not scan the other trashed variants.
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

/// The rows of `commerce_leaf_sites` of the leaf `name` as `(site, live)`, by site.
async fn rows(app: &TestApp, name: &str) -> Vec<(String, bool)> {
    let leaf = app.id(name);
    app.scope(async || {
        db::table("commerce_leaf_sites")
            .use_write_connection()
            .select(["site", "live"])
            .filter(col("leaf_id").eq(leaf))
            .order_by("site")
            .get()
            .await
    })
    .await
    .expect("the rows are read")
}

/// Deletes every row of `commerce_leaf_sites`, as a sync that never ran leaves them.
async fn forget_sites(app: &TestApp) {
    app.scope(async || db::table("commerce_leaf_sites").delete().await)
        .await
        .expect("the rows are deleted");
}

fn site(app: &TestApp, name: &str, site: &str, live: bool) -> SyncedSite {
    SyncedSite {
        leaf: leaf(app, name),
        site: site.to_owned(),
        live,
    }
}

#[laravel::test]
async fn a_publish_writes_only_the_row_of_its_site_and_touches_no_variant() {
    let (app, _events) = catalog().await;
    fixture::hoodie_with_variants(&app).await;
    fixture::publish(&app, "product.hoodie", "demo-en").await;
    let hoodie = app.id("product.hoodie");
    app.scope(async || {
        db::table("commerce_leaf_sites")
            .filter(col("site").eq("demo-nl"))
            .delete()
            .await
    })
    .await
    .expect("the row of demo-nl is deleted");

    let outcome = sync(
        &app,
        json!({ "kind": "published", "leaf": hoodie, "site": "demo-en" }),
    )
    .await;

    assert!(outcome.audit_entry);
    assert_eq!(
        outcome.output,
        SyncedVariants {
            variants: vec![],
            sites: vec![site(&app, "product.hoodie", "demo-en", true)],
        }
    );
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
            "change": "published",
            "leaves": [hoodie],
            "variants": [],
            "sites": [{ "leaf": hoodie, "site": "demo-en", "live": true }],
        })
    );
    let events: Vec<Value> = outcome.events.iter().map(|event| event.to_json()).collect();
    assert_eq!(events.len(), 1);
    assert_eq!(
        json!([
            events[0]["event"],
            events[0]["leaves"],
            events[0]["variants"]
        ]),
        json!(["LeafVariantsSynced", [hoodie], []])
    );
    assert_eq!(
        rows(&app, "product.hoodie").await,
        [("demo-en".to_owned(), true)]
    );
    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(stored(&app, sku).await.version, 1, "{sku}");
    }
}

#[laravel::test]
async fn a_second_sync_of_the_same_publish_changes_nothing() {
    let (app, _events) = catalog().await;
    fixture::hoodie_with_variants(&app).await;
    fixture::publish(&app, "product.hoodie", "demo-en").await;
    let change =
        json!({ "kind": "published", "leaf": app.id("product.hoodie"), "site": "demo-en" });
    sync(&app, change.clone()).await;

    let outcome = sync(&app, change).await;

    assert!(!outcome.changed);
    assert!(!outcome.audit_entry);
    assert!(outcome.events.is_empty());
    assert_eq!(outcome.output, SyncedVariants::default());
}

#[laravel::test]
async fn a_late_unpublish_writes_what_core_holds_now() {
    let (app, _events) = catalog().await;
    fixture::live_hoodie_with_variants(&app).await;

    let outcome = sync(
        &app,
        json!({ "kind": "unpublished", "leaf": app.id("product.hoodie"), "site": "demo-en" }),
    )
    .await;

    assert!(!outcome.changed);
    assert_eq!(sellable(&app).await, ["HO-BLUE", "HO-RED"]);
}

#[laravel::test]
async fn an_enable_writes_the_rows_of_the_descendants_it_cascaded_to() {
    let (app, _events) = catalog().await;
    range_with_child(&app).await;
    fixture::publish(&app, "product.range", "demo-en").await;
    fixture::publish(&app, "product.child", "demo-en").await;

    let outcome = sync(
        &app,
        json!({
            "kind": "enabled",
            "leaf": app.id("product.range"),
            "site": "demo-en",
            "cascaded": [app.id("product.child")],
        }),
    )
    .await;

    assert_eq!(
        outcome.output.sites,
        [site(&app, "product.child", "demo-en", true)]
    );
    assert_eq!(outcome.audit.details["change"], "enabled");
    let target = outcome.audit.target.expect("a target");
    assert_eq!(
        (target.id, target.label.as_str()),
        (Some(fixture::variant_id(&app, "CH-ONE").await), "CH-ONE")
    );
    assert_eq!(sellable(&app).await, ["CH-ONE"]);
}

#[laravel::test]
async fn a_live_leaf_with_a_scheduled_publish_is_live() {
    let (app, _events) = catalog().await;
    fixture::live_hoodie_with_variants(&app).await;
    let hoodie = leaf(&app, "product.hoodie");
    let head = app
        .storage()
        .head(hoodie, "demo-en")
        .await
        .expect("the head is read")
        .expect("the hoodie is on demo-en");
    let schedule: ScheduleLeaf = serde_json::from_value(json!({
        "leaf": hoodie,
        "site": "demo-en",
        "base_version": head.version.expect("a working draft"),
        "publish_at": "2099-01-01T00:00:00Z",
    }))
    .expect("the input decodes");
    app.as_user("ada")
        .dispatch(schedule)
        .await
        .expect("ada schedules a publish");
    let scheduled = app
        .storage()
        .head(hoodie, "demo-en")
        .await
        .expect("the head is read")
        .expect("the hoodie is on demo-en");
    assert_eq!(
        (scheduled.status, scheduled.has_live),
        (Status::Scheduled, true)
    );
    forget_sites(&app).await;

    let outcome = sync(&app, json!({ "kind": "all" })).await;

    assert_eq!(
        outcome.output.sites,
        [
            site(&app, "product.hoodie", "demo-en", true),
            site(&app, "product.hoodie", "demo-nl", false),
        ]
    );
    assert_eq!(sellable(&app).await, ["HO-BLUE", "HO-RED"]);
}

#[laravel::test]
async fn a_full_reconcile_sets_the_trash_state_and_the_rows_of_every_site() {
    let (app, _events) = catalog().await;
    fixture::live_hoodie_with_variants(&app).await;
    range_with_child(&app).await;
    delete(&app, "product.hoodie").await;
    forget_sites(&app).await;

    let outcome = sync(&app, json!({ "kind": "all" })).await;

    assert_eq!(skus(&outcome), ["HO-BLUE", "HO-RED"]);
    let mut sites = outcome.output.sites.clone();
    sites.sort_by(|a, b| (a.leaf.as_uuid(), &a.site).cmp(&(b.leaf.as_uuid(), &b.site)));
    let mut expected = vec![
        site(&app, "product.child", "demo-en", false),
        site(&app, "product.child", "demo-nl", false),
        site(&app, "product.hoodie", "demo-en", true),
        site(&app, "product.hoodie", "demo-nl", false),
    ];
    expected.sort_by(|a, b| (a.leaf.as_uuid(), &a.site).cmp(&(b.leaf.as_uuid(), &b.site)));
    assert_eq!(sites, expected);
    assert_eq!(outcome.audit.details["change"], "all");
    assert_eq!(
        state(&app, "HO-RED").await,
        (json!("active"), json!("trashed"))
    );
    assert_eq!(
        rows(&app, "product.hoodie").await,
        [("demo-en".to_owned(), true), ("demo-nl".to_owned(), false)]
    );
    assert_eq!(
        rows(&app, "product.child").await,
        [("demo-en".to_owned(), false), ("demo-nl".to_owned(), false)]
    );
    assert!(!sync(&app, json!({ "kind": "all" })).await.changed);
}

#[laravel::test]
async fn a_full_reconcile_brings_back_variants_whose_restore_was_missed() {
    let (app, _events) = catalog().await;
    trashed_hoodie(&app).await;
    restore(&app, "product.hoodie").await;

    let outcome = sync(&app, json!({ "kind": "all" })).await;

    assert_eq!(skus(&outcome), ["HO-BLUE", "HO-RED"]);
    assert_eq!(sellable(&app).await, ["HO-BLUE", "HO-RED"]);
}

#[laravel::test]
async fn a_full_reconcile_skips_a_leaf_core_no_longer_has_and_archives_nothing() {
    let (app, _events) = catalog().await;
    fixture::hoodie_with_variants(&app).await;
    delete(&app, "product.hoodie").await;
    empty_trash(&app).await;

    let outcome = sync(&app, json!({ "kind": "all" })).await;

    assert!(!outcome.changed);
    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            state(&app, sku).await,
            (json!("active"), json!("present")),
            "{sku}"
        );
    }
}

/// Both the trash and the purge reached commerce too late: the reconcile archives nothing, but the
/// leaf is live nowhere, so its variants are not sellable.
#[laravel::test]
async fn a_full_reconcile_of_a_leaf_core_no_longer_has_clears_its_live_rows() {
    let (app, _events) = catalog().await;
    fixture::live_hoodie_with_variants(&app).await;
    let hoodie = app.id("product.hoodie");
    delete(&app, "product.hoodie").await;
    empty_trash(&app).await;
    assert_eq!(
        rows(&app, "product.hoodie").await,
        [("demo-en".to_owned(), true), ("demo-nl".to_owned(), false)]
    );

    let outcome = sync(&app, json!({ "kind": "all" })).await;

    assert_eq!(
        outcome.output,
        SyncedVariants {
            variants: vec![],
            sites: vec![site(&app, "product.hoodie", "demo-en", false)],
        }
    );
    assert_eq!(outcome.audit.details["leaves"], json!([hoodie]));
    for sku in ["HO-RED", "HO-BLUE"] {
        assert_eq!(
            state(&app, sku).await,
            (json!("active"), json!("present")),
            "{sku}"
        );
    }
    assert_eq!(
        rows(&app, "product.hoodie").await,
        [("demo-en".to_owned(), false), ("demo-nl".to_owned(), false)]
    );
    assert_eq!(sellable(&app).await, Vec::<String>::new());
    assert!(!sync(&app, json!({ "kind": "all" })).await.changed);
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
