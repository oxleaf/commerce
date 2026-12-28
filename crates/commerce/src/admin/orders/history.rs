//! Recorded payment and email activity for the order editor.

use std::collections::BTreeMap;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{ExtensionBuilder, ReadCx};
use oxleaf::admin::resource::{
    Column, Cond, Confirm, Control, Detail, Form, FormField, Ref, Section, Success, Table, Text,
    Tone,
};
use oxleaf::query::Page;
use oxleaf::schema::FieldType;
use oxleaf::storage::Version;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{refund, refund_history, review};
use crate::capabilities::ORDERS_VIEW;
use crate::models::Order;
use crate::ops::input::WireTime;
use crate::order_mail::MailKind;
use crate::order_mail::management::{MailSummary, OrderMailList, settled};
use crate::payments::reads::{FinancialStatus, PaymentList, PaymentSummary};

const PAYMENTS: &str = "commerce_admin_order_payments";
const EMAILS: &str = "commerce_admin_order_emails";

pub(super) fn register(ext: &mut ExtensionBuilder) {
    ext.read::<OrderPayments>().read::<OrderEmails>();
}

pub(super) fn tabs(detail: Detail) -> Detail {
    detail
        .tab(
            "payments",
            ("Payments", "Betalingen"),
            vec![
                Section::Related {
                    name: "payments",
                    heading: Some(("Payments", "Betalingen").into()),
                    table: payment_table(),
                },
                refund_history::section(),
            ],
        )
        .tab(
            "emails",
            ("Emails", "E-mails"),
            vec![Section::Related {
                name: "emails",
                heading: None,
                table: email_table(),
            }],
        )
}

pub(super) fn resend_ids(order: &Order, can_manage: bool) -> (Option<Uuid>, Option<Uuid>) {
    (
        can_manage.then(Uuid::new_v4),
        (can_manage && settled(order)).then(Uuid::new_v4),
    )
}

fn payment_table() -> Table {
    let table = Table::read(PAYMENTS)
        .caption(("Payments", "Betalingen"))
        .input("order", Ref::Record("id"))
        .empty(("No payment attempts yet.", "Nog geen betaalpogingen."))
        .column(
            Column::text("payment_reference", ("Reference", "Referentie"))
                .secondary("{gateway}", Cond::NotNull(Ref::Row("gateway"))),
        )
        .column(Column::datetime("created_at", ("Date", "Datum")))
        .column(
            Column::badge("status", ("Attempt", "Poging"))
                .tone("requested", Tone::Neutral, ("Requested", "Aangevraagd"))
                .tone("creating", Tone::Neutral, ("Starting", "Wordt gestart"))
                .tone("open", Tone::Neutral, ("Open", "Open"))
                .tone("pending", Tone::Warning, ("Pending", "In behandeling"))
                .tone("authorized", Tone::Warning, ("Authorized", "Geautoriseerd"))
                .tone("uncertain", Tone::Warning, ("Unconfirmed", "Onbevestigd"))
                .tone("paid", Tone::Success, ("Paid", "Betaald"))
                .tone("failed", Tone::Danger, ("Failed", "Mislukt"))
                .tone("canceled", Tone::Neutral, ("Cancelled", "Geannuleerd"))
                .tone("expired", Tone::Neutral, ("Expired", "Verlopen")),
        )
        .column(financial_status())
        .column(Column::text("amount", ("Amount", "Bedrag")).with_badge(
            Cond::Eq(Ref::Row("has_chargeback"), json!(true)),
            Tone::Danger,
            ("Charged back {charged_back}", "Teruggeboekt {charged_back}"),
        ))
        .column(
            Column::text("refunded", ("Refunded", "Terugbetaald")).with_badge(
                Cond::Eq(Ref::Row("has_reservation"), json!(true)),
                Tone::Warning,
                ("Pending {reserved}", "In behandeling {reserved}"),
            ),
        )
        .column(Column::text("remaining", ("Refundable", "Terugbetaalbaar")))
        .row_control(full_refund())
        .row_control(partial_refund());
    review::controls(table)
}

