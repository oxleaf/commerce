//! Month boundaries, configuration and transaction behavior of the order sequence.

use laravel::db::{self, values};
use oxleaf::testing::TestApp;

use super::ac_orders::{EN, shop, shop_configure};
use super::fixture;
use super::order_numbers::place_number;
use crate::CommerceBuilder;
use crate::markets::check;
use crate::ops::errors;
use crate::orders::number::allocate;

async fn at_year_end(app: &TestApp) -> String {
    app.clock()
        .set("2026-12-31T23:15:00Z".parse().expect("year end"));
    place_number(app, EN).await
}

#[laravel::test]
async fn ac_order_28_the_calendar_month_uses_the_installation_timezone_and_numbers_grow_past_999() {
    let utc = shop().await;
    assert_eq!(at_year_end(&utc).await, "ORD-2612001");

    let amsterdam = shop_configure(|c| {
        c.order_number_timezone("Europe/Amsterdam");
    })
    .await;
    assert_eq!(at_year_end(&amsterdam).await, "ORD-2701001");

    for zone in ["Europe/Not_A_City", "Etc/Unknown"] {
        let Err(failure) = fixture::builder(|c| {
            c.order_number_timezone(zone);
        })
        .try_build()
        .await
        else {
            panic!("the boot accepted {zone}");
        };
        assert_eq!(
            failure.message,
            format!("oxleaf-commerce: invalid order number time zone: {zone}")
        );
    }

    // Only the January sequence exists in the Amsterdam shop.
    amsterdam
        .scope(async || {
            db::table("commerce_order_sequences")
                .update(values! { last_number: 998_i64 })
                .await
        })
        .await
        .expect("seed January up to 998");
    assert_eq!(at_year_end(&amsterdam).await, "ORD-2701999");
    assert_eq!(at_year_end(&amsterdam).await, "ORD-27011000");
}

#[laravel::test]
async fn rolling_back_and_changing_the_prefix_leave_the_next_number_intact() {
    let app = fixture::catalog().await;
    app.clock()
        .set("2027-01-01T00:00:00Z".parse().expect("January"));
    let next = async || {
        fixture::run_op(&app, async |cx| allocate(cx.settings, cx.now).await)
            .await
            .expect("allocate")
    };
    assert_eq!(next().await, "ORD-2701001");

    let rollback: Result<(), oxleaf::Error> = fixture::run_op(&app, async |cx| {
        assert_eq!(
            allocate(cx.settings, cx.now)
                .await
                .expect("number before rollback"),
            "ORD-2701002"
        );
        Err(errors::internal("roll back the placement"))
    })
    .await;
    assert_eq!(
        rollback.expect_err("rollback").kind,
        oxleaf::ErrorKind::Internal
    );

    let mut builder = CommerceBuilder::default();
    builder.order_number_prefix("WEB-");
    let changed = check(&builder, &[], &[]).expect("a new prefix");
    let after = fixture::run_op(&app, async |cx| allocate(&changed, cx.now).await)
        .await
        .expect("allocate with the new prefix");
    assert_eq!(after, "WEB-2701002");
    assert_eq!(next().await, "ORD-2701003");
}
