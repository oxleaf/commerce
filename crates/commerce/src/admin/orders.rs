//! Orders belong to their original market. Permissions follow the individual order site.

use oxleaf::Error;
use oxleaf::action::ExtensionBuilder;
use oxleaf::admin::resource::{Column, Permission, Resource, Text, Tone};
use oxleaf::auth::Capability;
use oxleaf_money::{Currency, Decimal};

use crate::capabilities::ORDERS_VIEW;
use crate::ops::{Target, errors};

mod detail;
mod history;
mod index;

pub(super) fn register(ext: &mut ExtensionBuilder) {
    index::register(ext);
    detail::register(ext);
    history::register(ext);
    ext.resource(
        Resource::new("orders", ("Orders", "Bestellingen"))
            .singular(("Order", "Bestelling"))
            .needs([Permission::Capability(Capability::Extension(ORDERS_VIEW))])
            .title("number")
            .audit_target(Target::Order.kind())
            .index(index::table())
            .detail(history::tabs(detail::page())),
    );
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
