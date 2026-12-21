//! Built-in order emails and the customer-facing labels shared with the status page.

use std::fmt::Write as _;

use super::{MailContent, MailData, MailKind, OrderView, PaymentAction};

pub(crate) fn render(data: &MailData, combined: bool) -> MailContent {
    let order = &data.order;
    let dutch = order.dutch();
    let (prefix, amount_label) = match (data.kind, dutch) {
        (MailKind::Placed, true) => ("Bestelling", "Totaal"),
        (MailKind::Placed, false) => ("Order", "Total"),
        (MailKind::Paid, true) => ("Betaling ontvangen voor bestelling", "Betaald bedrag"),
        (MailKind::Paid, false) => ("Payment received for order", "Amount paid"),
    };
    let subject = format!("{prefix} {}", order.number);
    let status = if combined && order.status == "fulfilled" {
        if dutch {
            "Betaald · Afgehandeld"
        } else {
            "Paid · Fulfilled"
        }
    } else {
        status(order, data.action)
    };
    let mut text = format!("{}\n\n{subject}\n{status}\n\n", order.shop);
    let mut rows = String::new();
    if data.kind == MailKind::Placed {
        for item in &order.lines {
            let name = item.title.as_deref().unwrap_or(&item.sku);
            row(
                &mut text,
                &mut rows,
                &format!("{} × {name}", item.quantity),
                item.title.as_ref().map(|_| item.sku.as_str()),
                &item.amount,
            );
        }
        row(
            &mut text,
            &mut rows,
            if dutch { "Verzending" } else { "Shipping" },
            Some(&order.shipping_method),
            &order.shipping,
        );
        text.push('\n');
    }

    let _ = writeln!(text, "{amount_label}  {}", order.total);
    let notes = if data.kind == MailKind::Placed {
        let tax = if dutch {
            "Inclusief btw"
        } else {
            "VAT included"
        };
        let mut notes = format!("{tax}  {}", order.tax);
        if order.no_payment_required && order.status != "paid" {
            notes.push('\n');
            notes.push_str(no_payment(dutch));
        }
        let _ = writeln!(text, "{notes}");
        escape(&notes).replace('\n', "<br>")
    } else {
        String::new()
    };

    let action = data
        .link
        .as_deref()
        .map_or_else(String::new, |url| private_link(data, url, &mut text));
    let html = format!(
        include_str!("templates/message.html"),
        language = if dutch { "nl" } else { "en" },
        shop = escape(&order.shop),
        subject = escape(&subject),
        status = status,
        rows = rows,
        amount_label = amount_label,
        amount = escape(&order.total),
        notes = notes,
        action = action,
    );
    MailContent {
        subject,
        html,
        text,
    }
}

fn row(text: &mut String, rows: &mut String, label: &str, detail: Option<&str>, amount: &str) {
    text.push_str(label);
    let description = detail.map_or_else(String::new, |value| {
        let _ = write!(text, " ({value})");
        format!(
            r#"<br><span style="font-size:14px;font-weight:400;color:#52675f">{}</span>"#,
            escape(value)
        )
    });
    let _ = writeln!(text, "  {amount}");
    let _ = write!(
        rows,
        r#"<tr>
          <th scope="row" align="left" style="padding:14px 12px 14px 0;border-bottom:1px solid #dfe7e2;vertical-align:top;font-weight:600;overflow-wrap:anywhere">{}{description}</th>
          <td align="right" style="padding:14px 0;border-bottom:1px solid #dfe7e2;vertical-align:top">{}</td>
        </tr>"#,
        escape(label),
        escape(amount)
    );
}

fn private_link(data: &MailData, url: &str, text: &mut String) -> String {
    let order = &data.order;
    let payable = data.kind == MailKind::Placed
        && order.status == "awaiting_payment"
        && !order.no_payment_required
        && data.action == PaymentAction::Pay;
    let label = match (payable, order.dutch()) {
        (true, true) => "Verder met betalen",
        (true, false) => "Continue payment",
        (false, true) => "Bekijk bestelling",
        (false, false) => "View order",
    };
    let privacy = if order.dutch() {
        "Houd deze link privé. Iedereen met de link kan je bestelling bekijken."
    } else {
        "Keep this link private. Anyone with the link can view your order."
    };
    let _ = writeln!(text, "\n{label}\n{url}\n\n{privacy}");
    format!(
        r##"<table role="presentation" cellpadding="0" cellspacing="0" border="0" style="margin-top:24px">
          <tr><td bgcolor="#164a39" style="border-radius:8px">
            <a href="{}" style="display:inline-block;background:#164a39;border:14px solid #164a39;border-width:14px 22px;border-radius:8px;color:#ffffff;font-weight:700;line-height:20px;text-decoration:none">{label}</a>
          </td></tr>
        </table>
        <p style="margin:18px 0 0;font-size:13px;line-height:20px;color:#52675f">{privacy}</p>"##,
        escape(url)
    )
}

pub(crate) fn status(order: &OrderView, action: PaymentAction) -> &'static str {
    let (nl, en) = match order.status.as_str() {
        "fulfilled" => ("Afgehandeld", "Fulfilled"),
        "cancelled" => ("Geannuleerd", "Cancelled"),
        "expired" => ("Verlopen", "Expired"),
        _ if order.no_payment_required => return no_payment(order.dutch()),
        "paid" => ("Betaald", "Paid"),
        "awaiting_payment" if action == PaymentAction::Wait => {
            ("Betaling wordt verwerkt", "Payment processing")
        }
        "awaiting_payment" => ("Wacht op betaling", "Awaiting payment"),
        _ => ("Bestelling ontvangen", "Order received"),
    };
    if order.dutch() { nl } else { en }
}

fn no_payment(dutch: bool) -> &'static str {
    if dutch {
        "Geen betaling nodig"
    } else {
        "No payment required"
    }
}

pub(crate) fn escape(value: &str) -> String {
    // Older mail clients understand the numeric apostrophe but not the XML entity.
    quick_xml::escape::escape(value).replace("&apos;", "&#39;")
}
