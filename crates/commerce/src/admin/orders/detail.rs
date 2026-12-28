use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::action::{ExtensionBuilder, ReadCx};
use oxleaf::admin::resource::{
    Column, Cond, Confirm, Control, Detail, LabelSource, Ref, Section, Success, Text, Tone,
};
use oxleaf::audit::ActorRef;
use oxleaf::storage::{Storage, Version};
use oxleaf::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{history, money, status_tones};
use crate::capabilities::{ORDERS_MANAGE, ORDERS_VIEW};
use crate::models::{Order, OrderStatus};
use crate::ops::{
    errors,
    input::{WireTime, stored_version},
};
use crate::orders::input::Address;
use crate::orders::lifecycle::{CancellationState, vat_review_open};
use crate::orders::reads::{authorized_order, purchase};

const GET: &str = "commerce_admin_order_get";

pub(super) fn register(ext: &mut ExtensionBuilder) {
    ext.read::<AdminOrderGet>();
}

pub(super) fn page() -> Detail {
    Detail::read(GET, "order")
        .badge("status", status_tones())
        .badge(
            "no_payment_required",
            vec![(
                "true",
                Tone::Neutral,
                ("No payment required", "Geen betaling nodig").into(),
            )],
        )
        .badge(
            "oversold",
            vec![(
                "true",
                Tone::Warning,
                ("Stock shortage", "Voorraadtekort").into(),
            )],
        )
        .badge(
            "cancel_state",
            vec![
                (
                    "pending",
                    Tone::Warning,
                    ("Cancellation pending", "Annulering in behandeling").into(),
                ),
                (
                    "blocked",
                    Tone::Neutral,
                    ("Cancellation unavailable", "Annulering niet mogelijk").into(),
                ),
            ],
        )
        .tab("order", ("Order", "Bestelling"), order_sections())
        .tab("customer", ("Customer", "Klant"), customer_sections())
        .header_control(cancel())
        .header_control(fulfill())
        .header_control(review_vat(false))
        .header_control(review_vat(true))
}

fn order_sections() -> Vec<Section> {
    vec![
        Section::Fields {
            heading: Some(("Details", "Gegevens").into()),
            columns: vec![
                Column::label("site", LabelSource::Site, ("Site", "Site")),
                Column::text("market", ("Original market", "Oorspronkelijke markt")),
                Column::datetime("created_at", ("Placed", "Geplaatst")),
                Column::text("currency", ("Currency", "Valuta")),
            ],
        },
        Section::Table {
            heading: ("Items", "Artikelen").into(),
            member: "lines",
            columns: vec![
                Column::text("title", ("Product", "Product")),
                Column::text("sku", ("SKU", "SKU")),
                Column::text("quantity", ("Quantity", "Aantal")),
                Column::text("gross", ("Gross amount", "Brutobedrag")),
            ],
        },
        Section::Fields {
            heading: Some(("Totals", "Totalen").into()),
            columns: vec![
                Column::text("shipping_method", ("Shipping method", "Verzendmethode")),
                Column::text(
                    "shipping_gross",
                    ("Gross shipping cost", "Verzendkosten incl. btw"),
                ),
                Column::text("net", ("Net total", "Totaal excl. btw")),
                Column::text("tax", ("VAT", "Btw")),
                Column::text("gross", ("Gross total", "Totaal incl. btw")),
            ],
        },
    ]
}

fn customer_sections() -> Vec<Section> {
    vec![
        Section::Fields {
            heading: Some(("Contact", "Contact").into()),
            columns: vec![
                Column::text("email", ("Email", "E-mailadres")),
                Column::text("phone", ("Phone", "Telefoon")),
            ],
        },
        address_section(
            ("Billing address", "Factuuradres"),
            [
                "billing.name",
                "billing.company",
                "billing.line1",
                "billing.line2",
                "billing.postal_code",
                "billing.city",
                "billing.region",
                "billing.country",
            ],
        ),
        address_section(
            ("Shipping address", "Bezorgadres"),
            [
                "shipping.name",
                "shipping.company",
                "shipping.line1",
                "shipping.line2",
                "shipping.postal_code",
                "shipping.city",
                "shipping.region",
                "shipping.country",
            ],
        ),
        Section::Fields {
            heading: Some(("VAT assessment", "Btw-beoordeling").into()),
            columns: vec![
                Column::text("vat_number", ("VAT number", "Btw-nummer")),
                Column::badge("vat_status", ("VAT number check", "Controle btw-nummer"))
                    .tone(
                        "not_provided",
                        Tone::Neutral,
                        ("Not provided", "Niet opgegeven"),
                    )
                    .tone("valid", Tone::Success, ("Valid", "Geldig"))
                    .tone(
                        "unverified",
                        Tone::Warning,
                        ("Unverified", "Niet geverifieerd"),
                    ),
                Column::datetime("vat_checked_at", ("Checked at", "Gecontroleerd op")),
                Column::badge("vat_review", ("Assessment", "Beoordeling"))
                    .tone(
                        "pending",
                        Tone::Warning,
                        ("Review needed", "Beoordeling nodig"),
                    )
                    .tone("vat_due", Tone::Success, ("VAT due", "Btw verschuldigd"))
                    .tone(
                        "correction_required",
                        Tone::Warning,
                        ("Correction required", "Correctie nodig"),
                    )
                    .tone(
                        "closed",
                        Tone::Neutral,
                        ("Review closed", "Beoordeling vervallen"),
                    ),
                Column::actor("vat_reviewed_by", ("Reviewed by", "Beoordeeld door")),
                Column::datetime("vat_reviewed_at", ("Reviewed at", "Beoordeeld op")),
            ],
        },
    ]
}

