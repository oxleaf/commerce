//! The errors of commerce's operations: [`oxleaf::Error`] with core's kinds, payloads and messages
//! (spec `catalog.md` 2.1), so they are already the errors the dispatcher of C-05 returns. Core
//! keeps its own constructors crate-private; these build the same values through
//! [`Error::new`].

use std::fmt::Display;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{ErrorData, ErrorKind, InputIssue};
use oxleaf::audit::{ActorKind, ActorRef};
use oxleaf::id::{TokenId, UserId};
use oxleaf::schema::{FieldPath, Problem, Tier};
use oxleaf::storage::Version;
use serde_json::Value;

/// The most usages an `InUse` error lists (core `actions.md`, the `in_use` payload).
pub(crate) const MAX_USAGES: usize = 50;

/// `InvalidInput` with one issue: a JSON Pointer into the input (`""` for the whole input), a code
/// (`missing`, `unknown_field`, `type`, `format`, `enum`, `range`) and a message.
pub(crate) fn invalid_input(pointer: &str, code: &str, message: impl Into<String>) -> Error {
    let message = message.into();
    Error::new(
        ErrorKind::InvalidInput,
        message.clone(),
        ErrorData::InvalidInput {
            issues: vec![InputIssue {
                pointer: pointer.to_owned(),
                code: code.to_owned(),
                message,
            }],
        },
    )
}

/// `NotFound` for a record of `resource` (`variant`, `price_list`, ...) with its identifier:
/// "There is no variant 0b7c....".
pub(crate) fn not_found(resource: &str, id: impl Display) -> Error {
    let id = id.to_string();
    Error::new(
        ErrorKind::NotFound,
        format!("There is no {resource} {id}."),
        ErrorData::NotFound {
            resource: resource.to_owned(),
            id: Some(id),
        },
    )
}

/// `ValidationFailed` with its problems, never empty: "1 problem blocks saving.", "2 problems
/// block saving.".
pub(crate) fn validation_failed(problems: Vec<Problem>) -> Error {
    let message = match problems.len() {
        1 => "1 problem blocks saving.".to_owned(),
        n => format!("{n} problems block saving."),
    };
    Error::new(
        ErrorKind::ValidationFailed,
        message,
        ErrorData::ValidationFailed { problems },
    )
}

/// `InUse` for the record of `resource` with this identifier: the first [`MAX_USAGES`] of
/// `usages` and the `total` number of usages.
pub(crate) fn in_use(
    resource: &str,
    id: impl Display,
    mut usages: Vec<Value>,
    total: u32,
) -> Error {
    usages.truncate(MAX_USAGES);
    Error::new(
        ErrorKind::InUse,
        format!("The {resource} {id} is in use."),
        ErrorData::InUse { usages, total },
    )
}

/// `StaleVersion` for a record of `resource` whose version is `current`, not the `base` the input
/// carried; `at` is when the record last changed and `actor` who changed it.
pub(crate) fn stale_version(
    resource: &str,
    current: Version,
    base: Version,
    at: Timestamp,
    actor: ActorRef,
) -> Error {
    Error::new(
        ErrorKind::StaleVersion,
        format!(
            "The {resource} is at version {current}, not {base}. Read the {resource} again and \
             retry with base_version {current}."
        ),
        ErrorData::StaleVersion {
            current_version: current,
            actor,
            at,
        },
    )
}

/// The actor reference of the stored `updated_by_kind` and `updated_by_id` columns: the user or
/// the token by id, as core's own rows read them. Core resolves user and token names with
/// crate-private lookups, so the names stay empty (`../oxleaf/docs/commerce/core-needs.md`
/// N-16); an extension, the system or a value no actor has reads as the system.
pub(crate) fn actor_ref(kind: &str, id: Option<Uuid>) -> ActorRef {
    let mut actor = ActorRef {
        kind: ActorKind::System,
        user: None,
        name: None,
        token: None,
        token_name: None,
        namespace: None,
    };
    match (kind, id) {
        ("user", Some(id)) => {
            if let Ok(user) = UserId::from_uuid(id) {
                actor.kind = ActorKind::User;
                actor.user = Some(user);
            }
        }
        ("token", Some(id)) => {
            if let Ok(token) = TokenId::from_uuid(id) {
                actor.kind = ActorKind::Token;
                actor.token = Some(token);
            }
        }
        _ => {}
    }
    actor
}

/// `Conflict` with its reason (a snake-case word), details and message.
pub(crate) fn conflict(reason: &str, details: Value, message: impl Into<String>) -> Error {
    Error::new(
        ErrorKind::Conflict,
        message,
        ErrorData::Conflict {
            reason: reason.to_owned(),
            details,
        },
    )
}

/// `Unavailable`: a service commerce depends on, such as a rate provider, failed for now, and a
/// retry later may succeed. The dispatcher reports no `Unavailable` error, so the caller reports
/// the cause itself.
pub(crate) fn unavailable(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unavailable, message, ErrorData::None)
}

/// `Internal` that holds its cause, such as a database error: core writes the cause to the
/// framework's log, and the client sees `Internal error.`.
pub(crate) fn internal(cause: impl Display) -> Error {
    Error::new(
        ErrorKind::Internal,
        format!("commerce: {cause}"),
        ErrorData::None,
    )
}