fn refund_control(
    action: &'static str,
    label: (&'static str, &'static str),
    request: &'static str,
) -> Control {
    Control::dispatch(action, label)
        .input("order", Ref::Record("id"))
        .input("payment", Ref::Row("id"))
        .input("base_version", Ref::Row("version"))
        .input("currency", Ref::Row("currency"))
        .input("request_id", Ref::Row(request))
        .visible_when(Cond::NotNull(Ref::Row(request)))
        .success(Success::toast(("Refund requested.", "Terugbetaling aangevraagd.")))
        .error("stale_version", (
            "This payment changed. Reload the order and choose the amount again.",
            "Deze betaling is gewijzigd. Laad de bestelling opnieuw en kies het bedrag nogmaals.",
        ))
        .error("conflict:refund_unavailable", (
            "This amount is no longer refundable. Reload the order to check the balance.",
            "Dit bedrag kan niet meer worden terugbetaald. Laad de bestelling opnieuw om het saldo te controleren.",
        ))
        .error("conflict:refund_request_reused", (
            "This request was already used. Reload the order to check its status.",
            "Dit verzoek is al gebruikt. Laad de bestelling opnieuw om de status te controleren.",
        ))
        .error("conflict:refund_payment_mismatch", (
            "The order or currency does not match the payment. Reload the order.",
            "De bestelling of valuta hoort niet bij deze betaling. Laad de bestelling opnieuw.",
        ))
        .error("conflict:payment_unavailable", (
            "The original payment provider is unavailable.",
            "De oorspronkelijke betaalprovider is niet beschikbaar.",
        ))
}

fn full_refund() -> Control {
    refund_control(
        refund::FULL,
        ("Full refund", "Volledig terugbetalen"),
        "full_request_id",
    )
    .confirm(
        Confirm::new(
            Text::from((
                "Refund {remaining} on {payment}?",
                "{remaining} terugbetalen voor {payment}?",
            ))
            .arg("remaining", Ref::Row("remaining"))
            .arg("payment", Ref::Row("payment_reference")),
        )
        .text((
            "Request a refund of the entire available balance. The order and stock stay unchanged.",
            "Vraag het volledige beschikbare bedrag terug. De bestelling en voorraad blijven ongewijzigd.",
        ))
        .confirm_label(("Request refund", "Terugbetaling aanvragen"))
        .danger(),
    )
}

fn partial_refund() -> Control {
    refund_control(
        refund::PARTIAL,
        ("Partial refund", "Gedeeltelijk terugbetalen"),
        "partial_request_id",
    )
    .form(
        Form::create(refund::PARTIAL)
            .dialog(
                Text::from((
                    "Partial refund for {payment}",
                    "Gedeeltelijke terugbetaling voor {payment}",
                ))
                .arg("payment", Ref::Row("payment_reference")),
            )
            .field(
                FormField::of(
                    FieldType::Text,
                    "amount",
                    Text::from(("Amount ({currency})", "Bedrag ({currency})"))
                        .arg("currency", Ref::Row("currency")),
                )
                .required()
                .help(
                    Text::from((
                        "Maximum {remaining}. Use a comma or period for decimals.",
                        "Maximaal {remaining}. Gebruik een komma of punt voor decimalen.",
                    ))
                    .arg("remaining", Ref::Row("remaining")),
                ),
            )
            .submit(("Request refund", "Terugbetaling aanvragen")),
    )
}

fn financial_status() -> Column {
    let status = Column::badge("financial_status", ("Financial status", "Financieel"))
        .tone("unconfirmed", Tone::Neutral, ("Unconfirmed", "Onbevestigd"))
        .tone("paid", Tone::Success, ("Paid", "Betaald"))
        .tone(
            "partially_refunded",
            Tone::Warning,
            ("Partially refunded", "Deels terugbetaald"),
        )
        .tone("refunded", Tone::Neutral, ("Refunded", "Terugbetaald"))
        .tone(
            "charged_back",
            Tone::Danger,
            ("Charged back", "Teruggeboekt"),
        );
    [
        ("attention.chargeback", ("Chargeback", "Terugboeking")),
        (
            "attention.late_payment",
            ("Payment after closure", "Betaling na sluiting"),
        ),
        (
            "attention.duplicate_payment",
            ("Duplicate payment", "Dubbele betaling"),
        ),
        (
            "attention.uncertain",
            ("Uncertain payment", "Onzekere betaling"),
        ),
        (
            "attention.awaiting_webhook",
            ("Waiting for payment notification", "Wacht op betaalmelding"),
        ),
        (
            "attention.stock_out_of_range",
            ("Stock booking blocked", "Voorraadboeking geblokkeerd"),
        ),
        (
            "attention.refund_uncertain",
            ("Uncertain refund", "Onzekere terugbetaling"),
        ),
    ]
    .into_iter()
    .fold(status, |column, (field, label)| {
        column.with_badge(Cond::Eq(Ref::Row(field), json!(true)), Tone::Warning, label)
    })
}

