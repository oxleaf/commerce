//! Exercise the registered admin as operators with different rights on the two order sites.

use oxleaf::auth::{Capability, Role};
use oxleaf::schema::Label;
use oxleaf::testing::{SeedUser, TestApp, TestAppBuilder, TestResponse};
use serde_json::{Value, json};

use super::{ac_orders, fixture};
use crate::{CommerceAdmin, CommerceBuilder, capabilities};

pub(super) fn builder() -> TestAppBuilder {
    builder_with(|_| {})
}

pub(super) fn builder_with(extra: impl FnOnce(&mut CommerceBuilder)) -> TestAppBuilder {
    type Shop = CommerceAdmin<fixture::Product>;
    fixture::with_access(
        |ox| {
            oxleaf::testing::ux::configure(ox);
            ox.content_type::<fixture::Product>().extension::<Shop>();
            for (handle, capability) in [
                ("order-reader", capabilities::ORDERS_VIEW),
                ("order-writer", capabilities::ORDERS_MANAGE),
            ] {
                ox.role(
                    Role::new(handle)
                        .label("en", handle)
                        .label("nl", handle)
                        .capabilities([Capability::from(capability)]),
                );
            }
        },
        Shop::provider(|c| {
            c.market(fixture::uk().label(Label::new("Europe").with("nl", "Europa")))
                .market(
                    fixture::eu()
                        .tax_origin("NL")
                        .countries(&["NL", "BE", "DE", "US"])
                        .default_country("NL")
                        .preferred_shipping_method("NL", "postnl"),
                )
                .tax_category("reduced", Label::new("Reduced").with("nl", "Verlaagd"))
                .tax_category("zero", Label::new("Zero").with("nl", "Nul"));
            ac_orders::local_payments(c);
            extra(c);
        }),
    )
    .user(SeedUser {
        name: "Noor Shop",
        email: "noor@oxleaf.test",
        admin_language: "nl",
        assignments: vec![("shop-manager", "demo", None)],
    })
    .user(SeedUser {
        name: "Mixed Access",
        email: "mixed@oxleaf.test",
        admin_language: "en",
        assignments: vec![
            ("shop-manager", ac_orders::EN, None),
            ("order-reader", ac_orders::NL, None),
        ],
    })
    .user(SeedUser {
        name: "Reader",
        email: "reader@oxleaf.test",
        admin_language: "en",
        assignments: vec![("order-reader", ac_orders::EN, None)],
    })
    .user(SeedUser {
        name: "Writer",
        email: "writer@oxleaf.test",
        admin_language: "en",
        assignments: vec![("order-writer", ac_orders::EN, None)],
    })
    .env("COMMERCE_MOLLIE_KEY", "")
}

pub(super) async fn app() -> TestApp {
    Box::pin(ac_orders::boot_shop(builder())).await
}

pub(super) async fn response(app: &TestApp, user: &str, name: &str, input: Value) -> TestResponse {
    app.as_user(user)
        .request("POST", &format!("/admin/api/reads/{name}"))
        .json(input)
        .send()
        .await
}

pub(super) async fn read(app: &TestApp, user: &str, name: &str, input: Value) -> Value {
    let result = response(app, user, name, input).await;
    assert_eq!(result.status, 200, "{name}: {}", result.text());
    result.json()["data"].clone()
}

pub(super) use super::product_admin::describe;

