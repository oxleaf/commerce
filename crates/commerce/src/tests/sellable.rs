//! Where a variant is sellable: whether a leaf is live on a site, and how its rows in
//! `commerce_leaf_sites` follow core's localizations.

use laravel::db::{self, col};
use oxleaf::editorial::{DisableLeaf, Status};
use oxleaf::id::LeafId;
use oxleaf::storage::LeafSummary;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::fixture::{self, dispatch, run_op};
use crate::catalog::sellable::{SyncedSite, write_sites};
use crate::catalog::variants::CreateVariant;

fn hoodie(app: &TestApp) -> LeafId {
    LeafId::from_uuid(app.id("product.hoodie")).expect("a leaf id")
}

/// Core's localizations of `product.hoodie`.
async fn localizations(app: &TestApp) -> Vec<LeafSummary> {
    app.storage()
        .localizations(hoodie(app))
        .await
        .expect("the hoodie's localizations")
}

/// The stored rows of `product.hoodie` as `(site, live)`, by site.
async fn rows(app: &TestApp) -> Vec<(String, bool)> {
    let leaf = app.id("product.hoodie");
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

fn synced(app: &TestApp, site: &str, live: bool) -> SyncedSite {
    SyncedSite {
        leaf: hoodie(app),
        site: site.to_owned(),
        live,
    }
}

#[laravel::test]
async fn only_the_rows_that_differ_from_core_are_written() {
    let app = fixture::catalog().await;
    fixture::hoodie(&app).await;
    let leaf = hoodie(&app);
    let draft = localizations(&app).await;

    let first = run_op(&app, async |cx| write_sites(&cx, leaf, &draft, None).await).await;
    let again = run_op(&app, async |cx| write_sites(&cx, leaf, &draft, None).await).await;
    fixture::publish(&app, "product.hoodie", "demo-en").await;
    let live = localizations(&app).await;
    let published = run_op(&app, async |cx| write_sites(&cx, leaf, &live, None).await).await;

    assert_eq!(
        first,
        Ok(vec![
            synced(&app, "demo-en", false),
            synced(&app, "demo-nl", false)
        ])
    );
    assert_eq!(again, Ok(vec![]));
    assert_eq!(published, Ok(vec![synced(&app, "demo-en", true)]));
    assert_eq!(
        rows(&app).await,
        [("demo-en".to_owned(), true), ("demo-nl".to_owned(), false)]
    );
}

#[laravel::test]
async fn a_write_for_one_site_leaves_the_others() {
    let app = fixture::catalog().await;
    fixture::live_hoodie(&app).await;
    let leaf = hoodie(&app);
    let live = localizations(&app).await;

    let written = run_op(&app, async |cx| {
        write_sites(&cx, leaf, &live, Some("demo-nl")).await
    })
    .await;

    assert_eq!(written, Ok(vec![synced(&app, "demo-nl", false)]));
    assert_eq!(rows(&app).await, [("demo-nl".to_owned(), false)]);
}

#[laravel::test]
async fn a_leaf_with_a_live_version_that_is_disabled_on_a_site_is_not_live_there() {
    let app = fixture::catalog().await;
    fixture::live_hoodie(&app).await;
    let disable: DisableLeaf =
        serde_json::from_value(json!({ "leaf": hoodie(&app), "site": "demo-en" }))
            .expect("the input decodes");
    app.as_user("ada")
        .dispatch(disable)
        .await
        .expect("ada disables the hoodie on demo-en");
    let disabled = localizations(&app).await;
    assert_eq!(
        (
            disabled[0].site.as_str(),
            disabled[0].status,
            disabled[0].has_live
        ),
        ("demo-en", Status::Disabled, true)
    );

    let created = dispatch!(
        &app,
        CreateVariant,
        json!({ "leaf": hoodie(&app), "sku": "HO-GREEN" })
    )
    .expect("the variant is created");

    let output: Value = serde_json::to_value(&created.output).expect("serializes");
    assert_eq!(output["sellable"], false);
    assert_eq!(
        rows(&app).await,
        [("demo-en".to_owned(), false), ("demo-nl".to_owned(), false)]
    );
}
