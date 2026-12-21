//! A self-contained receipt. Only the payment form needs a script.

use std::fmt::Write as _;

use super::templates::{escape, status};
use super::{OrderView, PaymentAction, StatusPage};

const PAY_SCRIPT: &str = include_str!("status/pay.js");
const STYLE: &str = include_str!("status/style.css");

pub(crate) fn render(data: &StatusPage) -> String {
    let order = &data.order;
    let label = |en, nl| if order.dutch() { nl } else { en };
    let lang = label("en", "nl");
    let shop = escape(&order.shop);
    let number = escape(&order.number);
    let reference = label("Order", "Bestelling");
    let heading = status(order, data.action);
    let privacy = label("Keep this link private", "Houd deze link privé");
    let description = message(data);
    let summary = label("Order summary", "Besteloverzicht");
    let delivery = label("Delivery", "Verzending");
    let total = label("Total", "Totaal");
    let tax = label("VAT included", "Inbegrepen btw");

    format!(
        r#"<!doctype html>
<html lang="{lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer">
<meta name="robots" content="noindex, nofollow">
<title>{reference} {number} · {shop}</title>
<style nonce="{nonce}">{STYLE}</style>
</head>
<body>
<header>
    <strong>{shop}</strong>
    <span>
        <svg aria-hidden="true" viewBox="0 0 24 24" width="18" height="18">
            <rect x="4" y="10" width="16" height="12" rx="3"/>
            <path d="M7 10V7a5 5 0 0 1 10 0v3M12 15v2"/>
        </svg>
        {privacy}
    </span>
</header>
<main>
    <div class="intro">
        <p class="number">{reference} <bdi>{number}</bdi></p>
        <h1 id="status">{heading}</h1>
        <p>{description}</p>
    </div>
    <section aria-labelledby="summary">
        <h2 id="summary">{summary}</h2>
        <ul id="items" role="list">{items}</ul>
        <dl>
            <div><dt>{delivery} <span>{method}</span></dt><dd>{shipping}</dd></div>
            <div class="total"><dt>{total}</dt><dd id="total">{amount}</dd></div>
            <div class="tax"><dt>{tax}</dt><dd>{included}</dd></div>
        </dl>
    </section>
    {action}
</main>
</body>
</html>"#,
        nonce = escape(&data.nonce),
        items = items(order),
        method = escape(&order.shipping_method),
        shipping = escape(&order.shipping),
        amount = escape(&order.total),
        included = escape(&order.tax),
        action = action(data),
    )
}

fn message(data: &StatusPage) -> &'static str {
    let order = &data.order;
    let (en, nl) = match data.action {
        PaymentAction::Pay if !data.gateways.is_empty() => (
            "The previous payment didn’t go through. You can try again with this order.",
            "De vorige betaling is niet gelukt. Je kunt het met deze bestelling opnieuw proberen.",
        ),
        PaymentAction::Pay => (
            "We’ve received your order. Complete your payment to finish checkout.",
            "Je bestelling is binnen. Rond de betaling af om je aankoop te voltooien.",
        ),
        PaymentAction::Wait => (
            "Please don’t pay again. Refresh the status in a few minutes.",
            "Betaal niet opnieuw. Vernieuw de status over een paar minuten.",
        ),
        PaymentAction::None => match order.status.as_str() {
            "paid" if order.no_payment_required => (
                "Thank you. We’ve received your order.",
                "Bedankt, we hebben je bestelling ontvangen.",
            ),
            "paid" => (
                "Thank you. We’ve received your payment.",
                "Bedankt, we hebben je betaling ontvangen.",
            ),
            "fulfilled" if order.no_payment_required => {
                ("No payment required.", "Geen betaling nodig.")
            }
            "fulfilled" => (
                "Your order is complete. You can keep this summary for your records.",
                "Je bestelling is afgerond. Je kunt dit overzicht bewaren voor je administratie.",
            ),
            "cancelled" => (
                "This order was cancelled. Contact the shop if you didn’t expect this.",
                "Deze bestelling is geannuleerd. Had je dit niet verwacht? Neem dan contact op met de winkel.",
            ),
            "expired" => (
                "The payment window has closed. Contact the shop if you still want to order these items.",
                "De betaaltermijn is verstreken. Wil je deze artikelen nog bestellen? Neem dan contact op met de winkel.",
            ),
            _ => (
                "Online payment is unavailable for this order. Contact the shop if you need help.",
                "Je kunt deze bestelling niet online betalen. Neem voor hulp contact op met de winkel.",
            ),
        },
    };
    if order.dutch() { nl } else { en }
}

