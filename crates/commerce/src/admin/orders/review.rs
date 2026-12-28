use std::collections::{BTreeMap, btree_map::Entry};

use laravel::{str::Uuid, time::Timestamp};
use oxleaf::Error;
use oxleaf::admin::resource::{Column, Cond, Confirm, Control, Ref, Success, Table, Text, Tone};
use oxleaf::audit::{ActorRef, actor_ref};
use oxleaf::storage::Storage;
use serde::Serialize;
use serde_json::json;

use crate::ops::{errors, input::WireTime};
use crate::payments::reads::PaymentSummary;

struct ReviewReason {
    key: &'static str,
    warning: &'static str,
    label: (&'static str, &'static str),
    action: (&'static str, &'static str),
    confirmation: (&'static str, &'static str),
}

const REASONS: [ReviewReason; 3] = [
    ReviewReason {
        key: "chargeback",
        warning: "attention.chargeback",
        label: ("Chargeback", "Terugboeking"),
        action: ("Review chargeback", "Terugboeking beoordelen"),
        confirmation: (
            "Review chargeback on {payment}?",
            "Terugboeking voor {payment} beoordelen?",
        ),
    },
    ReviewReason {
        key: "late_payment",
        warning: "attention.late_payment",
        label: ("Late payment", "Te late betaling"),
        action: ("Review late payment", "Te late betaling beoordelen"),
        confirmation: (
            "Review late payment on {payment}?",
            "Te late betaling voor {payment} beoordelen?",
        ),
    },
    ReviewReason {
        key: "duplicate_payment",
        warning: "attention.duplicate_payment",
        label: ("Duplicate payment", "Dubbele betaling"),
        action: ("Review duplicate payment", "Dubbele betaling beoordelen"),
        confirmation: (
            "Review duplicate payment on {payment}?",
            "Dubbele betaling voor {payment} beoordelen?",
        ),
    },
];

pub(super) fn controls(mut table: Table) -> Table {
    let mut reviewer = Column::datetime("reviewed_at", ("Last review", "Beoordeling"))
        .secondary(
            "{reviewed_by.name}",
            Cond::NotNull(Ref::Row("reviewed_by.name")),
        )
        .with_badge(
            Cond::NotNull(Ref::Row("reviewed_by.token_name")),
            Tone::Neutral,
            Text::from(("Agent {name}", "Agent {name}"))
                .arg("name", Ref::Row("reviewed_by.token_name")),
        );
    for reason in REASONS {
        reviewer = reviewer.with_badge(
            Cond::Eq(Ref::Row("reviewed_reason"), json!(reason.key)),
            Tone::Neutral,
            reason.label,
        );
        table = table.row_control(control(&reason));
    }
    table.column(reviewer)
}

fn control(reason: &ReviewReason) -> Control {
    let title = Text::from(reason.confirmation).arg("payment", Ref::Row("payment_reference"));
    Control::dispatch("commerce_payment_review", reason.action)
        .input("payment", Ref::Row("id"))
        .input("base_version", Ref::Row("version"))
        .input("reason", Ref::Value(json!(reason.key)))
        .visible_when(Cond::All(vec![
            Cond::Eq(Ref::Row("can_manage"), json!(true)),
            Cond::Eq(Ref::Row(reason.warning), json!(true)),
        ]))
        .confirm(Confirm::new(title).text((
            "Record the review of this issue. No money will move.",
            "Leg de beoordeling van deze melding vast. Er wordt geen geld verplaatst.",
        )))
        .success(Success::toast((
            "Financial review recorded.",
            "Financiële beoordeling vastgelegd.",
        )))
        .error("stale_version", (
            "This payment changed. Reload the order before trying again.",
            "Deze betaling is gewijzigd. Laad de bestelling opnieuw voordat je het weer probeert.",
        ))
        .error("conflict:payment_review", (
            "This issue is no longer open. Reload the order.",
            "Deze melding staat niet meer open. Laad de bestelling opnieuw.",
        ))
}

#[derive(Default, Serialize, schemars::JsonSchema)]
pub(super) struct Latest {
    #[serde(rename = "reviewed_reason")]
    reason: Option<String>,
    #[serde(rename = "reviewed_by")]
    by: Option<ActorRef>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    #[serde(rename = "reviewed_at")]
    at: Option<Timestamp>,
}

pub(super) async fn latest(payments: &[PaymentSummary]) -> Result<BTreeMap<Uuid, Latest>, Error> {
    if !payments.iter().any(|payment| payment.reviewed_at.is_some()) {
        return Ok(BTreeMap::new());
    }
    let storage = laravel::resolve::<dyn Storage>()
        .await
        .map_err(errors::internal)?;
    let mut transaction = storage.begin().await?;
    let mut actors = BTreeMap::new();
    let mut result = BTreeMap::new();
    for payment in payments {
        let (Some(reason), Some(reviewer), Some(at)) = (
            &payment.reviewed_reason,
            &payment.reviewed_by,
            payment.reviewed_at,
        ) else {
            continue;
        };
        let actor = match actors.entry((reviewer.kind.as_str(), reviewer.id)) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let mut actor = actor_ref(&mut transaction, &reviewer.kind, reviewer.id).await?;
                if actor.name.is_none() {
                    actor.name = actor.user.map(|user| user.to_string());
                }
                if actor.token_name.is_none() {
                    actor.token_name = actor.token.map(|token| token.to_string());
                }
                entry.insert(actor)
            }
        };
        result.insert(
            payment.id,
            Latest {
                reason: Some(reason.clone()),
                by: Some(actor.clone()),
                at: Some(at),
            },
        );
    }
    transaction.rollback().await?;
    Ok(result)
}
