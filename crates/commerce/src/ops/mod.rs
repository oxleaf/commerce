//! The shared shape of every operation.
//!
//! Each write is an input struct with `pub(crate)` methods `validate` and `execute`, and each
//! lookup an input struct with `run`. They take an [`OpCx`] and return [`oxleaf::Error`] with
//! core's kinds ([`errors`]); [`input`] holds the input types they share and [`leaves`] the
//! purchasable-leaf check, so the `Action` and `Read` implementations only delegate.
//! `execute` writes with the framework's query builder on the default connection, inside the
//! framework transaction its caller runs it in, and returns an [`Outcome`] built by [`changed`],
//! with the action's one event, or [`Outcome::unchanged`], with none.

pub(crate) mod audit;
#[cfg(test)]
pub(crate) mod decode;
pub(crate) mod errors;
pub(crate) mod input;
pub(crate) mod leaves;
#[cfg(test)]
mod run;
pub(crate) mod time;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::action::{
    Actor, AuditDraft, AuditTargetDraft, ContentEvent, EventMeta, Outcome, Source,
};
use oxleaf::audit::TargetKind;
use oxleaf::schema::Label;
use oxleaf::storage::StorageRead;
use serde_json::Value;

use crate::markets::CommerceSettings;

#[cfg(test)]
pub(crate) use run::run_in_transaction;

/// Store only a one-way digest of an opaque cookie or checkout confirmation.
pub(crate) fn digest(token: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;

    Sha256::digest(token.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// What every operation runs with: the moment it runs at, who runs it through which source for
/// which action, core's storage for reading leaves, and the checked configuration. Actions and
/// reads build it from the `ActionCx` or `ReadCx`; the tests from their app.
#[derive(Clone, Copy)]
pub(crate) struct OpCx<'a> {
    /// The operation's now: every time it writes is this value.
    pub(crate) now: Timestamp,
    /// Who runs the operation: every row it changes names this actor as its last writer.
    pub(crate) actor: Actor,
    /// The channel the operation came through: the admin, the CLI, MCP or an extension's code.
    pub(crate) source: Source,
    /// The struct name of the action that runs the operation (`CreateVariant`), which its event
    /// names.
    pub(crate) action: &'static str,
    /// Reads the state of the framework transaction the operation runs in.
    pub(crate) storage: &'a dyn StorageRead,
    pub(crate) settings: &'a CommerceSettings,
}

impl OpCx<'_> {
    /// The meta of the event the operation emits: its action, actor and source, at its now.
    pub(crate) fn event_meta(&self) -> EventMeta {
        EventMeta {
            action: self.action.to_owned(),
            actor: self.actor,
            source: self.source,
            at: self.now,
        }
    }

    /// The `updated_by_kind` column of the actor, as core stores it.
    pub(crate) const fn updated_by_kind(&self) -> &'static str {
        match self.actor {
            Actor::User { .. } => "user",
            Actor::Token { .. } => "token",
            Actor::System => "system",
            Actor::Extension { .. } => "extension",
        }
    }

    /// The `updated_by_id` column of the actor: the user's or token's id.
    pub(crate) fn updated_by_id(&self) -> Option<Uuid> {
        match self.actor {
            Actor::User { user } => Some(user.as_uuid()),
            Actor::Token { token, .. } => Some(token.as_uuid()),
            Actor::System | Actor::Extension { .. } => None,
        }
    }
}

/// What an audit entry of commerce is about: one target kind per table an action changes,
/// registered under the extension's namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Order,
    Cart,
    Option,
    Variant,
    CustomerGroup,
    Company,
    PriceList,
    ExchangeRate,
    TaxZone,
    TaxRate,
    ShippingMethod,
}

impl Target {
    /// Every target kind, for the extension's registration.
    pub(crate) const ALL: [Target; 11] = [
        Target::Order,
        Target::Cart,
        Target::Option,
        Target::Variant,
        Target::CustomerGroup,
        Target::Company,
        Target::PriceList,
        Target::ExchangeRate,
        Target::TaxZone,
        Target::TaxRate,
        Target::ShippingMethod,
    ];