fn items(order: &OrderView) -> String {
    let quantity = if order.dutch() { "Aantal" } else { "Quantity" };
    let mut html = String::new();
    for item in &order.lines {
        let sku = escape(&item.sku);
        let product = match &item.title {
            Some(title) => format!("<strong>{}</strong><small>SKU {sku}</small>", escape(title)),
            None => format!("<strong>{sku}</strong>"),
        };
        let _ = write!(
            html,
            r#"<li><div>{product} <span class="quantity">{quantity} {}</span></div> <bdi>{}</bdi></li>"#,
            item.quantity,
            escape(&item.amount)
        );
    }
    html
}

fn action(data: &StatusPage) -> String {
    let label = |en, nl| if data.order.dutch() { nl } else { en };
    let refresh = label("Refresh status", "Status vernieuwen");
    match data.action {
        PaymentAction::None => String::new(),
        PaymentAction::Wait => format!(r#"<a id="refresh" href="">{refresh}</a>"#),
        PaymentAction::Pay => {
            let pay = label("Continue payment", "Verder met betalen");
            let busy = label("Opening payment…", "Betaling openen…");
            let unavailable = label(
                "This payment option is unavailable. Choose another option if possible, or try again later.",
                "Deze betaalmethode is niet beschikbaar. Kies indien mogelijk een andere methode of probeer het later opnieuw.",
            );
            let error = label(
                "We couldn’t open the payment page. Check your order status before trying again.",
                "We konden de betaalpagina niet openen. Controleer je bestelstatus voordat je het opnieuw probeert.",
            );
            let enable = label(
                "Enable JavaScript to continue payment.",
                "Schakel JavaScript in om verder te betalen.",
            );
            format!(
                r#"<div class="action">
    <p id="gateway-error" role="alert" tabindex="-1" hidden>{unavailable}</p>
    <form id="payment" method="post" action="{url}" data-cart-url="{cart}" hidden>
        {gateways}
        <button id="pay" type="submit" data-busy="{busy}">{pay}
            <svg aria-hidden="true" viewBox="0 0 24 24" width="20" height="20">
                <path d="M4 12h16m-7-7 7 7-7 7"/>
            </svg>
        </button>
    </form>
    <noscript>{enable}</noscript>
    <div id="payment-error" role="alert" hidden><p>{error}</p><a href="">{refresh}</a></div>
    <script nonce="{nonce}">{PAY_SCRIPT}</script>
</div>"#,
                nonce = escape(&data.nonce),
                url = escape(&data.payment_url),
                cart = escape(&data.cart_url),
                gateways = gateway_choice(data),
            )
        }
    }
}

fn gateway_choice(data: &StatusPage) -> String {
    let mut html = String::new();
    if let [gateway] = &data.gateways[..] {
        let _ = write!(
            html,
            r#"<input type="hidden" name="gateway" value="{}">"#,
            escape(gateway)
        );
    } else if !data.gateways.is_empty() {
        let label = if data.order.dutch() {
            "Betaalprovider"
        } else {
            "Payment provider"
        };
        let _ = write!(
            html,
            r#"<label for="gateway">{label}</label><select id="gateway" name="gateway">"#
        );
        for gateway in &data.gateways {
            let name = escape(gateway);
            let _ = write!(html, r#"<option value="{name}">{name}</option>"#);
        }
        html.push_str("</select>");
    }
    html
}
