use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};

use super::ac_orders::{EN, NL, add, boot_shop, input, order, place_on, placed};
use super::order_admin::{app, builder, read};

const LIST: &str = "commerce_admin_order_list";
const MARKETS: &str = "commerce_admin_order_markets";
const EMAIL: &str = "commerce_admin_order_email";

#[laravel::test]
async fn ac_oadmin_04_default_market_and_duplicate_names() {
    let app = app().await;
    assert_eq!(
        read(&app, "ada", MARKETS, json!({})).await["items"],
        json!([
            {"value":"", "label":"Europe (eu)"},
            {"value":"uk", "label":"Europe (uk)"}
        ])
    );
    assert_eq!(
        read(&app, "noor", MARKETS, json!({})).await["items"],
        json!([{"value":"", "label":"Europa (eu)"}])
    );
    let one = placed(&app, 1).await;
    let two = placed(&app, 1).await;
    set_market_site(&app, &two, "uk", "brand-b-en").await;
    let list = read(&app, "ada", LIST, json!({"market":""})).await;
    assert_eq!(list["market"], "eu");
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["id"], one["id"]);

    set_market_site(&app, &one, "america", EN).await;
    let list = read(&app, "ada", LIST, json!({})).await;
    assert_eq!(list["market"], "america");
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["id"], one["id"]);
}