pub(super) fn orders(data: &Value) -> &Value {
    data["resources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["handle"] == "commerce.orders")
        .expect("Orders resource")
}

fn menu(data: &Value) -> Option<&Value> {
    data["nav"]
        .as_array()
        .unwrap()
        .iter()
        .find(|group| group["namespace"] == "commerce")
}

#[laravel::test]
async fn ac_oadmin_01_one_order_link_beside_the_existing_product_tabs() {
    let app = builder().build().await;
    let data = describe(&app, "ada").await;
    let group = menu(&data).expect("Commerce sidebar");
    assert_eq!(group["heading"]["text"], "Commerce");
    let items = group["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["resource"], "commerce.orders");
    assert_eq!(items[0]["label"]["text"], "Orders");
    assert_eq!(data["slots"].as_array().unwrap().len(), 3);
    let headless = fixture::catalog().await;
    let data = describe(&headless, "ada").await;
    assert!(menu(&data).is_none());
    assert_eq!(data["slots"], json!([]));
}

#[laravel::test]
async fn ac_oadmin_02_order_screen_text_follows_the_operator() {
    fn check(data: &Value, title: &str, tabs: [&str; 4], market: &str, paid: &str) {
        let resource = orders(data);
        assert_eq!(resource["label"]["text"], title);
        assert_eq!(menu(data).unwrap()["items"][0]["label"]["text"], title);
        let labels: Vec<_> = resource["detail"]["tabs"]
            .as_array()
            .expect("order tabs")
            .iter()
            .map(|tab| tab["label"]["text"].as_str().expect("localized tab"))
            .collect();
        assert_eq!(labels, tabs);
        let index = &resource["index"];
        let filter = index["filters"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == "market")
            .unwrap();
        assert_eq!(filter["label"]["text"], market);
        let status = index["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["member"] == "status")
            .unwrap();
        assert_eq!(status["tones"]["paid"]["text"]["text"], paid);
    }
    let app = builder().build().await;
    let en = describe(&app, "ada").await;
    let nl = describe(&app, "noor").await;
    check(
        &en,
        "Orders",
        ["Order", "Customer", "Payments", "Emails"],
        "Market",
        "Paid",
    );
    check(
        &nl,
        "Bestellingen",
        ["Bestelling", "Klant", "Betalingen", "E-mails"],
        "Markt",
        "Betaald",
    );
    let actions = |data: &Value| {
        orders(data)["detail"]["header_controls"]
            .as_array()
            .unwrap()
            .clone()
    };
    let dutch = actions(&nl);
    let english = actions(&en);
    assert_eq!(dutch.len(), 4);
    assert_eq!(dutch.len(), english.len());
    for (a, b) in english.iter().zip(&dutch) {
        assert_eq!(a["action"], b["action"]);
        for key in [
            "/label/text",
            "/confirm/title/text",
            "/success/toast/text",
            "/errors/stale_version/text",
        ] {
            let left = a.pointer(key).and_then(Value::as_str).unwrap_or_default();
            let right = b.pointer(key).and_then(Value::as_str).unwrap_or_default();
            assert!(
                !left.is_empty() && !right.is_empty(),
                "{}: {key}",
                a["action"]
            );
            assert_ne!(left, right);
        }
    }
}

#[laravel::test]
async fn ac_oadmin_03_management_alone_never_exposes_orders_or_search() {
    let app = builder().build().await;
    for user in ["writer", "vera"] {
        let data = describe(&app, user).await;
        assert!(menu(&data).is_none());
        assert!(
            !data["resources"]
                .as_array()
                .unwrap()
                .iter()
                .any(|r| r["handle"] == "commerce.orders")
        );
        for (name, input) in [
            ("commerce_admin_order_list", json!({})),
            ("commerce_admin_order_markets", json!({})),
            (
                "commerce_admin_order_email",
                json!({"q":"guest@example.test"}),
            ),
        ] {
            let denied = response(&app, user, name, input).await;
            assert_eq!(denied.status, 403, "{name}: {}", denied.text());
            assert!(!denied.text().contains("guest@example.test"));
        }
    }
    assert!(menu(&describe(&app, "reader").await).is_some());
}

pub(super) async fn action(app: &TestApp, user: &str, name: &str, input: Value) -> TestResponse {
    app.as_user(user)
        .request("POST", &format!("/admin/api/actions/{name}"))
        .json(input)
        .send()
        .await
}

#[laravel::test]
async fn ac_oadmin_17_management_is_specific_to_the_order_site() {
    use super::ac_orders::{NL, add, input, order, place_on, placed};
    let app = app().await;
    let english = placed(&app, 1).await;
    let dutch = place_on(&app, NL, &add(&app, NL, 1).await, input()).await;
    let number = dutch["number"].as_str().unwrap();
    let original = order(&app, number).await;
    let id = &original["id"];
    let get = "commerce_admin_order_get";
    let editable = read(&app, "mixed", get, json!({"order":english["id"]})).await;
    let view = read(&app, "mixed", get, json!({"order":id})).await;
    assert_eq!(editable["can_manage"], true);
    assert!(editable["placed_request_id"].is_string());
    assert_eq!(view["can_manage"], false);
    assert!(view["placed_request_id"].is_null());
    assert!(view["paid_request_id"].is_null());
    for history in [
        "commerce_admin_order_payments",
        "commerce_admin_order_emails",
    ] {
        let failure = response(&app, "reader", history, json!({"order":id})).await;
        assert_eq!(failure.status, 403, "{history}: {}", failure.text());
    }
    let review = json!({"order":id,"base_version":1,"outcome":"vat_due"});
    let resend = json!({"order":id,"kind":"placed","request_id":laravel::str::Uuid::new_v4()});
    let transition = json!({"order":id,"base_version":1});
    let before = ac_orders::audit(&app).await;
    for (name, payload) in [
        ("commerce_order_cancel", transition.clone()),
        ("commerce_order_fulfill", transition),
        ("commerce_order_vat_review", review),
        ("commerce_order_mail_resend", resend),
    ] {
        let denied = action(&app, "mixed", name, payload).await;
        assert_eq!(denied.status, 403, "{name}: {}", denied.text());
    }
    assert_eq!(order(&app, number).await, original);
    assert_eq!(ac_orders::audit(&app).await, before);
}

#[laravel::test]
async fn ac_oadmin_28_the_admin_uses_existing_actions_and_keeps_its_reads_private() {
    use oxleaf::auth::CreateToken;
    let app = app().await;
    let order = ac_orders::placed(&app, 1).await;
    let id = &order["id"];
    let opened = read(&app, "sam", "commerce_admin_order_get", json!({"order":id})).await;
    for (name, input) in [
        (
            "commerce_order_mail_resend",
            json!({"order":id, "kind":"placed","request_id":opened["placed_request_id"]}),
        ),
        (
            "commerce_order_cancel",
            json!({"order":id, "base_version":opened["version"]}),
        ),
    ] {
        let result = action(&app, "sam", name, input).await;
        assert_eq!(result.status, 200, "{name}: {}", result.text());
    }
    let audit = ac_orders::audit(&app).await;
    for name in ["CancelOrder", "ResendOrderMail"] {
        let entry = audit["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["action"] == name)
            .expect("audit entry");
        assert_eq!(entry["source"], "admin");
        assert_eq!(entry["actor"]["user"], json!(app.id("user.sam")));
        assert!(!entry.to_string().contains("guest@example.test"));
    }
    let commands = app.command_names();
    assert!(commands.iter().any(|n| n == "oxleaf:commerce-order:list"));
    assert!(
        !commands
            .iter()
            .any(|n| n.starts_with("oxleaf:commerce-admin-order:"))
    );
    let token = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Order staff".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({"demo-en":["view","edit"]})).unwrap(),
        })
        .await
        .unwrap();
    let response = app
        .mcp()
        .token(&token.secret)
        .call("tools/list", json!({}))
        .await;
    let tools = response.message["result"]["tools"].as_array().unwrap();
    assert!(
        tools
            .iter()
            .any(|tool| tool["name"] == "commerce_order_list")
    );
    assert!(!tools.iter().any(|tool| {
        tool["name"]
            .as_str()
            .unwrap()
            .starts_with("commerce_admin_order_")
    }));
}
