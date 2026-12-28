//! Orders belong to their original market. Permissions follow the individual order site.

use oxleaf::action::{ExtensionBuilder, ReadCx};
use oxleaf::admin::resource::{Column, Permission, Resource, Text, Tone};
use oxleaf::auth::Capability;
use oxleaf::{Error, ErrorKind};
use oxleaf_money::{Currency, Decimal};

use crate::capabilities::{ORDERS_MANAGE, ORDERS_VIEW};
use crate::ops::{Target, errors};

mod detail;
mod history;
mod index;
mod refund;
mod refund_history;
mod review;

pub(super) fn register(ext: &mut ExtensionBuilder) {
    index::register(ext);
    detail::register(ext);
    history::register(ext);
    refund_history::register(ext);
    refund::register(ext);
    ext.resource(
        Resource::new("orders", ("Orders", "Bestellingen"))
            .singular(("Order", "Bestelling"))
            .needs([Permission::Capability(Capability::Extension(ORDERS_VIEW))])
            // Oxleaf uses the same key member for the index and every related table.
            .record_key("row_key")
            .title("number")
            .audit_target(Target::Order.kind())
            .index(index::table())
            .detail(history::tabs(detail::page())),
    );
}

async fn can_manage(cx: &ReadCx<'_>, site: &str) -> Result<bool, Error> {
    match cx
        .access()
        .capability(cx.principal(), ORDERS_MANAGE.into(), Some(site))
        .await
    {
        Ok(()) => Ok(true),
        Err(error) if error.kind == ErrorKind::PermissionDenied => Ok(false),
        Err(error) => Err(error),
    }
}

fn status_tones() -> Vec<(&'static str, Tone, Text)> {
    vec![
        (
            "awaiting_payment",
            Tone::Warning,
            ("Awaiting payment", "Wacht op betaling").into(),
        ),
        ("paid", Tone::Success, ("Paid", "Betaald").into()),
        (
            "fulfilled",
            Tone::Success,
            ("Fulfilled", "Afgehandeld").into(),
        ),
        (
            "cancelled",
            Tone::Neutral,
            ("Cancelled", "Geannuleerd").into(),
        ),
        ("expired", Tone::Neutral, ("Expired", "Verlopen").into()),
    ]
}

fn status_column() -> Column {
    status_tones().into_iter().fold(
        Column::badge("status", ("Status", "Status")),
        |column, (value, tone, text)| column.tone(value, tone, text),
    )
}

fn money(minor: i64, currency: &str) -> Result<String, Error> {
    let currency = Currency::from_code(currency).map_err(errors::internal)?;
    let value = Decimal::new(minor, u32::from(currency.exponent()));
    Ok(format!("{currency} {value}"))
}
