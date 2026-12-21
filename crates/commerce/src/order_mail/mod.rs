//! Customer-facing order messages and the private status page. Site renderers receive
//! only the document fields they can show, never the buyer's record or a payment object.

pub(crate) mod delivery;
pub(crate) mod facts;
pub(crate) mod management;
mod preferences;
mod status;
pub(crate) mod templates;

use laravel::http::client::reqwest::Url;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{Action, Dispatcher, Outcome, Principal};
use oxleaf::site::Site;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::Commerce;
use crate::events::{OrderMailRequested, OrderMailUpdated};
use crate::markets::CommerceSettings;
use crate::models::{Order, OrderMail};
use crate::ops::{self, OpCx, Target, errors};
use crate::orders::RECEIPT_LIFETIME;
use crate::payments;

pub(crate) use preferences::Preferences;

/// One automatic notification per order and kind. Staff may explicitly request another.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum MailKind {
    /// An overview of the original order, including free orders.
    Placed,
    /// The receipt for a verified positive payment.
    Paid,
}

impl MailKind {
    /// The value in the API and delivery history.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Placed => "placed",
            Self::Paid => "paid",
        }
    }
}

/// What a guest can do now. A missing payment action never grants permission to pay.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PaymentAction {
    /// Start or resume payment in the guest's browser.
    Pay,
    /// Wait for confirmation without starting a second charge.
    Wait,
    /// No payment action is available.
    None,
}

/// An item as purchased. All monetary strings are formatted in the order currency.
#[derive(Clone, Serialize)]
pub struct OrderItem {
    /// Published title on the order site at placement, if available.
    pub title: Option<String>,
    /// Original variant SKU.
    pub sku: String,
    /// Units ordered.
    pub quantity: i64,
    /// Gross line total.
    pub amount: String,
}

/// The immutable purchase together with its current order status.
#[derive(Clone, Serialize)]
pub struct OrderView {
    /// The customer's order number.
    pub number: String,
    /// The name of the order site.
    pub shop: String,
    /// Locale captured at placement.
    pub locale: String,
    /// Current order status, for example `awaiting_payment`.
    pub status: String,
    /// True for an order that completed without an external charge.
    pub no_payment_required: bool,
    /// The order's ISO 4217 currency code.
    pub currency: String,
    /// Original quantities and gross line amounts.
    pub lines: Vec<OrderItem>,
    /// Name of the selected shipping method at placement.
    pub shipping_method: String,
    /// Gross delivery charge.
    pub shipping: String,
    /// Tax already included in the total.
    pub tax: String,
    /// Gross total, including delivery.
    pub total: String,
}

/// Data a site can use to customize the subject, HTML and plain text of a message.
#[derive(Clone, Serialize)]
pub struct MailData {
    /// Customer-facing order information.
    pub order: OrderView,
    /// Which message to render.
    pub kind: MailKind,
    /// Private status page URL, absent when access has expired.
    pub link: Option<String>,
    /// Whether a payment invitation makes sense.
    pub action: PaymentAction,
}

/// A site's replacement email. The delivery service always addresses the original buyer.
#[derive(Clone)]
pub struct MailContent {
    /// One-line subject.
    pub subject: String,
    /// HTML body.
    pub html: String,
    /// Plain text body.
    pub text: String,
}

/// The private page's display data. Never publish or cache it.
#[derive(Clone, Serialize)]
pub struct StatusPage {
    /// Customer-facing order information.
    pub order: OrderView,
    /// Payment or waiting state.
    pub action: PaymentAction,
    /// Signed POST endpoint, empty when payment is unavailable.
    pub payment_url: String,
    /// Shop endpoint to establish the browser's CSRF session for a payment.
    pub cart_url: String,
    /// Choices when a new attempt may use a different gateway.
    pub gateways: Vec<String>,
    /// Response-specific content security policy nonce for local styles and scripts.
    pub nonce: String,
}

/// A worker has no guest request origin. Seal the order and site using Laravel's
/// application key and resolve the page from the site's configured origin.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Access {
    commerce_order_status: Uuid,
    site: String,
}

fn accessible(order: &Order, now: Timestamp) -> Result<bool, Error> {
    Ok(now
        < order
            .created_at
            .checked_add(RECEIPT_LIFETIME)
            .map_err(errors::internal)?)
}