/// The problems of one validation, in the order they were found. Each is on the save tier, at the
/// path of its input key (`sku`, `option_values.size`, `prices.0.min_quantity`).
#[derive(Debug, Default)]
pub(crate) struct Problems(Vec<Problem>);

impl Problems {
    /// A problem without arguments at the input key `path`.
    pub(crate) fn add(&mut self, path: impl Into<String>, key: &str) {
        self.0.push(problem(path, key));
    }

    /// A problem built elsewhere, such as one with arguments.
    pub(crate) fn push(&mut self, problem: Problem) {
        self.0.push(problem);
    }

    /// `Ok` when nothing was found, else `ValidationFailed` with every problem.
    pub(crate) fn finish(self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(validation_failed(self.0))
        }
    }
}

/// A problem without arguments at the input key `path`, on the save tier.
pub(crate) fn problem(path: impl Into<String>, key: &str) -> Problem {
    Problem::new(FieldPath::from(path.into()), key, Tier::Save)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const VARIANT: &str = "0b7c0000-0000-4000-8000-000000000001";

    #[test]
    fn not_found_names_the_resource_and_its_id() {
        let error = not_found("variant", VARIANT);

        assert_eq!(
            error.to_json(),
            json!({ "error": {
                "kind": "not_found",
                "message": format!("There is no variant {VARIANT}."),
                "resource": "variant",
                "id": VARIANT,
            }})
        );
    }

    #[test]
    fn validation_failed_counts_its_problems() {
        let one = validation_failed(vec![problem("sku", "commerce.sku.taken")]);
        let two = validation_failed(vec![
            problem("sku", "commerce.sku.taken"),
            problem("leaf", "commerce.leaf.not_purchasable"),
        ]);

        assert_eq!(
            one.to_json(),
            json!({ "error": {
                "kind": "validation_failed",
                "message": "1 problem blocks saving.",
                "problems": [
                    { "path": "sku", "key": "commerce.sku.taken", "args": {}, "tier": "save" },
                ],
            }})
        );
        assert_eq!(two.message, "2 problems block saving.");
    }

    #[test]
    fn in_use_lists_at_most_fifty_usages_and_the_total() {
        let usages = (0..60).map(|n| json!({ "company": n })).collect();

        let error = in_use("customer_group", "dealers", usages, 60);

        let json = error.to_json();
        assert_eq!(json["error"]["kind"], "in_use");
        assert_eq!(
            json["error"]["message"],
            "The customer_group dealers is in use."
        );
        assert_eq!(json["error"]["usages"].as_array().map(Vec::len), Some(50));
        assert_eq!(json["error"]["usages"][49], json!({ "company": 49 }));
        assert_eq!(json["error"]["total"], 60);
    }

    #[test]
    fn stale_version_carries_the_current_version_and_when_it_changed() {
        let at: Timestamp = "2026-12-08T12:00:00Z".parse().expect("a time");
        let current = Version::new(3).expect("a version");
        let base = Version::new(2).expect("a version");

        let error = stale_version("variant", current, base, at, actor_ref("system", None));

        assert_eq!(
            error.to_json(),
            json!({ "error": {
                "kind": "stale_version",
                "message": "The variant is at version 3, not 2. Read the variant again and retry \
                            with base_version 3.",
                "current_version": 3,
                "actor": { "kind": "system" },
                "at": "2026-12-08T12:00:00Z",
            }})
        );
    }

    #[test]
    fn conflict_carries_its_reason_and_details() {
        let error = conflict("taken", json!({ "sku": "HO-RED" }), "The SKU is taken.");

        assert_eq!(
            error.to_json(),
            json!({ "error": {
                "kind": "conflict",
                "message": "The SKU is taken.",
                "reason": "taken",
                "details": { "sku": "HO-RED" },
            }})
        );
    }

    #[test]
    fn internal_keeps_its_cause_and_shows_the_generic_message() {
        let error = internal("database is locked");

        assert_eq!(error.kind, ErrorKind::Internal);
        assert_eq!(error.message, "commerce: database is locked");
        assert_eq!(
            error.to_json(),
            json!({ "error": { "kind": "internal", "message": "Internal error." } })
        );
    }

    #[test]
    fn problems_without_any_pass() {
        assert!(Problems::default().finish().is_ok());
    }

    #[test]
    fn one_problem_fails() {
        let mut problems = Problems::default();
        problems.add("sku", "commerce.sku.taken");

        let error = problems.finish().expect_err("one problem");

        assert_eq!(error.message, "1 problem blocks saving.");
    }

    #[test]
    fn problems_fail_with_every_problem_in_order() {
        let mut problems = Problems::default();
        problems.add("option_values.size", "validation.required");
        problems.push(problem("prices.0.min_quantity", "validation.intMin").with("min", 1_i64));

        let error = problems.finish().expect_err("two problems");

        assert_eq!(
            error.to_json()["error"]["problems"],
            json!([
                { "path": "option_values.size", "key": "validation.required", "args": {}, "tier": "save" },
                { "path": "prices.0.min_quantity", "key": "validation.intMin", "args": { "min": 1 }, "tier": "save" },
            ])
        );
    }
}