#[laravel::test]
async fn ac_oadmin_05_market_and_site_restrict_rows_before_paging() {
    let app = app().await;
    let english = placed(&app, 1).await;
    let dutch = place_at(&app, NL).await;
    let british = placed(&app, 1).await;
    set_market_site(&app, &british, "uk", "brand-b-en").await;
    let exported = placed(&app, 1).await;
    set_market_site(&app, &exported, "uk", EN).await;

    let first = read(&app, "reader", LIST, json!({"market":"eu","per_page":1})).await;
    assert_eq!(first["total"], 1);
    assert_eq!(first["items"][0]["id"], english["id"]);
    let second = read(
        &app,
        "reader",
        LIST,
        json!({"market":"eu","per_page":1,"page":2}),
    )
    .await;
    assert_eq!(second["total"], 1);
    assert_eq!(second["items"], json!([]));
    let uk = read(&app, "reader", LIST, json!({"market":"uk"})).await;
    assert_eq!(uk["total"], 1);
    assert_eq!(uk["items"][0]["id"], exported["id"]);
    let all_readable = read(&app, "mixed", LIST, json!({"market":"eu"})).await;
    assert_eq!(all_readable["total"], 2);
    let ids = all_readable["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| &row["id"])
        .collect::<Vec<_>>();
    assert!(ids.contains(&&english["id"]) && ids.contains(&&dutch["id"]));

    set_market_site(&app, &exported, "eu", EN).await;
    let inaccessible = read(&app, "reader", LIST, json!({"market":"uk"})).await;
    assert_eq!(inaccessible["total"], 0);
    assert_eq!(inaccessible["items"], json!([]));
}

#[laravel::test]
async fn ac_oadmin_06_history_retains_market_at_placement() {
    let app = app().await;
    let one = placed(&app, 1).await;
    let two = place_at(&app, NL).await;
    set_market_site(&app, &one, "former-en", EN).await;
    set_market_site(&app, &two, "former-nl", NL).await;
    let markets = read(&app, "reader", MARKETS, json!({})).await;
    assert_eq!(
        markets["items"],
        json!([
            {"value":"", "label":"Europe (eu)"},
            {"value":"former-en", "label":"former-en"}
        ])
    );
    let history = read(&app, "reader", LIST, json!({"market":"former-en"})).await;
    assert_eq!(history["total"], 1);
    assert_eq!(history["items"][0]["id"], one["id"]);
    assert_eq!(history["items"][0]["site"], EN);
    let current = read(&app, "reader", LIST, json!({"market":"eu"})).await;
    assert_eq!(current["total"], 0);
    let hidden = read(&app, "reader", LIST, json!({"market":"former-nl"})).await;
    assert_eq!(hidden["total"], 0);
}

#[laravel::test]
async fn ac_oadmin_07_prefix_status_and_paging_leave_out_customer_data() {
    let app = app().await;
    let first = placed(&app, 1).await;
    let second = placed(&app, 1).await;
    let third = placed(&app, 1).await;
    fixture_order_state(&app, &first, "awaiting_payment", None).await;
    fixture_order_state(&app, &second, "awaiting_payment", None).await;
    fixture_order_state(&app, &third, "cancelled", None).await;
    let mut ids = [&first["id"], &second["id"]];
    ids.sort_by_key(|id| std::cmp::Reverse(id.as_str()));
    let list = read(
        &app,
        "ada",
        LIST,
        json!({"q":"ORD-","status":"awaiting_payment","per_page":1}),
    )
    .await;
    assert_eq!(list["total"], 2);
    assert_eq!(list["items"][0]["id"], *ids[0]);
    let page_two = read(
        &app,
        "ada",
        LIST,
        json!({"q":"ORD-","status":"awaiting_payment","per_page":1,"page":2}),
    )
    .await;
    assert_eq!(page_two["items"][0]["id"], *ids[1]);

    let literal = read(&app, "ada", LIST, json!({"q":"ORD%"})).await;
    assert_eq!(literal["total"], 0);
    let literal = read(&app, "ada", LIST, json!({"q":second["number"]})).await;
    assert_eq!(literal["total"], 1);
    assert_eq!(literal["items"][0]["id"], second["id"]);
    for private in [
        "guest@example.test",
        "Robin Example",
        "Voorbeeldstraat",
        "checkout_url",
        "confirmation_digest",
        "email_index",
        "vat_number",
    ] {
        assert!(!list.to_string().contains(private), "{private}");
    }
}

#[laravel::test]
async fn ac_oadmin_08_worklist_keeps_only_outstanding_reviews() {
    let app = app().await;
    let awaiting = placed(&app, 1).await;
    let fulfilled = placed(&app, 1).await;
    let reviewed = placed(&app, 1).await;
    let cancelled = placed(&app, 1).await;
    let expired = placed(&app, 1).await;
    for (record, status, review) in [
        (&awaiting, "awaiting_payment", "pending"),
        (&fulfilled, "fulfilled", "pending"),
        (&reviewed, "paid", "vat_due"),
        (&cancelled, "cancelled", "pending"),
        (&expired, "expired", "pending"),
    ] {
        fixture_order_state(&app, record, status, Some(review)).await;
    }
    let list = read(&app, "ada", LIST, json!({"vat_review":"pending"})).await;
    assert_eq!(list["total"], 2);
    let items = list["items"].as_array().unwrap();
    assert!(items.iter().any(|row| row["id"] == awaiting["id"]));
    assert!(items.iter().any(|row| row["id"] == fulfilled["id"]));
    assert!(items.iter().all(|row| row["vat_review_pending"] == true));
}

#[laravel::test]
async fn ac_oadmin_10_full_email_matches_across_retained_keys() {
    const OLD_KEY: &str = "old-test-key-0000000000000000000";
    const NEW_KEY: &str = "new-test-key-1111111111111111111";
    let old = Box::pin(boot_shop(builder().env("APP_KEY", OLD_KEY))).await;
    let earlier = place_email(&old, EN, "Guest+checkout@example.test").await;
    let old_operator = old.id("user.ada");
    let previous = read(
        &old,
        "ada",
        EMAIL,
        json!({"market":"eu","q":"Guest+checkout@example.test"}),
    )
    .await;
    assert!(previous["items"][0]["value"].is_string());
    let old_index = stored_email_index(&old, &earlier).await;
    drop(old);

    let app = Box::pin(boot_shop(
        builder()
            .env("APP_KEY", NEW_KEY)
            .env("APP_PREVIOUS_KEYS", OLD_KEY),
    ))
    .await;
    let earlier = place_email(&app, EN, "Guest+checkout@example.test").await;
    let id: Uuid = serde_json::from_value(earlier["id"].clone()).unwrap();
    app.scope(async || {
        db::table("commerce_orders")
            .filter(col("id").eq(id))
            .update(values! { email_index: old_index })
            .await
            .expect("restore the order index written before key rotation");
    })
    .await;
    place_email(&app, EN, "GUEST+CHECKOUT@example.test").await;
    place_email(&app, EN, "guest@example.test").await;
    place_email(&app, EN, "g.uest+checkout@example.test").await;
    place_email(&app, EN, "guest+checkout@example.org").await;

    assert_eq!(app.id("user.ada"), old_operator);
    let stale = read(
        &app,
        "ada",
        LIST,
        json!({"email": previous["items"][0]["value"]}),
    )
    .await;
    assert_eq!(
        stale["total"], 0,
        "discard an earlier selection instead of showing partial results"
    );
    assert_eq!(stale["items"], json!([]));
    assert!(
        stale["email_filter"]
            .as_str()
            .unwrap()
            .contains("enter the address again")
    );

    let picker = read(
        &app,
        "ada",
        EMAIL,
        json!({"market":"eu","q":"  guest+CHECKOUT@EXAMPLE.test  "}),
    )
    .await;
    assert_eq!(picker["items"].as_array().unwrap().len(), 1);
    let list = read(
        &app,
        "ada",
        LIST,
        json!({"email":picker["items"][0]["value"]}),
    )
    .await;
    assert_eq!(list["total"], 2);
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["id"] == earlier["id"])
    );
    for q in ["guest+check@example.test", "guest+checkout@example.net"] {
        assert_empty_search(&app, "ada", q).await;
    }
}

