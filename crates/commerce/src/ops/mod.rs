//! The shared shape of every operation (spec `catalog.md` 2.1).
//!
//! Each write is an input struct with `pub(crate)` methods `validate` and `execute`, and each lookup
//! an input struct with `run`. They take an [`OpCx`] and return [`oxleaf::Error`] with core's
//! kinds ([`errors`]); [`input`] holds the input types they share and [`leaves`] the
//! purchasable-leaf check, so slice C-05's `Action` and `Read` implementations only delegate. `execute`
//! writes with the framework's query builder on the default connection, inside the framework
//! transaction its caller runs it in, and returns an [`Outcome`] built by [`changed`] or
//! [`Outcome::unchanged`]. Operations emit no events yet.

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
use oxleaf::action::{Actor, AuditDraft, AuditTargetDraft, Outcome};
use oxleaf::audit::TargetKind;
use oxleaf::storage::StorageRead;
use serde_json::Value;

use crate::markets::CommerceSettings;

#[cfg(test)]
pub(crate) use run::run_in_transaction;

/// What every operation runs with: the moment it runs at, who runs it, core's storage for reading
/// leaves, and the checked configuration. C-05 builds it from the `ActionCx` or `ReadCx`; the
/// tests from their app.
#[derive(Clone, Copy)]
pub(crate) struct OpCx<'a> {
    /// The operation's now: every time it writes is this value.
    pub(crate) now: Timestamp,
    /// Who runs the operation: every row it changes names this actor as its last writer.
    pub(crate) actor: Actor,
    /// Reads the state of the framework transaction the operation runs in.
    pub(crate) storage: &'a dyn StorageRead,
    pub(crate) settings: &'a CommerceSettings,
}

impl OpCx<'_> {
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

/// What an audit entry of commerce is about (spec 11): one target kind per table an action
/// changes, registered under the extension's namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Option,
    Variant,
    CustomerGroup,
    Company,
    PriceList,
    ExchangeRate,
}

impl Target {
    /// Every target kind, for the extension's registration.
    pub(crate) const ALL: [Target; 6] = [
        Target::Option,
        Target::Variant,
        Target::CustomerGroup,
        Target::Company,
        Target::PriceList,
        Target::ExchangeRate,
    ];

    /// The key: `commerce.variant`.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Target::Option => "commerce.option",
            Target::Variant => "commerce.variant",
            Target::CustomerGroup => "commerce.customer_group",
            Target::Company => "commerce.company",
            Target::PriceList => "commerce.price_list",
            Target::ExchangeRate => "commerce.exchange_rate",
        }
    }

    /// The audit target kind of the key.
    pub(crate) fn kind(self) -> TargetKind {
        TargetKind::extension(self.key())
    }
}

/// The outcome of an `execute` that changed something: its output and the audit draft of its
/// target, with no site and no events. `label` is what spec 11 names for the kind (an option's
/// handle, a variant's SKU, a rate's pair `EUR/USD`); `id` is `None` only for a target that is no
/// single record, such as a rate import; `details` is a JSON object.
pub(crate) fn changed<O>(
    output: O,
    target: Target,
    id: Option<Uuid>,
    label: impl Into<String>,
    details: Value,
) -> Outcome<O> {
    let audit = AuditDraft {
        target: Some(AuditTargetDraft {
            kind: target.kind(),
            id,
            label: label.into(),
        }),
        details,
        ..AuditDraft::default()
    };
    Outcome::changed(output, audit, Vec::new())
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
                "commerce.option",
                "commerce.variant",
                "commerce.customer_group",
                "commerce.company",
                "commerce.price_list",
                "commerce.exchange_rate",
            ]
        );
        assert_eq!(Target::Variant.kind().as_str(), "commerce.variant");
    }

    #[test]
    fn a_change_carries_its_audit_target_and_details_without_events() {
        let id: Uuid = "0b7c0000-0000-4000-8000-000000000001"
            .parse()
            .expect("an id");

        let outcome = changed(
            7,
            Target::Variant,
            Some(id),
            "HO-RED",
            json!({ "sku": "HO-RED" }),
        );

        assert_eq!(outcome.output, 7);
        assert!(outcome.changed);
        assert!(outcome.audit_entry);
        assert!(outcome.events.is_empty());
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
    }
}
