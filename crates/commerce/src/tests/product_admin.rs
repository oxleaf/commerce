//! The product editor as a signed-in Oxleaf user.

use oxleaf::auth::{Capability, Role};
use oxleaf::schema::{ContentType, Label};
use oxleaf::testing::{Fixture, SeedUser, TestApp, TestAppBuilder};
use serde_json::{Value, json};

use super::fixture;
use crate::{CommerceAdmin, ProductTypes, capabilities};

fn builder() -> TestAppBuilder {
    type Shop = CommerceAdmin<fixture::Product>;
    fixture::with_access(
        |ox| {
            oxleaf::testing::ux::configure(ox);
            ox.content_type::<fixture::Product>().extension::<Shop>();
            ox.role(
                Role::new("catalog-reader")
                    .label("en", "Catalogue reader")
                    .label("nl", "Cataloguslezer")
                    .capabilities([Capability::from(capabilities::CATALOG_VIEW)]),
            );
        },
        Shop::provider(|c| {
            c.market(fixture::eu().currencies(&["EUR", "USD", "GBP", "JPY", "KWD"]))
                .market(fixture::uk())
                .tax_category("reduced", Label::new("Reduced").with("nl", "Verlaagd"));
        }),
    )
    .user(SeedUser {
        name: "Reader",
        email: "reader@oxleaf.test",
        admin_language: "en",
        assignments: vec![("catalog-reader", "demo", None)],
    })
    .user(SeedUser {
        name: "Noor Shop",
        email: "noor@oxleaf.test",
        admin_language: "nl",
        assignments: vec![("shop-manager", "demo", None)],
    })
    .user(SeedUser {
        name: "Reader-manager",
        email: "reader-manager@oxleaf.test",
        admin_language: "en",
        assignments: vec![
            ("shop-manager", "demo", None),
            ("price-viewer", "brand-b-en", None),
        ],
    })
}

pub(super) async fn app() -> TestApp {
    builder().build().await
}

pub(super) async fn describe(app: &TestApp, user: &str) -> Value {
    let response = app
        .as_user(user)
        .request("POST", "/admin/api/reads/resource_describe")
        .json(json!({}))
        .send()
        .await;
    assert_eq!(response.status, 200, "{}", response.text());
    response.json()["data"].clone()
}

#[laravel::test]
async fn ac_padmin_01_tabs_follow_the_product_without_sidebar_links() {
    let app = app().await;
    let data = describe(&app, "ada").await;
    let slots = data["slots"].as_array().expect("leaf slots");
    let handles: Vec<_> = slots
        .iter()
        .map(|slot| slot["handle"].as_str().unwrap())
        .collect();
    assert_eq!(
        handles,
        ["commerce.variants", "commerce.options", "commerce.prices"]
    );
    for slot in slots {
        assert_eq!(slot["kind"], "tab");
        assert_eq!(slot["resource"], slot["handle"]);
        assert_eq!(slot["leaf_input"], "leaf");
        assert_eq!(slot["content_types"], json!(["product"]));
    }
    assert_eq!(slots[0]["site_input"], "site");
    assert!(
        data["nav"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|group| group["items"].as_array().unwrap())
            .all(|item| !handles.contains(&item["resource"].as_str().unwrap()))
    );
}

#[laravel::test]
async fn ac_padmin_02_the_site_names_its_own_product_types_once() {
    struct Products;
    impl ProductTypes for Products {
        const HANDLES: &'static [&'static str] =
            &[fixture::Product::HANDLE, fixture::Shirt::HANDLE];
    }
    type Shop = CommerceAdmin<Products>;
    let app = TestApp::builder()
        .configure(|ox| {
            oxleaf::testing::ux::configure(ox);
            ox.content_type::<fixture::Product>()
                .content_type::<fixture::Shirt>()
                .extension::<Shop>();
        })
        .seed(Fixture::Ux)
        .provider(Shop::provider(|c| {
            c.market(fixture::eu());
        }))
        .build()
        .await;
    let data = describe(&app, "ada").await;
    let slots = data["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 3);
    for slot in slots {
        assert_eq!(slot["content_types"], json!(["product", "shirt"]));
    }
    let headless = fixture::catalog().await;
    assert_eq!(describe(&headless, "ada").await["slots"], json!([]));
}

fn tabs(data: &Value) -> Vec<&str> {
    data["slots"]
        .as_array()
        .expect("slots")
        .iter()
        .map(|slot| slot["label"]["text"].as_str().expect("localized tab"))
        .collect()
}

#[laravel::test]
async fn ac_padmin_03_the_editor_uses_the_administrators_language() {
    let app = app().await;
    let en = describe(&app, "ada").await;
    let nl = describe(&app, "noor").await;
    assert_eq!(tabs(&en), ["Variants", "Options", "Prices"]);
    assert_eq!(tabs(&nl), ["Varianten", "Opties", "Prijzen"]);
    for data in [&en, &nl] {
        let message = data["labels"]["messages"]["commerce.admin.variant.optionRequired"]["text"]
            .as_str()
            .expect("localized choice error");
        assert!(
            !message.contains('{'),
            "The CMS displays extension messages verbatim: {message}"
        );
    }
    let product_tabs = ["commerce.variants", "commerce.options", "commerce.prices"];
    for (en, nl) in en["resources"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| product_tabs.contains(&item["handle"].as_str().unwrap()))
        .zip(
            nl["resources"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|item| product_tabs.contains(&item["handle"].as_str().unwrap())),
        )
    {
        assert_eq!(en["handle"], nl["handle"]);
        let a = &en["index"];
        let b = &nl["index"];
        assert!(a["intro"]["text"].as_str().unwrap().contains("immediate"));
        let text = b["intro"]["text"].as_str().unwrap();
        assert!(text.contains("direct") || text.contains("meteen"));
        assert_ne!(a["columns"], b["columns"]);
        assert_ne!(a["row_controls"][0]["label"], b["row_controls"][0]["label"]);
        let confirm = |table: &Value| {
            table["row_controls"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["confirm"].is_object())
                .unwrap()["confirm"]["title"]
                .clone()
        };
        assert_ne!(confirm(a), confirm(b));
    }
}