pub(crate) fn status_url(
    order: &Order,
    site: &Site,
    now: Timestamp,
) -> Result<Option<String>, Error> {
    if site.handle() != order.site || !accessible(order, now)? {
        return Ok(None);
    }
    let access = laravel::crypt::encrypt(&Access {
        commerce_order_status: order.id,
        site: order.site.clone(),
    })
    .map_err(errors::internal)?;
    let mut url = Url::parse(&format!(
        "{}/commerce/{}/order-status",
        site.origin(),
        site.handle()
    ))
    .map_err(errors::internal)?;
    url.query_pairs_mut().append_pair("access", &access);
    Ok(Some(url.to_string()))
}

pub(crate) async fn from_access(site: &str, access: &str, now: Timestamp) -> Result<Order, Error> {
    let denied = || errors::not_found("order", "current");
    let token: Access = laravel::crypt::decrypt(access).map_err(|_| denied())?;
    if token.site != site {
        return Err(denied());
    }
    let order = crate::orders::find(token.commerce_order_status).await?;
    if order.site != site || !accessible(&order, now)? {
        return Err(denied());
    }
    Ok(order)
}

/// Reading the page must never create a payment or contact the provider.
pub(crate) async fn payment_action(
    order: &Order,
    settings: &CommerceSettings,
    now: Timestamp,
) -> Result<(PaymentAction, Vec<String>), Error> {
    if order.status != crate::models::OrderStatus::AwaitingPayment || order.no_payment_required {
        return Ok((PaymentAction::None, Vec::new()));
    }
    if let Some(attempt) = payments::active(order.id).await? {
        let resume = attempt.status == "open"
            && !attempt.cancel_requested
            && attempt.checkout_url.is_some()
            && payments::start::payable(order, now);
        return Ok((
            if resume {
                PaymentAction::Pay
            } else {
                PaymentAction::Wait
            },
            Vec::new(),
        ));
    }
    if !payments::start::payable(order, now) || order.gateway.is_none() {
        return Ok((PaymentAction::None, Vec::new()));
    }
    let gateways = settings
        .gateways
        .sites
        .get(&order.site)
        .into_iter()
        .flatten()
        .filter(|handle| settings.gateway(&order.site, handle).is_some())
        .cloned()
        .collect::<Vec<_>>();
    if gateways.is_empty() {
        return Ok((PaymentAction::None, Vec::new()));
    }
    if payments::start::has_ended_attempt(order.id).await? {
        return Ok((PaymentAction::Pay, gateways));
    }
    let available = order
        .gateway
        .as_ref()
        .is_some_and(|handle| gateways.contains(handle));
    Ok((
        if available {
            PaymentAction::Pay
        } else {
            PaymentAction::None
        },
        Vec::new(),
    ))
}

pub(crate) async fn content(
    order: &Order,
    kind: MailKind,
    settings: &CommerceSettings,
    combined: bool,
) -> Result<MailContent, Error> {
    let site = crate::cart::reads::site(&order.site).await?;
    let now = oxleaf::clock::now();
    let link = status_url(order, &site, now)?;
    let action = if link.is_some() && kind == MailKind::Placed {
        payment_action(order, settings, now).await?.0
    } else {
        PaymentAction::None
    };
    let data = MailData {
        order: OrderView::from_order(order, site.name())?,
        kind,
        link,
        action,
    };
    Ok(settings.render_mail(&order.site, &data, combined))
}

pub(crate) async fn dispatch<A: Action>(action: A) -> Result<A::Output, Error> {
    laravel::resolve::<Dispatcher>()
        .await
        .map_err(errors::internal)?
        .dispatch(&Principal::extension::<Commerce>(), action)
        .await
}

/// Delivery events carry only identifiers. The audit never records the recipient or link.
fn change<T>(
    output: T,
    order: &Order,
    mail: &OrderMail,
    event: impl oxleaf::action::ContentEvent,
) -> Outcome<T> {
    let mut result = ops::changed(
        output,
        Target::Order,
        Some(order.id),
        &order.number,
        json!({"delivery":mail.id,"kind":mail.kind,"status":mail.status,"attempts":mail.attempts,"reason":mail.reason}),
        event,
    );
    result.audit.site = Some(order.site.clone());
    result
}

fn requested<T>(cx: &OpCx<'_>, output: T, order: &Order, mail: &OrderMail) -> Outcome<T> {
    change(
        output,
        order,
        mail,
        OrderMailRequested {
            meta: cx.event_meta(),
            order: order.id,
            delivery: mail.id,
        },
    )
}

fn updated<T>(cx: &OpCx<'_>, output: T, order: &Order, mail: &OrderMail) -> Outcome<T> {
    change(
        output,
        order,
        mail,
        OrderMailUpdated {
            meta: cx.event_meta(),
            order: order.id,
            delivery: mail.id,
        },
    )
}
