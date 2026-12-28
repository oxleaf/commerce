//! A review seals the customer, the checked VAT number and the exact offer. Nothing in
//! the guest's request can change those terms at placement. The dispatcher owns all writes.

use std::time::Duration;

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::action::{Actor, ErrorData, Outcome, ReadCx};
use oxleaf::site::Site;
use oxleaf::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::input::CheckoutInput;
use super::number::allocate;
use super::reads::{OrderSummary, summary};
use super::vies::{VatCheck, VatStatus};
use crate::cart::checkout::{self, Quote};
use crate::cart::{CartView, storage};
use crate::catalog::{db_failed, next_version};
use crate::events::{OrderPaid, OrderPlaced};
use crate::markets::CommerceSettings;
use crate::models::{Cart, Order, OrderStatus};
use crate::ops::{OpCx, Target, changed, digest, errors};
use crate::payments::{Amount, gateways};

const CONFIRMATION_LIFETIME: Duration = Duration::from_mins(15);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    cart: Uuid,
    version: i64,
    site: String,
    market: String,
    actor: Value,
    visitor: Option<String>,
    valid_until: Timestamp,
    checkout: CheckoutInput,
    vat: VatCheck,
    quote: Quote,
}

/// This is the entire guest projection. Internal prices, stock and personal data remain sealed.
#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct Reviewed {
    confirmation: String,
    gateway: Option<String>,
    cart: CartView,
    currency: String,
    net: i64,
    tax: i64,
    gross: i64,
    vat_unverified: bool,
    vat_review: Option<String>,
}

impl Review {
    fn seal(self) -> Result<Reviewed, Error> {
        let confirmation = laravel::crypt::encrypt(&self).map_err(errors::internal)?;
        Ok(Reviewed {
            confirmation,
            gateway: self.checkout.gateway,
            cart: self.quote.cart,
            currency: self.quote.taxes.currency.code().to_owned(),
            net: self.quote.taxes.net,
            tax: self.quote.taxes.tax,
            gross: self.quote.taxes.gross,
            vat_unverified: self.vat.is_unverified(),
            vat_review: self.vat.pending.then(|| "pending".to_owned()),
        })
    }

    fn open(confirmation: &str) -> Result<Self, Error> {
        laravel::crypt::decrypt(confirmation).map_err(|_| denied())
    }

    fn check(&self, action: &PlaceOrder, cx: &OpCx<'_>) -> Result<(), Error> {
        if self.cart != action.cart
            || self.site != action.site
            || self.visitor != action.visitor
            || self.actor != json!(cx.actor)
        {
            return Err(denied());
        }
        Ok(())
    }

    /// Compare the terms the customer can accept. A rate can acquire a different timestamp
    /// or extra decimal places without changing the price. Freeze the latest calculation.
    fn compare(&self, cart: &Cart, fresh: &Quote, pending: bool) -> Result<(), Error> {
        let mut changes = Vec::new();
        if self.version != cart.version {
            changes.push("cart");
        }
        if self.quote.taxes.currency != fresh.taxes.currency {
            changes.push("currency");
        }
        if !self
            .quote
            .lines
            .iter()
            .map(line_terms)
            .eq(fresh.lines.iter().map(line_terms))
        {
            changes.push("lines");
        }
        if self.quote.shipping_method != fresh.shipping_method {
            changes.push("shipping");
        }
        if self.quote.taxes != fresh.taxes {
            changes.push("taxes");
        }
        if self.vat.pending != pending {
            changes.push("vat_review");
        }
        if changes.is_empty() {
            return Ok(());
        }
        Err(errors::conflict(
            "checkout_changed",
            json!({
                "changes":changes,
                "before":offer(&self.quote,self.vat.pending),
                "after":offer(fresh,pending),
            }),
            "The cart has changed. Check the revised amounts and confirm again.",
        ))
    }
}

