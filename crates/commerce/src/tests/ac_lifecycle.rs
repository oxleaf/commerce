//! The acceptance tests of the leaf lifecycle on the `catalog` fixture: core trashes, restores,
//! purges, publishes, unpublishes and disables a leaf through its own actions, and commerce's
//! listeners make the leaf's variants follow it before core's dispatch returns.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use laravel::db::{self, col};
use laravel::event::Event;
use oxleaf::action::Action;
use oxleaf::action::events::LeafTrashed;
use oxleaf::editorial::{
    DeleteLeaf, DisableLeaf, EmptyTrash, EnableLeaf, MoveLeaf, PublishLeaf, RestoreLeaf,
    ScheduleLeaf, UnpublishLeaf,
};
use oxleaf::id::LeafId;
use oxleaf::testing::TestApp;
use oxleaf::testing::seed::By;
use serde_json::{Value, json};

use super::fixture::{self, dispatch};
use crate::catalog::variants::CreateVariant;
use crate::prices::lists::CreatePriceList;
use crate::prices::set_prices::SetPrices;
use crate::{Commerce, Market};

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
    fixture::live_hoodie_with_variants(&app).await;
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
    fixture::live_hoodie_with_variants(&app).await;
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

/// Whether `commerce_variant_get` finds the variant with the SKU `sku` sellable, on `site` when
/// given, as ada reads it.
async fn sellable_on(app: &TestApp, sku: &str, site: Option<&str>) -> Value {
    let id = fixture::variant_id(app, sku).await;
    let input = match site {
        Some(site) => json!({ "variant": id, "site": site }),
        None => json!({ "variant": id }),
    };
    app.as_user("ada")
        .read_json("commerce_variant_get", input)
        .await
        .expect("ada reads the variant")["sellable"]
        .clone()
}

/// Creates the variant `sku` of the leaf `name` without option values.
async fn variant_of(app: &TestApp, name: &str, sku: &str) {
    dispatch!(
        app,
        CreateVariant,
        json!({ "leaf": app.id(name), "sku": sku })
    )
    .expect(sku);
}

/// Core's action `action` built from `input` with the leaf `name` and the site `site`, and with
/// the working draft's version there as `base_version` when `versioned`.
async fn leaf_action<A: Action>(app: &TestApp, name: &str, site: &str, versioned: bool) -> A {
    let leaf = leaf(app, name);
    let mut input = json!({ "leaf": leaf, "site": site });
    if versioned {
        let head = app
            .storage()
            .head(leaf, site)
            .await
            .expect("the head is read")
            .expect("the leaf is on the site");
        input["base_version"] = json!(head.version.expect("a working draft"));
    }
    serde_json::from_value(input).expect("the input decodes")
}

/// Ada dispatches core's `action`, writing commerce's tables only through commerce's actions.
async fn as_ada<A: Action>(app: &TestApp, action: A) {
    app.assert_writes_in_actions::<Commerce, _>(Box::pin(app.as_user("ada").dispatch(action)))
        .await
        .expect("ada's action runs");
}

/// AC-CSELL-01 completed: the draft hoodie with the variant `HO-GREEN`.
async fn draft_hoodie_with_green(app: &TestApp) {
    fixture::hoodie(app).await;
    variant_of(app, "product.hoodie", "HO-GREEN").await;
}

/// AC-CSELL-02: ada publishes the hoodie on `demo-en` through core.
async fn publish_hoodie(app: &TestApp) {
    let publish: PublishLeaf = leaf_action(app, "product.hoodie", "demo-en", true).await;
    as_ada(app, publish).await;
}

#[laravel::test]
async fn ac_csell_02_publishing_a_leaf_makes_its_variant_sellable_on_that_site() {
    let app = fixture::catalog().await;
    draft_hoodie_with_green(&app).await;

    publish_hoodie(&app).await;

    assert_eq!(sellable_on(&app, "HO-GREEN", None).await, true);
    assert_eq!(sellable_on(&app, "HO-GREEN", Some("demo-en")).await, true);
    assert_eq!(sellable_on(&app, "HO-GREEN", Some("demo-nl")).await, false);
    let newest = newest_entry(&app).await;
    assert_eq!(
        json!([newest["code"], newest["actor"], newest["details"]["sites"]]),
        json!([
            "commerce.leaf_variants_synced",
            { "kind": "extension", "namespace": "commerce" },
            [{ "leaf": app.id("product.hoodie"), "site": "demo-en", "live": true }],
        ])
    );
}

