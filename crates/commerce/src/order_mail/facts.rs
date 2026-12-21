//! The order overview and its private status page share the same frozen purchase.

use std::collections::HashMap;

use oxleaf::Error;
use oxleaf::id::LeafId;
use oxleaf::query::leaves;
use oxleaf_money::{Currency, Decimal};

use super::{OrderItem, OrderView};
use crate::cart::checkout::Quote;
use crate::catalog::leaf_id;
use crate::models::{Order, OrderStatus};
use crate::ops::{OpCx, errors};

/// Read each product once on the order site, inside the placement transaction.
pub(crate) async fn freeze_titles(
    cx: &OpCx<'_>,
    site: &str,
    quote: &mut Quote,
) -> Result<(), Error> {
    let mut ids = quote
        .lines
        .iter()
        .map(|line| leaf_id(line.leaf_id))
        .collect::<Result<Vec<_>, _>>()?;
    ids.sort_unstable_by_key(LeafId::as_uuid);
    ids.dedup();

    let mut titles = HashMap::with_capacity(ids.len());
    // Oxleaf accepts at most 1,000 leaf identifiers in a query.
    for batch in ids.chunks(1_000) {
        let query = leaves().site(site).published().ids(batch).into_spec();
        for leaf in cx.storage.find(&query).await?.summaries {
            if let Some(title) = leaf.live_title.filter(|title| !title.trim().is_empty()) {
                titles.insert(leaf.id.as_uuid(), title);
            }
        }
    }
    for line in &mut quote.lines {
        line.title = titles.get(&line.leaf_id).cloned();
    }
    Ok(())
}

impl OrderView {
    pub(crate) fn from_order(order: &Order, shop: &str) -> Result<Self, Error> {
        let quote: Quote = serde_json::from_str(&order.snapshot).map_err(errors::internal)?;
        let currency = Currency::from_code(&order.currency).map_err(errors::internal)?;
        let dutch = is_dutch(&order.locale);
        let amount = |minor| money(minor, currency, dutch);

        if quote.lines.len() != quote.taxes.lines.len() {
            return Err(errors::internal("Incomplete order tax breakdown."));
        }
        let mut lines = Vec::with_capacity(quote.lines.len());
        for (line, tax) in quote.lines.into_iter().zip(quote.taxes.lines) {
            if tax.key != line.variant.0.to_string() {
                return Err(errors::internal("Mismatched order tax line."));
            }
            lines.push(OrderItem {
                title: line.title,
                sku: line.sku,
                quantity: line.quantity.get(),
                amount: amount(tax.gross),
            });
        }
        let status = match order.status {
            OrderStatus::AwaitingPayment => "awaiting_payment",
            OrderStatus::Paid => "paid",
            OrderStatus::Fulfilled => "fulfilled",
            OrderStatus::Cancelled => "cancelled",
            OrderStatus::Expired => "expired",
        };
        Ok(Self {
            number: order.number.clone(),
            shop: shop.to_owned(),
            locale: order.locale.clone(),
            status: status.to_owned(),
            no_payment_required: order.no_payment_required,
            currency: order.currency.clone(),
            lines,
            shipping_method: quote.shipping_method.name,
            shipping: amount(order.shipping),
            tax: amount(order.tax),
            total: amount(order.gross),
        })
    }

    /// Whether the order site's original locale selects the Dutch messages.
    #[must_use]
    pub fn dutch(&self) -> bool {
        is_dutch(&self.locale)
    }
}

fn is_dutch(locale: &str) -> bool {
    locale
        .split(['-', '_'])
        .next()
        .is_some_and(|language| language.eq_ignore_ascii_case("nl"))
}

fn money(minor: i64, currency: Currency, dutch: bool) -> String {
    let value = Decimal::new(minor, u32::from(currency.exponent()));
    let display = format!("{currency} {value}");
    if dutch {
        display.replace('.', ",")
    } else {
        display
    }
}
