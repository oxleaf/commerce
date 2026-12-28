//! Stable payment references through checkout, read surfaces and upgrades.

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::auth::CreateToken;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::ac_orders::{EN, NL, ok};
use super::mail::fail_payment;
use super::order_admin::read;
use super::payment::{detail, guest, start, sync, webhook};
use super::refund_admin::shop;

const TABLE: &str = "commerce_payments";
const MIGRATION: &str = "2026_12_28_104300_add_commerce_payment_attempt_numbers";

#[laravel::test]
async fn ac_radmin_02_new_attempts_have_permanent_order_references() {
    let (app, fake) = shop().await;
    let first = guest(&app, EN).await;
    let response = ok(&start(&app, &first.link, json!({})).await);
    let id = fake.attempt();
    assert_eq!(
        detail(&app, &id).await["payment_reference"],
        reference(&first.order, 1)
    );
    assert_eq!(ok(&start(&app, &first.link, json!({})).await), response);
    assert_eq!(fake.attempt(), id);
    assert_eq!(
        detail(&app, &id).await["payment_reference"],
        reference(&first.order, 1)
    );

    mark_failed(&app, &fake).await;
    ok(&start(&app, &first.link, json!({})).await);
    let second = fake.attempt();
    assert_ne!(second, id);
    assert_eq!(
        detail(&app, &second).await["payment_reference"],
        reference(&first.order, 2)
    );

    let page = app
        .as_user("ada")
        .read_json("commerce_payment_list", json!({"order":first.order["id"]}))
        .await
        .expect("list the two attempts made at the same clock time");
    assert_eq!(page["total"], 2);
    assert_eq!(
        page["items"][0]["created_at"],
        page["items"][1]["created_at"]
    );
    assert_eq!(
        page["items"][0]["payment_reference"],
        reference(&first.order, 2)
    );
    assert_eq!(
        page["items"][1]["payment_reference"],
        reference(&first.order, 1)
    );

    // A prior history ending at 99 exercises the exact boundary without sending 99 fakes.
    mark_failed(&app, &fake).await;
    let previous: Uuid = second.parse().unwrap();
    app.scope(async || {
        db::table(TABLE)
            .filter(col("id").eq(previous))
            .update(values! {attempt_number: 99_i64})
            .await
            .expect("fixture with 99 earlier attempts");
    })
    .await;
    ok(&start(&app, &first.link, json!({})).await);
    assert_eq!(
        detail(&app, &fake.attempt()).await["payment_reference"],
        reference(&first.order, 100)
    );

    let other = guest(&app, NL).await;
    ok(&start(&app, &other.link, json!({})).await);
    assert_eq!(
        detail(&app, &fake.attempt()).await["payment_reference"],
        reference(&other.order, 1)
    );
    assert_eq!(
        detail(&app, &id).await["payment_reference"],
        reference(&first.order, 1)
    );
}

#[laravel::test]
async fn ac_radmin_03_migration_numbers_previous_attempts_and_keeps_financial_history() {
    let (app, fake) = shop().await;
    let first = guest(&app, EN).await;
    fail_payment(&app, &fake, &first).await;
    let failed = fake.attempt();
    ok(&start(&app, &first.link, json!({})).await);
    let paid = fake.attempt();
    fake.status(&fake.id(), "paid");
    assert_eq!(webhook(&app, &paid, &fake.id()).await.status, 200);

    let refund_id = Uuid::new_v4();
    app.as_user("ada")
        .dispatch_json(
            "commerce_payment_refund",
            json!({"payment": paid, "amount": 495, "request_id": refund_id}),
        )
        .await
        .expect("reserve a historical refund");
    fake.refund_status("refunded");
    sync(&app).await;

    let second = guest(&app, NL).await;
    fail_payment(&app, &fake, &second).await;
    let other = fake.attempt();
    let first_ids = [
        failed.parse::<Uuid>().unwrap(),
        paid.parse::<Uuid>().unwrap(),
    ];
    use_legacy_schema(&app, first_ids).await;
    let facts = stored_facts(&app).await;
    assert_eq!(facts.len(), 3);
    let ties = facts
        .iter()
        .filter(|row| first_ids.contains(&row.0))
        .collect::<Vec<_>>();
    assert_eq!(ties[0].3, ties[1].3);

    let migrated = app.command(&["migrate"]).await;
    assert_eq!(migrated.exit_code, 0, "{migrated:?}");
    assert_eq!(stored_facts(&app).await, facts);
    let earlier = first_ids[0].min(first_ids[1]);
    let later = first_ids[0].max(first_ids[1]);
    for (id, number) in [(earlier, 1), (later, 2)] {
        assert_eq!(
            detail(&app, &id.to_string()).await["payment_reference"],
            reference(&first.order, number)
        );
    }
    assert_eq!(
        detail(&app, &paid).await["refunds"][0]["id"],
        json!(refund_id)
    );
    assert_eq!(detail(&app, &paid).await["refunded"], 495);
    assert_eq!(
        detail(&app, &other).await["payment_reference"],
        reference(&second.order, 1)
    );
    ok(&start(&app, &second.link, json!({})).await);
    assert_eq!(
        detail(&app, &fake.attempt()).await["payment_reference"],
        reference(&second.order, 2)
    );
}