fn address_section(heading: (&'static str, &'static str), members: [&'static str; 8]) -> Section {
    let labels = [
        ("Name", "Naam"),
        ("Company", "Bedrijf"),
        ("Street address", "Adres"),
        ("Address line 2", "Adresregel 2"),
        ("Postal code", "Postcode"),
        ("Town or city", "Plaats"),
        ("Region", "Regio"),
        ("Country", "Land"),
    ];
    Section::Fields {
        heading: Some(heading.into()),
        columns: members
            .into_iter()
            .zip(labels)
            .map(|(member, label)| Column::text(member, label))
            .collect(),
    }
}

fn cancel() -> Control {
    decision(
        "commerce_order_cancel",
        ("Cancel order", "Bestelling annuleren"),
        Cond::In(Ref::Record("cancel_state"), vec![json!("available"), json!("pending")]),
    )
    .confirm(
        Confirm::new(order_text((
            "Cancel order {order}?", "Bestelling {order} annuleren?",
        )))
        .text((
            "Cancel the unpaid order. If a payment is in progress, cancellation waits for the provider.",
            "Annuleer de onbetaalde bestelling. Als er een betaling loopt, wacht de annulering op de betaalprovider.",
        ))
        .danger(),
    )
    .disabled_when(
        Cond::Eq(Ref::Record("cancel_state"), json!("pending")),
        ("Waiting for cancellation confirmation.", "Wacht op bevestiging van de annulering."),
    )
    .error(
        "conflict:payment_in_progress",
        ("The current payment prevents cancellation.", "De huidige betaling verhindert annulering."),
    )
    .success(Success::toast(
        Text::from((
            "{status, select, cancelled {Order cancelled.} other {Cancellation requested.}}",
            "{status, select, cancelled {Bestelling geannuleerd.} other {Annulering aangevraagd.}}",
        ))
        .arg("status", Ref::Output("status")),
    ))
}

fn fulfill() -> Control {
    decision(
        "commerce_order_fulfill",
        ("Mark fulfilled", "Markeer als afgehandeld"),
        Cond::Eq(Ref::Record("status"), json!("paid")),
    )
    .confirm(Confirm::new(order_text((
        "Mark order {order} fulfilled?",
        "Bestelling {order} als afgehandeld markeren?",
    ))))
    .success(Success::toast((
        "Order fulfilled.",
        "Bestelling afgehandeld.",
    )))
}

fn review_vat(correction_required: bool) -> Control {
    let (choice, label, title) = if correction_required {
        (
            "correction_required",
            ("Record VAT correction", "Btw-correctie vastleggen"),
            (
                "Record that order {order} needs a VAT correction?",
                "Vastleggen dat bestelling {order} een btw-correctie nodig heeft?",
            ),
        )
    } else {
        (
            "vat_due",
            ("Record VAT due", "Btw verschuldigd vastleggen"),
            (
                "Record VAT due on order {order}?",
                "Vastleggen dat btw verschuldigd is op bestelling {order}?",
            ),
        )
    };
    decision(
        "commerce_order_vat_review",
        label,
        Cond::Eq(Ref::Record("vat_review"), json!("pending")),
    )
    .input("outcome", Ref::Value(json!(choice)))
    .confirm(Confirm::new(order_text(title)).text((
        "This records the assessment. Order amounts, payments and stock stay unchanged.",
        "Dit legt de beoordeling vast. Bestelbedragen, betalingen en voorraad blijven ongewijzigd.",
    )))
    .success(Success::toast((
        "VAT assessment saved.",
        "Btw-beoordeling opgeslagen.",
    )))
}

fn decision(action: &'static str, label: (&'static str, &'static str), state: Cond) -> Control {
    Control::dispatch(action, label)
        .input("order", Ref::Record("id"))
        .input("base_version", Ref::Record("version"))
        .visible_when(Cond::All(vec![
            Cond::Eq(Ref::Record("can_manage"), json!(true)),
            state,
        ]))
        .error("stale_version", (
            "This order changed. Reload it before trying again.",
            "Deze bestelling is gewijzigd. Laad de bestelling opnieuw voordat je het weer probeert.",
        ))
        .error("conflict:order_transition", (
            "This action is unavailable in the current order status. Reload the order.",
            "Deze actie is niet beschikbaar bij de huidige bestelstatus. Laad de bestelling opnieuw.",
        ))
}

fn order_text(text: (&'static str, &'static str)) -> Text {
    Text::from(text).arg("order", Ref::Record("number"))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct AdminOrderGet {
    order: Uuid,
}

read!(AdminOrderGet -> AdminOrderDetail, GET, ORDERS_VIEW);

#[derive(Serialize, schemars::JsonSchema)]
struct AdminOrderDetail {
    id: Uuid,
    number: String,
    site: String,
    market: String,
    status: OrderStatus,
    currency: String,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    created_at: Timestamp,
    version: Version,
    no_payment_required: bool,
    oversold: bool,
    cancel_state: Option<CancellationState>,
    can_manage: bool,
    placed_request_id: Option<Uuid>,
    paid_request_id: Option<Uuid>,
    lines: Vec<Line>,
    shipping_method: String,
    shipping_gross: String,
    net: String,
    tax: String,
    gross: String,
    email: String,
    phone: Option<String>,
    billing: Address,
    shipping: Address,
    vat_number: Option<String>,
    vat_status: String,
    vat_review: Option<String>,
    vat_reviewed_by: Option<ActorRef>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    vat_checked_at: Option<Timestamp>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    vat_reviewed_at: Option<Timestamp>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct Line {
    title: Option<String>,
    sku: String,
    quantity: String,
    gross: String,
}

impl AdminOrderGet {
    async fn run(self, cx: &ReadCx<'_>) -> Result<AdminOrderDetail, Error> {
        let order = authorized_order(cx, self.order).await?;
        let (customer, quote) = purchase(&order)?;
        let can_manage = match cx
            .access()
            .capability(cx.principal(), ORDERS_MANAGE.into(), Some(&order.site))
            .await
        {
            Ok(()) => true,
            Err(error) if error.kind == ErrorKind::PermissionDenied => false,
            Err(error) => return Err(error),
        };
        let (placed_request_id, paid_request_id) = history::resend_ids(&order, can_manage);
        let cancel_state = if order.status == OrderStatus::AwaitingPayment {
            let payment = crate::payments::active(order.id).await?;
            Some(CancellationState::for_payment(payment.as_ref()))
        } else {
            None
        };
        let vat_reviewed_by = reviewer(&order).await?;
        let vat_review = match order.vat_review.as_deref() {
            Some("pending") if !vat_review_open(&order) => Some("closed".to_owned()),
            _ => order.vat_review.clone(),
        };
        if quote.lines.len() != quote.taxes.lines.len() {
            return Err(errors::internal("Incomplete order tax breakdown."));
        }
        let amount = |minor| money(minor, &order.currency);
        let lines = quote
            .lines
            .into_iter()
            .zip(quote.taxes.lines)
            .map(|(line, tax)| {
                if tax.key != line.variant.0.to_string() {
                    return Err(errors::internal("Mismatched order tax line."));
                }
                Ok(Line {
                    title: line.title,
                    sku: line.sku,
                    quantity: line.quantity.get().to_string(),
                    gross: amount(tax.gross)?,
                })
            })
            .collect::<Result<_, Error>>()?;

        Ok(AdminOrderDetail {
            id: order.id,
            number: order.number,
            site: order.site,
            market: order.market,
            status: order.status,
            created_at: order.created_at,
            version: stored_version(order.version)?,
            no_payment_required: order.no_payment_required,
            oversold: order.oversold,
            cancel_state,
            can_manage,
            placed_request_id,
            paid_request_id,
            lines,
            shipping_method: quote.shipping_method.name,
            shipping_gross: amount(quote.taxes.shipping.gross)?,
            net: amount(order.net)?,
            tax: amount(order.tax)?,
            gross: amount(order.gross)?,
            currency: order.currency,
            shipping: customer.delivery().clone(),
            billing: customer.billing,
            email: customer.email,
            phone: customer.phone,
            vat_number: customer.vat_number,
            vat_status: order.vat_status,
            vat_review,
            vat_reviewed_by,
            vat_checked_at: order.vat_checked_at,
            vat_reviewed_at: order.vat_reviewed_at,
        })
    }
}

async fn reviewer(order: &Order) -> Result<Option<ActorRef>, Error> {
    let Some(kind) = order.vat_reviewed_by_kind.as_deref() else {
        return Ok(None);
    };
    let storage = laravel::resolve::<dyn Storage>()
        .await
        .map_err(errors::internal)?;
    let mut transaction = storage.begin().await?;
    let mut actor =
        oxleaf::audit::actor_ref(&mut transaction, kind, order.vat_reviewed_by_id).await?;
    transaction.rollback().await?;
    if actor.name.is_none() {
        actor.name = actor.user.map(|user| user.to_string());
    }
    if actor.token_name.is_none() {
        actor.token_name = actor.token.map(|token| token.to_string());
    }
    Ok(Some(actor))
}