async fn assert_empty_search(app: &TestApp, user: &str, email: &str) {
    let options = read(app, user, EMAIL, json!({"market":"eu", "q":email})).await;
    assert_eq!(options["items"].as_array().unwrap().len(), 1);
    let filter = &options["items"][0];
    assert_eq!(filter["label"], "Filter by this email");
    assert!(!filter.to_string().contains(email));
    let page = read(
        app,
        user,
        LIST,
        json!({"market":"eu","email":filter["value"]}),
    )
    .await;
    assert_eq!(page["total"], 0);
    assert_eq!(page["items"], json!([]));
    assert_eq!(page["email_filter"], "Email filter is active.");
}

#[laravel::test]
async fn the_email_picker_does_not_read_orders_while_typing_for_a_current_market() {
    let app = app().await;
    placed(&app, 1).await;
    let queries = super::fixture::Queries::listen(&app).await;
    for (input, choices) in [
        (json!({}), 0),
        (json!({"market":"eu", "q":"guest+check"}), 0),
        (json!({"market":"eu", "q":"guest@example.test"}), 1),
        (json!({"market":"eu", "q":"absent@example.test"}), 1),
    ] {
        let (options, sql) = queries
            .during(async || read(&app, "reader", EMAIL, input).await)
            .await;
        assert_eq!(options["items"].as_array().unwrap().len(), choices);
        assert!(
            sql.iter()
                .all(|statement| !statement.contains("commerce_orders")),
            "offer a search without looking up matches or loading the historical markets"
        );
    }
}