fn line_terms(line: &checkout::FrozenLine) -> (Uuid, &str, i64, i64, bool, &str) {
    (
        line.variant.0,
        &line.sku,
        line.quantity.get(),
        line.unit_price,
        line.prices_include_tax,
        &line.tax_category,
    )
}

fn offer(quote: &Quote, pending: bool) -> Value {
    json!({"cart":quote.cart,"currency":quote.taxes.currency,"net":quote.taxes.net,
        "tax":quote.taxes.tax,"gross":quote.taxes.gross,"vat_review":pending.then_some("pending")})
}

fn denied() -> Error {
    Error::new(
        ErrorKind::PermissionDenied,
        "This confirmation cannot be used for this order.",
        ErrorData::PermissionDenied {
            permission: None,
            site: None,
            reason: Some("checkout_confirmation".to_owned()),
        },
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CheckoutReview {
    pub(crate) site: String,
    cart: Uuid,
    #[serde(deserialize_with = "crate::orders::input::object")]
    #[schemars(with = "CheckoutInput")]
    checkout: CheckoutInput,
}

impl CheckoutReview {
    pub(crate) async fn run(
        self,
        cx: &ReadCx<'_>,
        settings: &CommerceSettings,
    ) -> Result<Reviewed, Error> {
        super::staff_checkout(cx, cx.sites(), &self.site).await?;
        let site = cx
            .sites()
            .site(&self.site)
            .ok_or_else(|| errors::not_found("site", &self.site))?;
        let condition = storage::active(settings, cx.now())? & Cart::id.eq(self.cart);
        review(
            settings,
            site,
            condition,
            self.checkout,
            *cx.principal().actor(),
            None,
            cx.now(),
        )
        .await
    }
}

pub(crate) async fn guest_review(
    site: &Site,
    visitor: String,
    input: CheckoutInput,
) -> Result<Reviewed, Error> {
    let settings = crate::reads::settings().await?;
    let now = oxleaf::clock::now();
    let market = settings
        .market_of_site(site.handle())
        .ok_or_else(|| errors::not_found("market", site.handle()))?;
    let condition = storage::visitor(&market.handle, &visitor, now)?;
    review(
        &settings,
        site,
        condition,
        input,
        Actor::Extension {
            namespace: "commerce",
        },
        Some(visitor),
        now,
    )
    .await
}

async fn review(
    settings: &CommerceSettings,
    site: &Site,
    condition: db::Condition,
    mut input: CheckoutInput,
    actor: Actor,
    visitor: Option<String>,
    now: Timestamp,
) -> Result<Reviewed, Error> {
    let market = settings
        .market_of_site(site.handle())
        .ok_or_else(|| errors::not_found("market", site.handle()))?;
    let destination = input.validate(market)?;
    let (cart, quote) = checkout::review_quote(
        settings,
        site,
        condition,
        destination,
        &input.shipping_method,
        now,
    )
    .await?;
    // VIES is contacted only for an authorized, valid checkout, outside the placement transaction.
    let vat = input.verify(market).await?;
    input.gateway = settings
        .select_gateway(
            site.handle(),
            Amount::new(quote.taxes.gross, quote.taxes.currency),
            input.gateway.as_deref(),
        )
        .await?;
    Review {
        cart: cart.id,
        version: cart.version,
        site: site.handle().to_owned(),
        market: cart.market,
        actor: json!(actor),
        visitor,
        valid_until: now
            .checked_add(CONFIRMATION_LIFETIME)
            .map_err(errors::internal)?,
        checkout: input,
        vat,
        quote,
    }
    .seal()
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PlaceOrder {
    pub(crate) site: String,
    cart: Uuid,
    confirmation: String,
    /// Only the web handler can supply the digest of a decrypted visitor cookie.
    #[serde(skip)]
    pub(crate) visitor: Option<String>,
}

impl PlaceOrder {
    pub(crate) fn guest(
        site: String,
        visitor: String,
        confirmation: String,
    ) -> Result<Self, Error> {
        let review = Review::open(&confirmation)?;
        Ok(Self {
            site,
            cart: review.cart,
            confirmation,
            visitor: Some(visitor),
        })
    }

    pub(crate) fn validate(&self, cx: &OpCx<'_>) -> std::future::Ready<Result<(), Error>> {
        std::future::ready(
            Review::open(&self.confirmation).and_then(|review| review.check(self, cx)),
        )
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<OrderSummary>, Error> {
        let mut review = Review::open(&self.confirmation)?;
        review.check(&self, cx)?;
        let market = cx
            .settings
            .market_of_site(&self.site)
            .filter(|market| market.handle == review.market)
            .ok_or_else(denied)?;
        let cart = Cart::query()
            .lock_for_update()
            .filter(Cart::id.eq(self.cart) & Cart::market.eq(market.handle.as_str()))
            .first()
            .await
            .map_err(db_failed)?;
        let confirmation_digest = digest(&self.confirmation);
        // Read after acquiring the lock: a concurrent retry may have placed the order while
        // we were waiting. Its cart may also have been retired by payment in the meantime.
        let prior = Order::query()
            .use_write_connection()
            .filter(Order::cart_id.eq(self.cart))
            .first()
            .await
            .map_err(db_failed)?;
        if let Some(order) = prior {
            if order.confirmation_digest == confirmation_digest {
                if self.visitor.is_some()
                    && cx.now
                        >= order
                            .created_at
                            .checked_add(super::RECEIPT_LIFETIME)
                            .map_err(errors::internal)?
                {
                    return Err(denied());
                }
                return Ok(Outcome::unchanged(summary(&order)?));
            }
            return Err(errors::conflict(
                "cart_locked",
                json!({}),
                "This cart already has an order.",
            ));
        }
        if cx.now >= review.valid_until {
            return Err(errors::conflict(
                "checkout_expired",
                json!({}),
                "Review the cart again before placing this order.",
            ));
        }
        let cart = cart
            .filter(|cart| {
                self.visitor
                    .as_ref()
                    .is_none_or(|visitor| *visitor == cart.token_digest)
            })
            .ok_or_else(denied)?;
        if cart.visitor_changed_at <= storage::expired_by(cx.now)? {
            return Err(errors::not_found("cart", "current"));
        }
        let site = crate::cart::reads::site(&self.site).await?;
        let destination = review.checkout.validate(market)?;
        let fresh = checkout::quote(
            cx.settings,
            &site,
            &cart,
            destination,
            &review.checkout.shipping_method,
            cx.now,
        )
        .await?;
        let pending = review.checkout.needs_review(market, review.vat.status);
        review.compare(&cart, &fresh, pending)?;
        // A provider lookup under the cart lock would keep the transaction open during HTTP.
        match (fresh.taxes.gross, review.checkout.gateway.as_deref()) {
            (0, None) => {}
            (1.., Some(handle)) if cx.settings.gateway(&review.site, handle).is_some() => {}
            _ => return Err(gateways::unavailable()),
        }
        review.quote = fresh;
        crate::order_mail::facts::freeze_titles(cx, &review.site, &mut review.quote).await?;
        save(cx, review, &cart, confirmation_digest).await
    }
}

async fn save(
    cx: &OpCx<'_>,
    review: Review,
    cart: &Cart,
    confirmation_digest: String,
) -> Result<Outcome<OrderSummary>, Error> {
    let email_index =
        super::email_index::current(&review.checkout.email).map_err(errors::internal)?;
    let customer = laravel::crypt::encrypt(&review.checkout).map_err(errors::internal)?;
    let snapshot = serde_json::to_string(&review.quote).map_err(errors::internal)?;
    let taxes = &review.quote.taxes;
    let vat_status = match review.vat.status {
        VatStatus::NotProvided => "not_provided",
        VatStatus::Valid => "valid",
        VatStatus::Unverified => "unverified",
    };
    let expires_at = cx
        .now
        .checked_add(cx.settings.payment_window)
        .map_err(errors::internal)?;
    let number = allocate(cx.settings, cx.now).await?;
    let no_payment_required = taxes.gross == 0;
    let status = if no_payment_required {
        OrderStatus::Paid
    } else {
        OrderStatus::AwaitingPayment
    };
    let mut order = laravel::model::create!(Order {
        cart_id: cart.id,
        confirmation_digest: confirmation_digest,
        number: number,
        market: cart.market.clone(),
        site: review.site,
        locale: review.quote.locale,
        status: status,
        gateway: review.checkout.gateway,
        payment_id: None,
        no_payment_required: no_payment_required,
        currency: taxes.currency.code().to_owned(),
        net: taxes.net,
        tax: taxes.tax,
        gross: taxes.gross,
        shipping: taxes.shipping.gross,
        oversold: false,
        customer: customer,
        email_index: Some(email_index),
        snapshot: snapshot,
        vat_status: vat_status.to_owned(),
        vat_checked_at: review.vat.checked_at,
        vat_review: review.vat.pending.then(|| "pending".to_owned()),
        vat_reviewed_at: None,
        vat_reviewed_by_kind: None,
        vat_reviewed_by_id: None,
        expires_at: expires_at,
        paid_at: no_payment_required.then_some(cx.now),
        fulfilled_at: None,
        cancelled_at: None,
        expired_at: None,
        version: 1,
        updated_by_kind: cx.updated_by_kind().to_owned(),
        updated_by_id: cx.updated_by_id(),
        created_at: cx.now,
        updated_at: cx.now,
    })
    .await
    .map_err(db_failed)?;
    save_lines(order.id, &review.quote.lines).await?;
    let last_visit = if review.visitor.is_some() {
        cx.now
    } else {
        cart.visitor_changed_at
    };
    finish_cart(cx, cart, &mut order, last_visit).await?;
    crate::order_mail::delivery::prepare(cx, &order, crate::order_mail::MailKind::Placed, None)
        .await?;

    let mut result = changed(
        summary(&order)?,
        Target::Order,
        Some(order.id),
        &order.number,
        json!({}),
        OrderPlaced {
            meta: cx.event_meta(),
            order: order.id,
        },
    );
    result.audit.site = Some(order.site);
    if no_payment_required {
        result.events.push(Box::new(OrderPaid {
            meta: cx.event_meta(),
            order: order.id,
        }));
    }
    Ok(result)
}

async fn save_lines(order: Uuid, lines: &[checkout::FrozenLine]) -> Result<(), Error> {
    let rows: Vec<_> = lines
        .iter()
        .map(|line| {
            values! {
                order_id: order,
                variant_id: line.variant.0,
                quantity: line.quantity.get()
            }
        })
        .collect();
    db::table("commerce_order_lines")
        .insert(rows)
        .await
        .map_err(db_failed)?;
    Ok(())
}

/// Only a payable balance keeps a cart for a later payment attempt.
async fn finish_cart(
    cx: &OpCx<'_>,
    cart: &Cart,
    order: &mut Order,
    last_visit: Timestamp,
) -> Result<(), Error> {
    if order.no_payment_required {
        if super::lifecycle::take_stock(cx, order.id).await? {
            order
                .update()
                .oversold(true)
                .updated_at(cx.now)
                .await
                .map_err(db_failed)?;
        }
        Cart::query()
            .filter(Cart::id.eq(cart.id))
            .delete()
            .await
            .map_err(db_failed)?;
        return Ok(());
    }

    db::table("commerce_carts")
        .filter(col("id").eq(cart.id))
        .update(values! {
            site: order.site.as_str(),
            version: next_version(cart.version)?,
            updated_at: cx.now,
            visitor_changed_at: last_visit,
            updated_by_kind: cx.updated_by_kind(),
            updated_by_id: cx.updated_by_id()
        })
        .await
        .map_err(db_failed)?;
    Ok(())
}