    /// The key: `commerce.variant`.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Target::Order => "commerce.order",
            Target::Cart => "commerce.cart",
            Target::Option => "commerce.option",
            Target::Variant => "commerce.variant",
            Target::CustomerGroup => "commerce.customer_group",
            Target::Company => "commerce.company",
            Target::PriceList => "commerce.price_list",
            Target::ExchangeRate => "commerce.exchange_rate",
            Target::TaxZone => "commerce.tax_zone",
            Target::TaxRate => "commerce.tax_rate",
            Target::ShippingMethod => "commerce.shipping_method",
        }
    }

    /// The audit target kind of the key.
    pub(crate) fn kind(self) -> TargetKind {
        TargetKind::extension(self.key())
    }

    /// The English and Dutch label of the kind.
    pub(crate) fn label(self) -> Label {
        let (en, nl) = match self {
            Target::Order => ("Order", "Bestelling"),
            Target::Cart => ("Cart", "Winkelwagen"),
            Target::Option => ("Option", "Optie"),
            Target::Variant => ("Variant", "Variant"),
            Target::CustomerGroup => ("Customer group", "Klantgroep"),
            Target::Company => ("Company", "Bedrijf"),
            Target::PriceList => ("Price list", "Prijslijst"),
            Target::ExchangeRate => ("Exchange rate", "Wisselkoers"),
            Target::TaxZone => ("Tax zone", "Btw-zone"),
            Target::TaxRate => ("Tax rate", "Btw-tarief"),
            Target::ShippingMethod => ("Shipping method", "Verzendmethode"),
        };
        Label::new(en).with("nl", nl)
    }
}

/// The outcome of an `execute` that changed something: its output, the audit draft of its target
/// with no site, and `event`, the action's one event, which the dispatcher emits after the commit.
/// `label` names the target by its kind (an option's handle, a variant's SKU, a rate's pair
/// `EUR/USD`); `id` is `None` only for a target that is no single record, such as a rate import;
/// `details` is a JSON object.
pub(crate) fn changed<O>(
    output: O,
    target: Target,
    id: Option<Uuid>,
    label: impl Into<String>,
    details: Value,
    event: impl ContentEvent,
) -> Outcome<O> {
    Outcome::changed(
        output,
        audit(target, id, label, details),
        vec![Box::new(event)],
    )
}

/// The audit draft of a change of `target`.
fn audit(target: Target, id: Option<Uuid>, label: impl Into<String>, details: Value) -> AuditDraft {
    AuditDraft {
        target: Some(AuditTargetDraft {
            kind: target.kind(),
            id,
            label: label.into(),
        }),
        details,
        ..AuditDraft::default()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn each_target_has_the_key_of_spec_11() {
        let keys: Vec<&str> = Target::ALL.iter().map(|target| target.key()).collect();

        assert_eq!(
            keys,
            [
                "commerce.order",
                "commerce.cart",
                "commerce.option",
                "commerce.variant",
                "commerce.customer_group",
                "commerce.company",
                "commerce.price_list",
                "commerce.exchange_rate",
                "commerce.tax_zone",
                "commerce.tax_rate",
                "commerce.shipping_method",
            ]
        );
        assert_eq!(Target::Variant.kind().as_str(), "commerce.variant");
    }

    /// An event of a test action, with the variant it is about.
    #[derive(Debug)]
    struct Probed {
        meta: EventMeta,
        variant: Uuid,
    }

    impl ContentEvent for Probed {
        fn name(&self) -> &'static str {
            "Probed"
        }

        fn meta(&self) -> &EventMeta {
            &self.meta
        }

        fn to_json(&self) -> Value {
            self.meta
                .json(self.name(), json!({ "variant": self.variant }))
        }
    }

    fn variant() -> Uuid {
        "0b7c0000-0000-4000-8000-000000000001"
            .parse()
            .expect("an id")
    }

    fn at() -> Timestamp {
        "2026-12-08T16:00:00Z".parse().expect("a time")
    }

    #[test]
    fn a_change_carries_its_audit_target_details_and_its_one_event() {
        let id = variant();
        let meta = EventMeta {
            action: "CreateVariant".to_owned(),
            actor: Actor::System,
            source: Source::Cli,
            at: at(),
        };

        let outcome = changed(
            7,
            Target::Variant,
            Some(id),
            "HO-RED",
            json!({ "sku": "HO-RED" }),
            Probed { meta, variant: id },
        );

        assert_eq!(outcome.output, 7);
        assert!(outcome.changed);
        assert!(outcome.audit_entry);
        assert_eq!(
            outcome.audit,
            AuditDraft {
                target: Some(AuditTargetDraft {
                    kind: TargetKind::extension("commerce.variant"),
                    id: Some(id),
                    label: "HO-RED".to_owned(),
                }),
                site: None,
                site_group: None,
                details: json!({ "sku": "HO-RED" }),
            }
        );
        let events: Vec<Value> = outcome.events.iter().map(|event| event.to_json()).collect();
        assert_eq!(
            events,
            [json!({
                "event": "Probed",
                "action": "CreateVariant",
                "actor": { "kind": "system" },
                "source": "cli",
                "at": "2026-12-08T16:00:00Z",
                "variant": id,
            })]
        );
    }
}