#[laravel::test]
async fn ac_padmin_04_no_commerce_rights_means_no_tabs_or_direct_access() {
    let app = app().await;
    fixture::hoodie(&app).await;
    let leaf = app.id("product.hoodie");
    let eddie = app.as_user("eddie");
    assert_eq!(describe(&app, "eddie").await["slots"], json!([]));
    for read in [
        "commerce_admin_variant_list",
        "commerce_admin_option_list",
        "commerce_admin_price_list",
    ] {
        let error = eddie
            .read_json(read, json!({"leaf":leaf}))
            .await
            .unwrap_err();
        assert_eq!(
            error.kind,
            oxleaf::ErrorKind::PermissionDenied,
            "{read}: {error:?}"
        );
    }
    let error = eddie
        .dispatch_json(
            "commerce_admin_variant_create",
            json!({"leaf":leaf,"sku":"DENIED"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, oxleaf::ErrorKind::PermissionDenied);
}

#[laravel::test]
async fn ac_padmin_05_catalogue_readers_and_price_viewers_have_independent_access() {
    let app = app().await;
    fixture::hoodie_with_variants(&app).await;
    let input = json!({"leaf":app.id("product.hoodie")});
    assert_eq!(
        tabs(&describe(&app, "reader").await),
        ["Variants", "Options"]
    );
    assert_eq!(tabs(&describe(&app, "vera").await), ["Prices"]);
    let reader = app.as_user("reader");
    let rows = reader
        .read_json("commerce_admin_variant_list", input.clone())
        .await
        .unwrap();
    let row = &rows["items"][0];
    assert_eq!(row["sku"], "HO-RED");
    assert_eq!(row.get("stock"), Some(&Value::Null));
    let options = reader
        .read_json("commerce_admin_option_list", input.clone())
        .await
        .unwrap();
    assert_eq!(options["total"], 1);
    let error = reader
        .dispatch_json(
            "commerce_admin_stock_update",
            json!({
                "variant":row["id"], "base_version":row["version"], "stock":"4"
            }),
        )
        .await
        .unwrap_err();
    assert_eq!(error.kind, oxleaf::ErrorKind::PermissionDenied);
    let error = reader
        .read_json("commerce_admin_price_list", input.clone())
        .await
        .unwrap_err();
    assert_eq!(error.kind, oxleaf::ErrorKind::PermissionDenied);
    let error = app
        .as_user("vera")
        .read_json("commerce_admin_variant_list", input)
        .await
        .unwrap_err();
    assert_eq!(error.kind, oxleaf::ErrorKind::PermissionDenied);
}

#[laravel::test]
async fn ac_padmin_24_one_audited_change_per_edit_and_live_prices_on_the_next_quote() {
    let (builder, received) = fixture::listen(builder());
    let app = builder.build().await;
    fixture::live_hoodie(&app).await;
    let list = fixture::retail(&app).await;
    let leaf = app.id("product.hoodie");
    let ada = app.as_user("ada");
    let start = received.all().len();
    let created = ada
        .dispatch_json(
            "commerce_admin_variant_create",
            json!({
                "leaf":leaf, "sku":"HO-LIVE"
            }),
        )
        .await
        .unwrap();
    let price = json!({
        "leaf":leaf, "variant":created["id"], "price_list":list.id, "currency":"EUR",
        "min_quantity":"1", "amount":"14,95"
    });
    ada.dispatch_json("commerce_admin_price_set", price.clone())
        .await
        .unwrap();
    ada.dispatch_json("commerce_admin_price_set", price.clone())
        .await
        .unwrap();
    let mut invalid = price;
    invalid["amount"] = json!("-1");
    ada.dispatch_json("commerce_admin_price_set", invalid)
        .await
        .unwrap_err();

    let site = app
        .resolve::<oxleaf::site::SiteRegistry>()
        .site("demo-en")
        .cloned()
        .unwrap();
    let id = oxleaf::id::LeafId::from_uuid(leaf).unwrap();
    let offers = app
        .scope(async || crate::storefront::offers(&site, &[id]).await)
        .await
        .unwrap();
    assert_eq!(json!(offers)[0]["from"]["EUR"]["amount"], 1495);
    let events = received.all();
    let emitted = &events[start..];
    assert_eq!(emitted.len(), 2);
    assert_eq!(emitted[0].0, "VariantCreated");
    assert_eq!(emitted[1].0, "PricesSet");
    for (_, event) in emitted {
        assert_eq!(
            event["actor"],
            json!({"kind":"user","user":app.id("user.ada")})
        );
        assert_eq!(event["source"], "admin");
    }
    let audit = ada.read_json("audit_list", json!({})).await.unwrap();
    let items = audit["items"].as_array().unwrap();
    assert_eq!(items[0]["action"], "SetAdminPrice");
    assert_eq!(items[1]["action"], "CreateAdminVariant");
}