fn email_table() -> Table {
    Table::read(EMAILS)
        .input("order", Ref::Record("id"))
        .empty(("No email deliveries yet.", "Nog geen e-mailbezorgingen."))
        .header_control(resend(MailKind::Placed))
        .header_control(resend(MailKind::Paid))
        .column(Column::datetime(
            "created_at",
            ("Requested at", "Aangevraagd op"),
        ))
        .column(
            Column::badge("kind", ("Email", "E-mail"))
                .tone(
                    "placed",
                    Tone::Neutral,
                    ("Order overview", "Besteloverzicht"),
                )
                .tone(
                    "paid",
                    Tone::Neutral,
                    ("Payment receipt", "Betaalbevestiging"),
                ),
        )
        .column(
            Column::badge("manual", ("Origin", "Herkomst"))
                .tone("true", Tone::Neutral, ("Manual", "Handmatig"))
                .tone("false", Tone::Neutral, ("Automatic", "Automatisch")),
        )
        .column(
            Column::badge("status", ("Delivery status", "Bezorgstatus"))
                .tone("pending", Tone::Warning, ("Waiting", "In afwachting"))
                .tone("sending", Tone::Neutral, ("Sending", "Wordt verzonden"))
                .tone("sent", Tone::Success, ("Sent", "Verzonden"))
                .tone("skipped", Tone::Neutral, ("Skipped", "Overgeslagen"))
                .tone("failed", Tone::Danger, ("Failed", "Mislukt")),
        )
        .column(mail_reason())
        .column(Column::number("attempts", ("Attempts", "Pogingen")))
        .column(Column::datetime(
            "completed_at",
            ("Completed at", "Voltooid op"),
        ))
}

fn mail_reason() -> Column {
    Column::badge("reason", ("Reason", "Reden"))
        .tone(
            "awaiting_payment",
            Tone::Neutral,
            ("Awaiting payment", "Wacht op betaling"),
        )
        .tone(
            "awaiting_overview",
            Tone::Neutral,
            ("Awaiting order overview", "Wacht op besteloverzicht"),
        )
        .tone(
            "combined",
            Tone::Neutral,
            (
                "Included in the order overview",
                "Opgenomen in het besteloverzicht",
            ),
        )
        .tone(
            "disabled",
            Tone::Neutral,
            ("Disabled on this site", "Uitgeschakeld op deze site"),
        )
        .tone(
            "log_mailer",
            Tone::Warning,
            ("Log mailer configured", "Logmailer ingesteld"),
        )
        .tone("outdated", Tone::Neutral, ("Outdated", "Achterhaald"))
        .tone(
            "delivery_failed",
            Tone::Danger,
            ("Delivery failed", "Bezorging mislukt"),
        )
}

