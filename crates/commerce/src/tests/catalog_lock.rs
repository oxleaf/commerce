//! Concurrent catalogue writes through the registered actions.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::Duration;

use laravel::{db, task};
use oxleaf::ErrorKind;
use oxleaf::action::Source;
use oxleaf::testing::{Db, current_db};
use serde_json::json;

use super::{fixture, product_admin};

#[laravel::test]
async fn simultaneous_creates_cannot_store_the_same_option_combination() {
    if current_db() != Db::Postgres {
        return;
    }

    let app = product_admin::app().await;
    fixture::hoodie_with_variants(&app).await;
    fixture::green(&app).await;
    let leaf = app.id("product.hoodie");
    let first_pid = AtomicI32::new(0);
    let second_returned = AtomicBool::new(false);
    let observer = app.database().connection().await;

    let first = app.scope(async || {
        Box::pin(db::transaction(async |tx| {
            let pid = tx
                .query("SELECT pg_backend_pid()")
                .scalar::<i32>()
                .await?
                .expect("first transaction's connection");
            let created = app
                .as_user("ada")
                .source(Source::Cli)
                .dispatch_json(
                    "commerce_variant_create",
                    json!({"leaf": leaf, "sku": "HO-GREEN", "option_values": {"colour": "green"}}),
                )
                .await
                .expect("first variant");
            first_pid.store(pid, Ordering::Release);

            // Hold the first write open until the second reaches it or returns.
            loop {
                if second_returned.load(Ordering::Acquire)
                    || observer
                        .query(
                            "SELECT EXISTS (SELECT 1 FROM pg_stat_activity \
                             WHERE $1 = ANY(pg_blocking_pids(pid)))",
                        )
                        .bind(pid)
                        .scalar::<bool>()
                        .await?
                        .expect("whether the first transaction blocks another")
                {
                    break;
                }
                task::sleep(Duration::from_millis(20)).await;
            }
            Ok(created)
        }))
        .await
        .expect("commit the first variant")
    });

    let second = async {
        while first_pid.load(Ordering::Acquire) == 0 {
            task::sleep(Duration::from_millis(20)).await;
        }
        let result = app
            .as_user("ada")
            .dispatch_json(
                "commerce_admin_variant_create",
                json!({
                    "leaf": leaf,
                    "sku": "HO-GREEN-SECOND",
                    "option_values": [{
                        "_uid": "f95bf4ac-f159-4272-9bd6-cfc71fc1b637",
                        "option": "colour",
                        "value": "green"
                    }]
                }),
            )
            .await;
        second_returned.store(true, Ordering::Release);
        result
    };

    let (created, second) = Box::pin(task::timeout(Duration::from_secs(10), async {
        task::join!(Box::pin(first), Box::pin(second))
    }))
    .await
    .expect("both writes finish");
    observer.close().await;

    assert_eq!(created["sku"], "HO-GREEN");
    let error = second.expect_err("the second SKU must not reuse the first option combination");
    assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
    assert_eq!(
        error.to_json()["error"]["problems"][0]["key"],
        "commerce.variant.duplicate_combination"
    );
    let variants = app
        .as_user("ada")
        .read_json(
            "commerce_variant_list",
            json!({"leaf": leaf, "q": "HO-GREEN"}),
        )
        .await
        .expect("variants with the chosen prefix");
    assert_eq!(variants["total"], 1);
    assert_eq!(variants["items"][0]["sku"], "HO-GREEN");
}
