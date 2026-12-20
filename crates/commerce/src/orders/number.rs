//! The installation's monthly order numbers.

use laravel::db::{self, col, values};
use laravel::time::Timestamp;
use oxleaf::Error;

use crate::catalog::db_failed;
use crate::markets::CommerceSettings;

const SEQUENCES: &str = "commerce_order_sequences";

/// Allocate inside the placement transaction. The upsert takes the write lock even for
/// the first order of a month and keeps it until the order commits or rolls back.
pub(crate) async fn allocate(settings: &CommerceSettings, now: Timestamp) -> Result<String, Error> {
    let local = settings.order_number_timezone.to_datetime(now);
    let year_month = i32::from(local.year()) * 100 + i32::from(local.month());
    db::table(SEQUENCES)
        .upsert(
            values! { year_month: year_month, last_number: 1_i64 },
            ["year_month"],
            values! { last_number: col("commerce_order_sequences.last_number") + 1_i64 },
        )
        .await
        .map_err(db_failed)?;
    let sequence: i64 = db::table(SEQUENCES)
        .use_write_connection()
        .select(["last_number"])
        .filter(col("year_month").eq(year_month))
        .first_or_fail()
        .await
        .map_err(db_failed)?;

    let prefix = &settings.order_number_prefix;
    let year = local.year().rem_euclid(100);
    let month = local.month();
    Ok(format!("{prefix}{year:02}{month:02}{sequence:03}"))
}
