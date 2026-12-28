use laravel::db::{self, Transaction, col, values};

const PAYMENTS: &str = "commerce_payments";

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // SQLite needs a constant default to add a required column without rebuilding the
    // table that refunds reference. New attempts always supply their allocated number.
    tx.schema()
        .alter(PAYMENTS, |table| {
            table.big_integer("attempt_number").default(1);
        })
        .await?;

    let numbered = db::table(PAYMENTS).select(["id"]).add_select([db::raw!(
        "row_number() over (partition by order_id order by created_at, id)"
    )
    .alias("attempt_number")]);
    db::table(PAYMENTS)
        .update_from(
            db::sub(numbered, "numbered"),
            col("numbered.id").eq(col("commerce_payments.id")),
            values! {attempt_number: col("numbered.attempt_number")},
        )
        .await?;

    tx.schema()
        .alter(PAYMENTS, |table| {
            table.unique(["order_id", "attempt_number"]);
        })
        .await
}