#[laravel::test]
async fn ac_radmin_04_payment_reference_is_the_same_in_each_staff_interface() {
    let (app, fake) = shop().await;
    let buyer = guest(&app, EN).await;
    let guest = ok(&start(&app, &buyer.link, json!({})).await);
    let payment = fake.attempt();
    let expected = reference(&buyer.order, 1);
    assert_eq!(guest["status"], "open");
    assert_eq!(guest.as_object().unwrap().len(), 2);
    assert!(guest["checkout_url"].is_string());

    let admin = read(
        &app,
        "ada",
        "commerce_admin_order_payments",
        json!({"order": buyer.order["id"]}),
    )
    .await;
    assert_eq!(admin["items"][0]["id"], payment);
    assert_eq!(admin["items"][0]["payment_reference"], expected);

    let token = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Read payments".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({"demo-en": ["view"]})).unwrap(),
        })
        .await
        .expect("create read token");
    let order = buyer.order["id"].as_str().unwrap();
    for (field, id, operation) in [
        ("payment", payment.as_str(), "get"),
        ("order", order, "list"),
    ] {
        let command = app
            .command(&[
                &format!("oxleaf:commerce-payment:{operation}"),
                "--as",
                "ada@oxleaf.test",
                &format!("--{field}"),
                id,
                "--json",
            ])
            .await;
        assert_eq!(command.exit_code, 0, "{command:?}");
        let cli = serde_json::from_str::<Value>(&command.stdout).expect("CLI JSON");
        let result = app
            .mcp()
            .token(&token.secret)
            .call(
                "tools/call",
                json!({"name":format!("commerce_payment_{operation}"), "arguments":{(field):id}}),
            )
            .await;
        assert_eq!(result.message["result"]["isError"], false);
        let agent = &result.message["result"]["structuredContent"];
        for result in [&cli, agent] {
            let item = if operation == "list" {
                assert_eq!(result["total"], 1);
                &result["items"][0]
            } else {
                result
            };
            assert_eq!(item["id"], payment);
            assert_eq!(item["payment_reference"], expected);
            assert!(item.get("mode").is_none());
        }
    }

    assert!(
        app.command_names()
            .iter()
            .all(|name| !name.starts_with("oxleaf:commerce-admin-")),
        "admin-only controls do not generate CLI commands"
    );
    let offered = app
        .mcp()
        .token(&token.secret)
        .call("tools/list", json!({}))
        .await;
    assert!(
        offered.message["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .all(|tool| {
                !tool["name"]
                    .as_str()
                    .unwrap()
                    .starts_with("commerce_admin_")
            }),
        "admin-only controls do not generate MCP tools"
    );
}

fn reference(order: &Value, number: i64) -> String {
    format!("{}-{number:02}", order["number"].as_str().unwrap())
}

async fn mark_failed(app: &TestApp, fake: &super::payment::MollieFake) {
    fake.status(&fake.id(), "failed");
    assert_eq!(webhook(app, &fake.attempt(), &fake.id()).await.status, 200);
}

async fn use_legacy_schema(app: &TestApp, tied: [Uuid; 2]) {
    app.scope(async || {
        db::transaction(async |tx| {
            let at: Timestamp = "2026-01-01T00:00:00Z".parse().unwrap();
            db::table(TABLE)
                .filter(col("id").is_in(tied))
                .update(values! {created_at: at})
                .await?;
            if tx.schema().has_column(TABLE, "attempt_number").await? {
                tx.schema()
                    .alter(TABLE, |table| {
                        table.drop_unique(["order_id", "attempt_number"]);
                    })
                    .await?;
                tx.schema()
                    .alter(TABLE, |table| {
                        table.drop_column("attempt_number");
                    })
                    .await?;
                assert_eq!(
                    db::table("migrations")
                        .filter(col("migration").eq(MIGRATION))
                        .delete()
                        .await?,
                    1
                );
            }
            Ok(())
        })
        .await
        .expect("restore the schema before payment references");
    })
    .await;
}

type PaymentFacts = (Uuid, Uuid, Option<String>, Timestamp, Timestamp, i64, i64);

async fn stored_facts(app: &TestApp) -> Vec<PaymentFacts> {
    app.scope(async || {
        db::table(TABLE)
            .select([
                "id",
                "order_id",
                "provider_id",
                "created_at",
                "updated_at",
                "version",
                "amount",
            ])
            .order_by("id")
            .get()
            .await
            .expect("read unchanged payment facts")
    })
    .await
}