#[laravel::test]
async fn ac_oadmin_11_email_selection_is_opaque_and_bound() {
    let app = app().await;
    let one = placed(&app, 1).await;
    let two = placed(&app, 1).await;
    let three = placed(&app, 1).await;
    set_market_site(&app, &three, "uk", "brand-b-en").await;
    let only_nl = place_email(&app, NL, "private@example.test").await;
    assert_empty_search(&app, "reader", "private@example.test").await;
    assert_empty_search(&app, "reader", "absent@example.test").await;
    let cross_market = read(
        &app,
        "mixed",
        EMAIL,
        json!({"market":"uk","q":"private@example.test"}),
    )
    .await;
    assert_eq!(cross_market["items"], json!([]));

    let no_scope = read(&app, "reader", EMAIL, json!({"q":"guest@example.test"})).await;
    assert_eq!(no_scope["items"], json!([]));
    let matching = read(
        &app,
        "reader",
        EMAIL,
        json!({"market":"eu","q":"guest@example.test"}),
    )
    .await;
    assert_eq!(matching["items"].as_array().unwrap().len(), 1);
    assert_eq!(matching["items"][0]["label"], "Filter by this email");
    let selection = matching["items"][0]["value"].as_str().unwrap();
    assert!(!selection.contains("guest@example.test"));
    assert!(
        !matching
            .to_string()
            .contains(&stored_email_index(&app, &one).await)
    );
    assert_reloaded_email_filter(&app, selection).await;

    for input in [
        json!({"market":"uk","email":selection}),
        json!({"market":"eu","email":format!("{selection}!" )}),
        json!({"email":"guest@example.test"}),
    ] {
        let list = read(&app, "reader", LIST, input).await;
        assert_eq!(list["total"], 0);
        assert!(list["email_filter"].as_str().unwrap().contains("Clear"));
    }
    let different_operator =
        read(&app, "ada", LIST, json!({"market":"eu","email":selection})).await;
    assert_eq!(different_operator["total"], 0);

    let list = read(
        &app,
        "reader",
        LIST,
        json!({"email":selection,"per_page":1}),
    )
    .await;
    let next = read(
        &app,
        "reader",
        LIST,
        json!({"email":selection,"per_page":1,"page":2}),
    )
    .await;
    assert_eq!(list["total"], 2);
    assert_eq!(next["total"], 2);
    assert_eq!(list["email_filter"], "Email filter is active.");
    assert_ne!(list["items"][0]["id"], next["items"][0]["id"]);
    let ids = [&list["items"][0]["id"], &next["items"][0]["id"]];
    assert!(ids.contains(&&one["id"]) && ids.contains(&&two["id"]));

    let list = read(
        &app,
        "reader",
        LIST,
        json!({"email":selection,"q":two["number"]}),
    )
    .await;
    assert_eq!(list["total"], 1);
    assert_eq!(list["items"][0]["id"], two["id"]);
    assert!(
        !list
            .to_string()
            .contains(only_nl["number"].as_str().unwrap())
    );
}

async fn assert_reloaded_email_filter(app: &TestApp, selection: &str) {
    let screen = app
        .as_user("reader")
        .request("POST", "/admin/api/screens/resource.index")
        .json(json!({
            "params":{"namespace":"commerce","resource":"orders"},
            "query":{"market":"eu","email":selection}
        }))
        .send()
        .await;
    assert_eq!(screen.status, 200, "{}", screen.text());
    let screen = screen.json();
    let props = &screen["data"]["props"];
    assert_eq!(props["data"]["rows"]["total"], 2);
    assert_eq!(
        props["data"]["rows"]["email_filter"],
        "Email filter is active."
    );
    assert_eq!(props["data"]["options"]["email"]["items"], json!([]));
}

async fn stored_email_index(app: &TestApp, order: &Value) -> String {
    let id: Uuid = serde_json::from_value(order["id"].clone()).unwrap();
    app.scope(async || {
        db::table("commerce_orders")
            .filter(col("id").eq(id))
            .value("email_index")
            .await
            .expect("read test order index")
            .expect("email index")
    })
    .await
}

async fn place_email(app: &TestApp, site: &str, email: &str) -> Value {
    let cookie = add(app, site, 1).await;
    let mut details = input();
    details["email"] = json!(email);
    let placed = place_on(app, site, &cookie, details).await;
    order(app, placed["number"].as_str().unwrap()).await
}

async fn place_at(app: &TestApp, site: &str) -> Value {
    let cookie = add(app, site, 1).await;
    let placed = place_on(app, site, &cookie, input()).await;
    order(app, placed["number"].as_str().unwrap()).await
}

async fn set_market_site(app: &TestApp, order: &Value, market: &str, site: &str) {
    let id: Uuid = serde_json::from_value(order["id"].clone()).unwrap();
    app.scope(async || {
        db::table("commerce_orders")
            .filter(col("id").eq(id))
            .update(values! {market: market, site: site})
            .await
            .expect("seed the order's historical market and site");
    })
    .await;
}

async fn fixture_order_state(app: &TestApp, order: &Value, status: &str, review: Option<&str>) {
    let id: Uuid = serde_json::from_value(order["id"].clone()).unwrap();
    app.scope(async || {
        let created_at: laravel::time::Timestamp = "2026-12-18T12:00:00Z".parse().unwrap();
        db::table("commerce_orders")
            .filter(col("id").eq(id))
            .update(values! {status: status, vat_review: review, created_at: created_at})
            .await
            .expect("seed the order status, assessment and placement time");
    })
    .await;
}
