//! Who may use commerce (spec `catalog.md` 10) on the `commerce_access` fixture: the checks of
//! [`crate::access`] with the users of spec 15.

use std::sync::Arc;

use oxleaf::action::{ContentEvent, Principal};
use oxleaf::auth::Access;
use oxleaf::id::UserId;
use oxleaf::testing::TestApp;
use oxleaf::{Error, ErrorKind};
use serde_json::{Value, json};

use super::fixture;
use crate::access::{
    Guarded, holds_on_any_site, require, require_on_every_site, sites_of_markets, viewable_markets,
};
use crate::capabilities::{CATALOG_MANAGE, PRICES_MANAGE, PRICES_VIEW};
use crate::markets::CommerceSettings;

/// A principal of the app with its access, as an action or a read sees them.
struct Checked {
    access: Arc<Access>,
    principal: Principal,
}

impl Guarded for Checked {
    fn access(&self) -> &Access {
        &self.access
    }

    fn principal(&self) -> &Principal {
        &self.principal
    }
}

/// The fixture user `name` in the admin.
fn checked(app: &TestApp, name: &str) -> Checked {
    let user = UserId::from_uuid(app.id(&format!("user.{name}"))).expect("a user id");
    Checked {
        access: app.resolve::<Access>(),
        principal: Principal::admin(user),
    }
}

/// The app of the fixture, without its content: the checks read only roles and assignments.
async fn app() -> TestApp {
    fixture::access_builder().build().await
}

/// The `permission` and `site` of a `PermissionDenied`.
fn denial(error: &Error) -> (Value, Value) {
    assert_eq!(error.kind, ErrorKind::PermissionDenied, "{error:?}");
    let json = error.to_json();
    (
        json["error"]["permission"].clone(),
        json["error"]["site"].clone(),
    )
}

#[laravel::test]
async fn an_install_wide_capability_is_held_through_a_role_on_one_site() {
    let app = app().await;
    let sam = checked(&app, "sam");

    let held = app
        .scope(async || require(&sam, CATALOG_MANAGE).await)
        .await;

    assert_eq!(held, Ok(()));
}

#[laravel::test]
async fn an_install_wide_capability_that_is_not_held_is_denied_without_a_site() {
    let app = app().await;
    let eddie = checked(&app, "eddie");

    let error = app
        .scope(async || require(&eddie, CATALOG_MANAGE).await)
        .await
        .expect_err("eddie holds no commerce capability");

    assert_eq!(
        denial(&error),
        (json!("commerce.catalog.manage"), Value::Null)
    );
}

#[laravel::test]
async fn the_sites_of_markets_follow_the_markets_by_handle_each_once() {
    let app = app().await;
    let settings = app.resolve::<CommerceSettings>();

    let sites = sites_of_markets(&settings, &["uk", "eu", "eu", "unknown"]);

    assert_eq!(sites, ["demo-en", "demo-nl", "brand-b-en"]);
}

#[laravel::test]
async fn a_capability_on_every_site_is_denied_on_the_first_site_not_held() {
    let app = app().await;
    let sam = checked(&app, "sam");

    let error = app
        .scope(async || {
            require_on_every_site(
                &sam.access,
                &sam.principal,
                PRICES_MANAGE,
                &["demo-en", "demo-nl", "brand-b-en"],
            )
            .await
        })
        .await
        .expect_err("sam manages prices on demo-en only");

    assert_eq!(
        denial(&error),
        (json!("commerce.prices.manage"), json!("demo-nl"))
    );
}

#[laravel::test]
async fn a_role_on_a_site_group_holds_a_capability_on_each_of_its_sites() {
    let app = app().await;
    let max = checked(&app, "max");

    let held = app
        .scope(async || {
            require_on_every_site(
                &max.access,
                &max.principal,
                PRICES_MANAGE,
                &["demo-en", "demo-nl"],
            )
            .await
        })
        .await;
    let beyond = app
        .scope(async || {
            require_on_every_site(
                &max.access,
                &max.principal,
                PRICES_MANAGE,
                &["demo-en", "demo-nl", "brand-b-en"],
            )
            .await
        })
        .await
        .expect_err("max manages prices on the group demo only");

    assert_eq!(held, Ok(()));
    assert_eq!(
        denial(&beyond),
        (json!("commerce.prices.manage"), json!("brand-b-en"))
    );
}

#[laravel::test]
async fn a_capability_on_any_site_is_held_when_one_site_has_it() {
    let app = app().await;
    let vera = checked(&app, "vera");
    let holds = async |sites: &[&str]| {
        app.scope(async || {
            holds_on_any_site(&vera.access, &vera.principal, PRICES_VIEW, sites).await
        })
        .await
    };

    assert_eq!(holds(&["demo-nl", "demo-en"]).await, Ok(true));
    assert_eq!(holds(&["demo-nl", "brand-b-en"]).await, Ok(false));
    assert_eq!(holds(&[]).await, Ok(false));
}

#[laravel::test]
async fn the_viewable_markets_are_those_with_prices_view_on_a_site() {
    let app = app().await;
    let settings = app.resolve::<CommerceSettings>();
    let markets = async |name: &str| {
        let user = checked(&app, name);
        app.scope(async || viewable_markets(&user.access, &user.principal, &settings).await)
            .await
            .expect("the markets")
    };

    assert_eq!(markets("ada").await, ["eu", "uk"]);
    assert_eq!(markets("vera").await, ["eu"]);
    assert_eq!(markets("max").await, ["eu"]);
    assert_eq!(markets("eddie").await, Vec::<String>::new());
}

#[laravel::test]
async fn the_fixture_has_the_lists_of_the_catalog_and_uk_retail() {
    let (_app, lists) = fixture::commerce_access().await;

    let handles: Vec<&str> = lists.iter().map(|list| list.handle.as_str()).collect();
    assert_eq!(handles, ["retail", "dealers", "acme", "uk-retail"]);
    assert_eq!(lists[3].markets, ["uk"]);
    assert_eq!(lists[3].base_currency.code(), "GBP");
}

#[laravel::test]
async fn the_listener_leaves_the_events_of_core_out() {
    let (builder, received) = fixture::listen(fixture::builder(fixture::configure));
    let app = builder.build().await;
    fixture::hoodie(&app).await;

    app.as_user("ada")
        .dispatch_json("leaf_delete", json!({ "leaf": app.id("product.hoodie") }))
        .await
        .expect("ada trashes the leaf");

    let core: Vec<&str> = app.events().iter().map(ContentEvent::name).collect();
    assert_eq!(core, ["LeafTrashed"]);
    assert_eq!(received.all(), Vec::new());
}
