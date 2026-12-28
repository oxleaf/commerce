//! Refunds recorded against a single order's payment attempts.

use laravel::db::{self, col};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{ExtensionBuilder, ReadCx};
use oxleaf::admin::resource::{Column, Ref, Section, Table, Tone};
use oxleaf::query::Page;
use serde::{Deserialize, Serialize};

use crate::capabilities::ORDERS_VIEW;
use crate::catalog::db_failed;
use crate::ops::input::{Paging, WireTime};
use crate::orders::reads::authorized_order;
use crate::payments::{reference, refunds::source};

const READ: &str = "commerce_admin_order_refunds";
const LABEL: (&str, &str) = ("Refunds", "Terugbetalingen");

pub(super) fn register(ext: &mut ExtensionBuilder) {
    ext.read::<OrderRefunds>();
}

pub(super) fn section() -> Section {
    Section::Related {
        name: "refunds",
        heading: Some(LABEL.into()),
        table: Table::read(READ)
            .input("order", Ref::Record("id"))
            .caption(LABEL)
            .empty(("No refunds yet.", "Nog geen terugbetalingen."))
            .column(Column::text(
                "payment_reference",
                ("Payment reference", "Betaalreferentie"),
            ))
            .column(Column::datetime(
                "created_at",
                ("Recorded at", "Vastgelegd op"),
            ))
            .column(Column::text("amount", ("Amount", "Bedrag")))
            .column(
                Column::badge("source", ("Origin", "Herkomst"))
                    .tone("commerce", Tone::Neutral, ("Commerce", "Commerce"))
                    .tone(
                        "dashboard",
                        Tone::Neutral,
                        ("Provider dashboard", "Dashboard van de betaalprovider"),
                    ),
            )
            .column(status()),
    }
}

fn status() -> Column {
    Column::badge("status", ("Refund status", "Status terugbetaling"))
        .tone("requested", Tone::Neutral, ("Requested", "Aangevraagd"))
        .tone(
            "submitting",
            Tone::Neutral,
            ("Submitting", "Wordt ingediend"),
        )
        .tone("queued", Tone::Warning, ("Queued", "In de wachtrij"))
        .tone("pending", Tone::Warning, ("Pending", "In afwachting"))
        .tone(
            "processing",
            Tone::Warning,
            ("Processing", "In behandeling"),
        )
        .tone("uncertain", Tone::Warning, ("Unconfirmed", "Onbevestigd"))
        .tone("refunded", Tone::Success, ("Refunded", "Terugbetaald"))
        .tone("failed", Tone::Danger, ("Failed", "Mislukt"))
        .tone("canceled", Tone::Neutral, ("Cancelled", "Geannuleerd"))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct OrderRefunds {
    order: Uuid,
    page: Option<u32>,
    per_page: Option<u32>,
}

read!(OrderRefunds -> Page<RefundRow>, READ, ORDERS_VIEW);

impl OrderRefunds {
    async fn run(self, cx: &ReadCx<'_>) -> Result<Page<RefundRow>, Error> {
        let order = authorized_order(cx, self.order).await?;
        let paging = Paging::checked(self.page, self.per_page)?;
        let matching = db::table("commerce_refunds as r")
            .use_write_connection()
            .join(
                "commerce_payments as p",
                col("p.id").eq(col("r.payment_id")),
            )
            .filter(col("p.order_id").eq(order.id));

        let total = matching.count().await.map_err(db_failed)?;
        let refunds: Vec<RefundEntry> = matching
            .select([
                "r.id",
                "p.attempt_number",
                "r.created_at",
                "r.amount",
                "r.currency",
                "r.status",
                "r.created_by_kind",
            ])
            .order_by(col("r.created_at").desc())
            .order_by(col("r.id").desc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        let items = refunds
            .into_iter()
            .map(|refund| refund.for_order(&order.number))
            .collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }
}

#[derive(db::FromRow)]
struct RefundEntry {
    id: Uuid,
    attempt_number: i64,
    created_at: Timestamp,
    amount: i64,
    currency: String,
    status: String,
    created_by_kind: String,
}

impl RefundEntry {
    fn for_order(self, number: &str) -> Result<RefundRow, Error> {
        Ok(RefundRow {
            id: self.id,
            row_key: self.id,
            payment_reference: reference(number, self.attempt_number),
            created_at: self.created_at,
            amount: super::money(self.amount, &self.currency)?,
            status: self.status,
            source: source(&self.created_by_kind),
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct RefundRow {
    id: Uuid,
    row_key: Uuid,
    payment_reference: String,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    created_at: Timestamp,
    amount: String,
    status: String,
    source: &'static str,
}