fn resend(kind: MailKind) -> Control {
    let (label, title, request_id) = match kind {
        MailKind::Placed => (
            ("Resend order overview", "Besteloverzicht opnieuw versturen"),
            (
                "Resend the order overview for {number}?",
                "Besteloverzicht voor {number} opnieuw versturen?",
            ),
            "placed_request_id",
        ),
        MailKind::Paid => (
            (
                "Resend payment receipt",
                "Betaalbevestiging opnieuw versturen",
            ),
            (
                "Resend the payment receipt for {number}?",
                "Betaalbevestiging voor {number} opnieuw versturen?",
            ),
            "paid_request_id",
        ),
    };
    Control::dispatch("commerce_order_mail_resend", label)
        .input("order", Ref::Record("id"))
        .input("kind", Ref::Value(json!(kind.key())))
        .input("request_id", Ref::Record(request_id))
        .visible_when(Cond::NotNull(Ref::Record(request_id)))
        .confirm(
            Confirm::new(Text::from(title).arg("number", Ref::Record("number"))).text((
                "Commerce will send this email to the original address if delivery is enabled.",
                "Commerce stuurt deze e-mail naar het oorspronkelijke adres als verzending is ingeschakeld.",
            )),
        )
        .success(Success::toast(("Email delivery requested.", "E-mailbezorging aangevraagd.")))
        .error(
            "conflict:order_not_paid",
            (
                "Commerce can only send a receipt for a confirmed payment.",
                "Commerce kan alleen een betaalbevestiging sturen na een bevestigde betaling.",
            ),
        )
        .error(
            "conflict:mail_request_reused",
            (
                "This request was already used. Reload the order and try again.",
                "Dit verzoek is al gebruikt. Laad de bestelling opnieuw en probeer het nog eens.",
            ),
        )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct OrderEmails {
    order: Uuid,
    page: Option<u32>,
    per_page: Option<u32>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct EmailRow {
    row_key: Uuid,
    #[serde(flatten)]
    mail: MailSummary,
}

read!(OrderEmails -> Page<EmailRow>, EMAILS, ORDERS_VIEW);

impl OrderEmails {
    async fn run(self, cx: &ReadCx<'_>) -> Result<Page<EmailRow>, Error> {
        let page = OrderMailList::for_order(self.order, self.page, self.per_page)
            .run(cx)
            .await?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(|mail| EmailRow {
                    row_key: mail.id,
                    mail,
                })
                .collect(),
            total: page.total,
            page: page.page,
            per_page: page.per_page,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct OrderPayments {
    order: Uuid,
    page: Option<u32>,
    per_page: Option<u32>,
}

read!(OrderPayments -> Page<PaymentRow>, PAYMENTS, ORDERS_VIEW);

impl OrderPayments {
    async fn run(self, cx: &ReadCx<'_>) -> Result<Page<PaymentRow>, Error> {
        let found = PaymentList::for_order(cx, self.order, self.page, self.per_page).await?;
        let can_manage = match found.items.first() {
            Some(payment) => super::can_manage(cx, &payment.site).await?,
            None => false,
        };
        let settings = crate::reads::settings().await?;
        let mut reviews = review::latest(&found.items).await?;
        let items = found
            .items
            .into_iter()
            .map(|payment| {
                let latest = reviews.remove(&payment.id).unwrap_or_default();
                PaymentRow::new(payment, can_manage, &settings, latest)
            })
            .collect::<Result<_, _>>()?;
        Ok(Page {
            items,
            total: found.total,
            page: found.page,
            per_page: found.per_page,
        })
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct PaymentRow {
    id: Uuid,
    // Oxleaf keeps open dialogs by row and control position. A provider change can
    // add refund controls before the review actions without a new payment version.
    row_key: String,
    payment_reference: String,
    version: Version,
    currency: String,
    can_manage: bool,
    full_request_id: Option<Uuid>,
    partial_request_id: Option<Uuid>,
    #[serde(flatten)]
    latest: review::Latest,
    gateway: String,
    status: String,
    financial_status: FinancialStatus,
    amount: String,
    refunded: String,
    reserved: String,
    remaining: String,
    charged_back: String,
    has_chargeback: bool,
    has_reservation: bool,
    attention: BTreeMap<String, bool>,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    created_at: Timestamp,
}

impl PaymentRow {
    fn new(
        payment: PaymentSummary,
        can_manage: bool,
        settings: &crate::markets::CommerceSettings,
        latest: review::Latest,
    ) -> Result<Self, Error> {
        let amount = |minor| super::money(minor, &payment.currency);
        let can_refund = can_manage
            && payment.remaining > 0
            && crate::payments::original_provider(settings, &payment.gateway, &payment.mode)
                .is_some();
        Ok(Self {
            id: payment.id,
            row_key: format!("{}:{}:{can_refund}", payment.id, payment.version),
            payment_reference: payment.payment_reference,
            version: payment.version,
            can_manage,
            full_request_id: can_refund.then(Uuid::new_v4),
            partial_request_id: can_refund.then(Uuid::new_v4),
            latest,
            gateway: payment.gateway,
            status: payment.status,
            financial_status: payment.financial_status,
            amount: amount(payment.amount)?,
            refunded: amount(payment.refunded)?,
            reserved: amount(payment.reserved)?,
            remaining: amount(payment.remaining)?,
            charged_back: amount(payment.charged_back)?,
            has_chargeback: payment.charged_back > 0,
            has_reservation: payment.reserved > 0,
            currency: payment.currency,
            attention: payment
                .attention_reasons
                .into_iter()
                .map(|reason| (reason, true))
                .collect(),
            created_at: payment.created_at,
        })
    }
}
