use laravel::crypt::Encrypter;
use laravel::db::{self, Transaction, col, values};
use laravel::str::Uuid;
use laravel::stream::TryStreamExt;
use serde::Deserialize;

use crate::orders::email_index;

const ORDERS: &str = "commerce_orders";

#[derive(Deserialize)]
struct Customer {
    email: String,
}

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .alter(ORDERS, |table| {
            table.string("email_index").length(64).nullable();
        })
        .await?;
    backfill().await?;
    tx.schema()
        .alter(ORDERS, |table| {
            table.index(["market", "email_index"]);
        })
        .await
}

async fn backfill() -> laravel::Result<()> {
    let mut pages = db::table(ORDERS)
        .select(["id", "customer"])
        .chunk_by_id::<(Uuid, String)>(250, "id");
    let Some(mut rows) = pages.try_next().await? else {
        return Ok(());
    };

    let safe_error = || laravel::Error::msg("Could not index a Commerce order's customer email.");
    let encrypter = Encrypter::from_config(&laravel::config().app).map_err(|_| safe_error())?;
    loop {
        for (id, encrypted) in rows {
            let customer: Customer = encrypter.decrypt(&encrypted).map_err(|_| safe_error())?;
            let email_index = email_index::for_key(&customer.email, encrypter.key())?;
            db::table(ORDERS)
                .filter(col("id").eq(id))
                .update(values! { email_index: email_index })
                .await?;
        }
        let Some(next) = pages.try_next().await? else {
            return Ok(());
        };
        rows = next;
    }
}
