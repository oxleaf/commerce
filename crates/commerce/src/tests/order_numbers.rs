//! Order numbers share one monthly sequence across the installation.

use oxleaf::testing::TestApp;
use serde_json::json;

use super::ac_orders::{EN, NL, add, input, ok, order, place, place_on, review, shop};

pub(super) async fn place_number(app: &TestApp, site: &str) -> String {
    let cookie = add(app, site, 1).await;
    let placed = place_on(app, site, &cookie, input()).await;
    placed["number"]
        .as_str()
        .expect("an order number")
        .to_owned()
}

#[laravel::test]
async fn ac_order_13_one_monthly_sequence_across_sites_keeps_cancelled_numbers() {
    let app = shop().await;
    let first = place_number(&app, EN).await;
    assert_eq!(first, "ORD-2612001");
    let placed = order(&app, &first).await;
    app.as_user("ada")
        .dispatch_json(
            "commerce_order_cancel",
            json!({"order": placed["id"], "base_version": placed["version"]}),
        )
        .await
        .expect("cancel the unpaid order");
    assert_eq!(place_number(&app, NL).await, "ORD-2612002");

    app.clock()
        .set("2027-01-01T00:00:00Z".parse().expect("January"));
    let prepare = async |site: &str| {
        let cookie = add(&app, site, 1).await;
        let checked = ok(&review(&app, site, &cookie, input()).await);
        let token = checked["confirmation"]
            .as_str()
            .expect("confirmation")
            .to_owned();
        (cookie, token)
    };
    let (english, first_review) = prepare(EN).await;
    let (dutch, second_review) = prepare(NL).await;
    let (a, b) = laravel::task::join!(
        Box::pin(place(&app, EN, &english, &first_review)),
        Box::pin(place(&app, NL, &dutch, &second_review)),
    );
    let (a, b) = (ok(&a), ok(&b));
    let mut january = [a["number"].as_str(), b["number"].as_str()];
    january.sort();
    assert_eq!(january, [Some("ORD-2701001"), Some("ORD-2701002")]);
}
