use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::testing::TestApp;

use super::ac_orders::{order, placed, shop};

const TABLE: &str = "commerce_orders";
const MIGRATION: &str = "2026_12_28_085400_index_commerce_order_email";
const INVALID_CUSTOMER: &str = "invalid-private-customer-record";

#[laravel::test]
async fn ac_oadmin_09_indexes_orders_at_placement_and_upgrades_atomically() {
    let app = shop().await;
    let first = placed(&app, 1).await;
    let second = placed(&app, 2).await;
    let first_id: Uuid = serde_json::from_value(first["id"].clone()).unwrap();
    let second_id: Uuid = serde_json::from_value(second["id"].clone()).unwrap();
    let last_id = first_id.max(second_id);
    assert!(
        has_email_column(&app).await,
        "checkout must index new orders"
    );
    let (ciphertext, email_index) = stored_customer(&app, last_id).await;
    assert_eq!(email_index.len(), 64);
    assert!(email_index.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(stored_customer(&app, first_id).await.1, email_index);
    assert_eq!(stored_customer(&app, second_id).await.1, email_index);

    app.scope(async || {
        db::transaction(async |tx| {
            tx.schema()
                .alter(TABLE, |table| table.drop_index(["market", "email_index"]))
                .await?;
            tx.schema()
                .alter(TABLE, |table| {
                    table.drop_column("email_index");
                })
                .await?;
            let pending = db::table("migrations")
                .filter(col("migration").eq(MIGRATION))
                .delete()
                .await?;
            assert_eq!(pending, 1);
            Ok(())
        })
        .await
    })
    .await
    .expect("prepare the previous schema");

    replace_customer(&app, last_id, INVALID_CUSTOMER).await;
    let failed = app.command(&["migrate"]).await;
    assert_ne!(failed.exit_code, 0);
    let diagnostics = format!("{}\n{}", failed.stdout, failed.stderr);
    assert!(diagnostics.contains("Could not index a Commerce order's customer email."));
    assert!(!diagnostics.contains(INVALID_CUSTOMER));
    assert!(
        !has_email_column(&app).await,
        "an unreadable order must roll back both the data and schema changes"
    );

    replace_customer(&app, last_id, &ciphertext).await;
    let upgraded = app.command(&["migrate"]).await;
    assert_eq!(upgraded.exit_code, 0, "{upgraded:?}");
    assert_eq!(
        stored_customer(&app, last_id).await,
        (ciphertext, email_index.clone())
    );
    assert_eq!(stored_customer(&app, first_id).await.1, email_index);
    assert_eq!(stored_customer(&app, second_id).await.1, email_index);
    for expected in [first, second] {
        assert_eq!(
            order(&app, expected["number"].as_str().unwrap()).await,
            expected
        );
    }
    assert!(
        app.scope(async || {
            db::default_connection()
                .unwrap()
                .schema()
                .has_index(TABLE, ["market", "email_index"])
                .await
                .unwrap()
        })
        .await
    );
}

async fn has_email_column(app: &TestApp) -> bool {
    app.scope(async || {
        db::default_connection()
            .unwrap()
            .schema()
            .has_column(TABLE, "email_index")
            .await
            .unwrap()
    })
    .await
}

async fn stored_customer(app: &TestApp, id: Uuid) -> (String, String) {
    app.scope(async || {
        db::table(TABLE)
            .select(["customer", "email_index"])
            .filter(col("id").eq(id))
            .first()
            .await
            .unwrap()
            .expect("the order's encrypted details and email index")
    })
    .await
}

async fn replace_customer(app: &TestApp, id: Uuid, value: &str) {
    app.scope(async || {
        db::table(TABLE)
            .filter(col("id").eq(id))
            .update(values! { customer: value })
            .await
            .unwrap();
    })
    .await;
}