#[laravel::test]
async fn a_scheduled_publish_makes_the_variant_sellable_when_the_scheduler_runs_it() {
    let app = fixture::catalog().await;
    draft_hoodie_with_green(&app).await;
    app.clock()
        .set("2026-12-15T09:00:00Z".parse().expect("a time"));
    let mut schedule: ScheduleLeaf = leaf_action(&app, "product.hoodie", "demo-en", true).await;
    schedule.publish_at = Some("2026-12-15T10:00:00Z".parse().expect("a time"));
    as_ada(&app, schedule).await;
    assert_eq!(sellable_on(&app, "HO-GREEN", Some("demo-en")).await, false);

    app.clock().advance(Duration::from_hours(2));
    let ran = app
        .assert_writes_in_actions::<Commerce, _>(Box::pin(app.run_scheduler()))
        .await;

    assert!(
        ran.iter()
            .any(|job| job.leaf == Some(leaf(&app, "product.hoodie"))),
        "{ran:?}"
    );
    assert_eq!(sellable_on(&app, "HO-GREEN", Some("demo-en")).await, true);
    assert_eq!(sellable_on(&app, "HO-GREEN", Some("demo-nl")).await, false);
}

#[laravel::test]
async fn ac_csell_03_unpublishing_a_leaf_makes_its_variant_unsellable_again() {
    let app = fixture::catalog().await;
    draft_hoodie_with_green(&app).await;
    publish_hoodie(&app).await;

    let unpublish: UnpublishLeaf = leaf_action(&app, "product.hoodie", "demo-en", true).await;
    as_ada(&app, unpublish).await;

    assert_eq!(sellable_on(&app, "HO-GREEN", None).await, false);
    assert_eq!(sellable_on(&app, "HO-GREEN", Some("demo-en")).await, false);
}

/// A purchasable child `product.child` of the live hoodie with the variant `CH-ONE`, both live on
/// `demo-en`.
async fn live_child_of_hoodie(app: &TestApp) {
    fixture::live_hoodie(app).await;
    app.seed()
        .leaf(
            "product.child",
            "product",
            Some("product.hoodie"),
            "demo-en",
            "child",
            json!({ "title": "Child" }),
            By::User("user.ada"),
        )
        .await;
    fixture::publish(app, "product.child", "demo-en").await;
    variant_of(app, "product.child", "CH-ONE").await;
}

/// AC-CSELL-04: ada disables the hoodie on `demo-en` through core.
async fn disable_hoodie(app: &TestApp) {
    let disable: DisableLeaf = leaf_action(app, "product.hoodie", "demo-en", false).await;
    as_ada(app, disable).await;
}

#[laravel::test]
async fn ac_csell_04_disabling_a_parent_makes_the_variant_of_its_child_unsellable() {
    let app = fixture::catalog().await;
    live_child_of_hoodie(&app).await;
    assert_eq!(sellable_on(&app, "CH-ONE", Some("demo-en")).await, true);

    disable_hoodie(&app).await;

    assert_eq!(sellable_on(&app, "CH-ONE", Some("demo-en")).await, false);
}

#[laravel::test]
async fn enabling_a_parent_again_makes_the_variant_of_its_child_sellable_again() {
    let app = fixture::catalog().await;
    live_child_of_hoodie(&app).await;
    disable_hoodie(&app).await;

    let enable: EnableLeaf = leaf_action(&app, "product.hoodie", "demo-en", false).await;
    as_ada(&app, enable).await;

    assert_eq!(sellable_on(&app, "CH-ONE", Some("demo-en")).await, true);
}

#[laravel::test]
async fn ac_csell_10_restoring_a_child_under_a_disabled_parent_leaves_its_variant_unsellable() {
    let app = fixture::catalog().await;
    live_child_of_hoodie(&app).await;
    as_ada(
        &app,
        DeleteLeaf {
            leaf: leaf(&app, "product.child"),
        },
    )
    .await;
    disable_hoodie(&app).await;

    as_ada(
        &app,
        RestoreLeaf {
            leaf: leaf(&app, "product.child"),
        },
    )
    .await;

    assert_eq!(
        json!([
            variant(&app, "CH-ONE").await["leaf_state"],
            sellable_on(&app, "CH-ONE", Some("demo-en")).await
        ]),
        json!(["present", false])
    );
}

#[laravel::test]
async fn ac_csell_11_moving_a_leaf_out_from_under_a_disabled_parent_makes_its_variant_sellable() {
    let app = fixture::catalog().await;
    live_child_of_hoodie(&app).await;
    as_ada(
        &app,
        DeleteLeaf {
            leaf: leaf(&app, "product.child"),
        },
    )
    .await;
    disable_hoodie(&app).await;
    as_ada(
        &app,
        RestoreLeaf {
            leaf: leaf(&app, "product.child"),
        },
    )
    .await;

    as_ada(
        &app,
        MoveLeaf {
            leaf: leaf(&app, "product.child"),
            parent: None,
            position: None,
        },
    )
    .await;

    assert_eq!(sellable_on(&app, "CH-ONE", Some("demo-en")).await, true);
}

