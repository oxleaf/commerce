use std::future::{Future, ready};

use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::{Action, ActionCx, ActionMeta, ErrorData, ExtensionBuilder, Outcome};
use oxleaf::schema::Label;
use oxleaf::storage::Version;
use oxleaf_money::Currency;
use serde::{Deserialize, Serialize};

use crate::actions::op_cx;
use crate::admin::amount::minor_units;
use crate::ops::errors::{problem, validation_failed};
use crate::payments;
use crate::payments::refunds::{RefundConfirmation, RefundPayment};
use crate::reads::settings;

pub(super) const FULL: &str = "commerce_admin_refund_full";
pub(super) const PARTIAL: &str = "commerce_admin_refund_partial";

const INVALID_AMOUNT: &str = "commerce.admin.refund.amount_invalid";
const EXCEEDS_BALANCE: &str = "commerce.admin.refund.amount_exceeds_balance";

pub(super) fn register(ext: &mut ExtensionBuilder) {
    ext.action::<FullAdminRefund>()
        .action::<PartialAdminRefund>()
        .message(
            INVALID_AMOUNT,
            Label::new("Enter a positive amount within this currency's precision and range.").with(
                "nl",
                "Voer een positief bedrag in binnen de precisie en het bereik van deze valuta.",
            ),
        )
        .message(
            EXCEEDS_BALANCE,
            Label::new("Enter an amount within the remaining refundable balance.").with(
                "nl",
                "Voer een bedrag in dat binnen het terugbetaalbare saldo valt.",
            ),
        );
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct FullAdminRefund {
    order: Uuid,
    payment: Uuid,
    base_version: Version,
    request_id: Uuid,
    currency: Currency,
}

impl Action for FullAdminRefund {
    type Output = AdminRefund;
    const META: ActionMeta = ActionMeta {
        name: "FullAdminRefund",
        wire_name: FULL,
        title: "Request a full refund",
        description: "Reserve the entire displayed refundable balance.",
        user_only: true,
        cli: false,
        mcp: false,
        ..<RefundPayment as Action>::META
    };

    async fn authorize(&self, cx: &mut ActionCx<'_>) -> Result<(), Error> {
        payments::manage(&*cx, self.payment).await
    }

    fn validate(&self, _: &mut ActionCx<'_>) -> impl Future<Output = Result<(), Error>> + Send {
        ready(Ok(()))
    }

    async fn execute(self, cx: &mut ActionCx<'_>) -> Result<Outcome<AdminRefund>, Error> {
        reserve(
            cx,
            Self::META.name,
            RefundPayment::new(self.payment, self.request_id, None),
            RefundConfirmation {
                order: self.order,
                currency: self.currency,
                version: self.base_version,
            },
        )
        .await
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PartialAdminRefund {
    order: Uuid,
    payment: Uuid,
    base_version: Version,
    request_id: Uuid,
    currency: Currency,
    amount: String,
}

impl Action for PartialAdminRefund {
    type Output = AdminRefund;
    const META: ActionMeta = ActionMeta {
        name: "PartialAdminRefund",
        wire_name: PARTIAL,
        title: "Request a partial refund",
        description: "Reserve the explicitly entered amount on the displayed payment.",
        user_only: true,
        cli: false,
        mcp: false,
        ..<RefundPayment as Action>::META
    };

    async fn authorize(&self, cx: &mut ActionCx<'_>) -> Result<(), Error> {
        payments::manage(&*cx, self.payment).await
    }

    fn validate(&self, _: &mut ActionCx<'_>) -> impl Future<Output = Result<(), Error>> + Send {
        ready(self.amount().map(drop))
    }

    async fn execute(self, cx: &mut ActionCx<'_>) -> Result<Outcome<AdminRefund>, Error> {
        reserve(
            cx,
            Self::META.name,
            RefundPayment::new(self.payment, self.request_id, Some(self.amount()?)),
            RefundConfirmation {
                order: self.order,
                currency: self.currency,
                version: self.base_version,
            },
        )
        .await
        .map_err(|error| {
            if matches!(&error.data, ErrorData::Conflict { reason, .. } if reason == "refund_unavailable") {
                validation_failed(vec![problem("amount", EXCEEDS_BALANCE)])
            } else {
                error
            }
        })
    }
}

impl PartialAdminRefund {
    fn amount(&self) -> Result<i64, Error> {
        minor_units(&self.amount, self.currency)
            .filter(|value| *value > 0)
            .ok_or_else(|| validation_failed(vec![problem("amount", INVALID_AMOUNT)]))
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct AdminRefund {
    id: Uuid,
    amount: String,
    currency: String,
    status: String,
}

async fn reserve(
    cx: &mut ActionCx<'_>,
    action: &'static str,
    refund: RefundPayment,
    confirmation: RefundConfirmation,
) -> Result<Outcome<AdminRefund>, Error> {
    let settings = settings().await?;
    let result = refund
        .reserve(&op_cx(cx, &settings, action), Some(confirmation))
        .await?;
    let facts = result.output;
    Ok(Outcome {
        output: AdminRefund {
            id: facts.id,
            amount: super::money(facts.amount, &facts.currency)?,
            currency: facts.currency,
            status: facts.status,
        },
        changed: result.changed,
        audit: result.audit,
        audit_entry: result.audit_entry,
        events: result.events,
    })
}