#[laravel::test]
async fn ac_csell_08_the_sync_command_restores_missed_rows_once() {
    let app = fixture::catalog().await;
    fixture::live_hoodie_with_variants(&app).await;
    app.scope(async || db::table("commerce_leaf_sites").delete().await)
        .await
        .expect("the rows are deleted");
    assert_eq!(sellable_on(&app, "HO-RED", Some("demo-en")).await, false);

    let first = app
        .assert_writes_in_actions::<Commerce, _>(app.command(&["commerce:variants-sync"]))
        .await;
    let sellable_after_first = sellable_on(&app, "HO-RED", Some("demo-en")).await;
    let entry = newest_entry(&app).await;
    let second = app
        .assert_writes_in_actions::<Commerce, _>(app.command(&["commerce:variants-sync"]))
        .await;

    assert_eq!(first.exit_code, 0, "{first:?}");
    assert!(
        first.stderr.contains("Synced 0 variants and 2 leaf sites."),
        "{first:?}"
    );
    assert_eq!(sellable_after_first, true);
    assert!(entry["seq"].as_u64().is_some(), "{entry}");
    assert_eq!(
        json!([entry["code"], entry["details"]["change"]]),
        json!(["commerce.leaf_variants_synced", "all"])
    );
    assert_eq!(second.exit_code, 0, "{second:?}");
    assert!(
        second
            .stderr
            .contains("Every variant is in step with its leaf."),
        "{second:?}"
    );
    assert_eq!(newest_entry(&app).await["seq"], entry["seq"]);
}

/// The unit price and `sellable` of `commerce_price_resolve` for `HO-RED` in EUR, with `place`
/// naming the site or market, as ada reads it.
async fn red_price_at(app: &TestApp, place: Value) -> Value {
    let mut input =
        json!({ "variant": fixture::variant_id(app, "HO-RED").await, "currency": "EUR" });
    input
        .as_object_mut()
        .expect("an object")
        .extend(place.as_object().expect("an object").clone());
    let price = app
        .as_user("ada")
        .read_json("commerce_price_resolve", input)
        .await
        .expect("ada resolves the price");
    json!([price["unit_price"], price["sellable"]])
}

#[laravel::test]
async fn ac_csell_07_a_price_says_whether_the_variant_is_sellable_where_asked() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;

    let draft = red_price_at(&app, json!({ "site": "demo-en" })).await;
    publish_hoodie(&app).await;
    let on_site = red_price_at(&app, json!({ "site": "demo-en" })).await;
    let in_market = red_price_at(&app, json!({ "market": "eu" })).await;

    let eur = json!({ "amount": 1995, "currency": "EUR" });
    assert_eq!(draft, json!([eur, false]));
    assert_eq!(on_site, json!([eur, true]));
    assert_eq!(in_market, json!([eur, true]));
}

#[laravel::test]
async fn a_price_on_a_site_where_the_leaf_is_not_live_is_not_sellable() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    publish_hoodie(&app).await;

    let on_nl = red_price_at(&app, json!({ "site": "demo-nl" })).await;

    assert_eq!(on_nl, json!([{ "amount": 1995, "currency": "EUR" }, false]));
}

#[laravel::test]
async fn a_price_in_a_market_where_the_leaf_is_not_live_is_not_sellable() {
    let app = fixture::builder(|c| {
        c.purchasable::<fixture::Product>()
            .market(Market::new("en").sites(&["demo-en"]).currencies(&["EUR"]))
            .market(Market::new("nl").sites(&["demo-nl"]).currencies(&["EUR"]));
    })
    .build()
    .await;
    fixture::hoodie_with_variants(&app).await;
    let list = dispatch!(
        &app,
        CreatePriceList,
        json!({
            "handle": "retail",
            "name": "Retail",
            "kind": "default",
            "base_currency": "EUR",
            "prices_include_tax": true,
            "markets": ["en", "nl"],
        })
    )
    .expect("the list retail")
    .output;
    let red = fixture::variant_id(&app, "HO-RED").await;
    dispatch!(
        &app,
        SetPrices,
        json!({ "price_list": list.id, "prices": [{ "variant": red, "currency": "EUR", "min_quantity": 1, "amount": 1995 }] })
    )
    .expect("the price");
    publish_hoodie(&app).await;

    let in_en = red_price_at(&app, json!({ "market": "en" })).await;
    let in_nl = red_price_at(&app, json!({ "market": "nl" })).await;

    let eur = json!({ "amount": 1995, "currency": "EUR" });
    assert_eq!(in_en, json!([eur, true]));
    assert_eq!(in_nl, json!([eur, false]));
}
