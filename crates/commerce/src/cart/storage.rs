//! Shared persistence for the cart actions and reads. A cart expires independently of pruning.

use std::collections::BTreeMap;
use std::time::Duration;

use laravel::db::{self, Condition, FromRow, col, values};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::{Destination, Quantity, Region};

use super::{CartView, Shop, State, checkout::Quote};
use crate::catalog::db_failed;
use crate::markets::CommerceSettings;
use crate::models::{Cart, Order, OrderStatus};
use crate::ops::{OpCx, errors};
use crate::prices::stored_currency;

pub(super) const CARTS: &str = "commerce_carts";
const LINES: &str = "commerce_cart_lines";

pub(crate) fn expired_by(now: Timestamp) -> Result<Timestamp, Error> {
    now.checked_sub(Duration::from_hours(30 * 24))
        .map_err(errors::internal)
}

/// An open order owns its cart until payment, cancellation or expiry removes it.
pub(super) fn pending() -> Condition {
    Cart::id.is_in(
        Order::query()
            .filter(Order::status.eq(OrderStatus::AwaitingPayment))
            .select_column(Order::cart_id),
    )
}

/// Writers check this after taking the cart lock, including the path that clears a cart.
pub(super) async fn ensure_unlocked(id: Uuid) -> Result<(), Error> {
    if Order::query()
        .use_write_connection()
        .filter(Order::cart_id.eq(id) & Order::status.eq(OrderStatus::AwaitingPayment))
        .exists()
        .await
        .map_err(db_failed)?
    {
        return Err(locked());
    }
    Ok(())
}

pub(super) fn locked() -> Error {
    errors::conflict(
        "cart_locked",
        serde_json::json!({}),
        "The order for this cart is awaiting payment.",
    )
}

fn current(now: Timestamp) -> Result<Condition, Error> {
    Ok(Cart::visitor_changed_at.gt(expired_by(now)?) | pending())
}

/// A cart belongs to its market even when its last site moves elsewhere.
pub(crate) fn active(settings: &CommerceSettings, now: Timestamp) -> Result<Condition, Error> {
    let markets: Vec<_> = settings
        .markets()
        .iter()
        .map(|market| market.handle.as_str())
        .collect();
    Ok(current(now)? & Cart::market.is_in(markets))
}

pub(crate) fn visitor(market: &str, digest: &str, now: Timestamp) -> Result<Condition, Error> {
    Ok(current(now)? & Cart::market.eq(market) & Cart::token_digest.eq(digest))
}

pub(super) enum Contents {
    Live(State),
    Locked(Box<CartView>),
}

impl Contents {
    pub(super) async fn view(self, shop: &Shop<'_>) -> Result<CartView, Error> {
        match self {
            Self::Live(mut state) => state.calculate(shop, None).await,
            Self::Locked(frozen) => Ok(*frozen),
        }
    }
}

/// Read the version, selections and lines in one statement. A concurrent update must not
/// leave the caller with the previous version and the new quantities.
pub(super) async fn snapshot(condition: Condition) -> Result<Option<(Cart, Contents)>, Error> {
    let rows: Vec<CartRow> = db::table(CARTS)
        .use_write_connection()
        .left_join(
            "commerce_orders",
            Order::cart_id.eq(Cart::id) & Order::status.eq(OrderStatus::AwaitingPayment),
        )
        .left_join(
            LINES,
            col("commerce_cart_lines.cart_id").eq(col("commerce_carts.id"))
                & col("commerce_orders.cart_id").is_null(),
        )
        .select([
            "commerce_carts.*",
            "commerce_orders.snapshot",
            "commerce_cart_lines.variant_id",
            "commerce_cart_lines.quantity",
        ])
        .filter(condition)
        .get()
        .await
        .map_err(db_failed)?;
    let mut rows = rows.into_iter();
    let Some(first) = rows.next() else {
        return Ok(None);
    };
    if let Some(snapshot) = first.snapshot {
        let mut frozen = serde_json::from_str::<Quote>(&snapshot)
            .map_err(errors::internal)?
            .cart;
        frozen.locked = true;
        return Ok(Some((first.cart, Contents::Locked(Box::new(frozen)))));
    }
    let lines = first
        .line
        .into_iter()
        .chain(rows.filter_map(|row| row.line));
    let state = State::from_rows(&first.cart, lines)?;
    Ok(Some((first.cart, Contents::Live(state))))
}

struct CartRow {
    cart: Cart,
    snapshot: Option<String>,
    line: Option<(Uuid, i64)>,
}

impl FromRow for CartRow {
    fn from_row(row: &db::Row) -> laravel::Result<Self> {
        let line = match row.try_get::<Option<Uuid>>("variant_id")? {
            Some(id) => Some((id, row.try_get("quantity")?)),
            None => None,
        };
        Ok(Self {
            cart: Cart::from_row(row)?,
            snapshot: row.try_get("snapshot")?,
            line,
        })
    }
}

/// Pick the site used for management without changing the last site in storage on a read.
pub(super) fn management_site(cart: &mut Cart, settings: &CommerceSettings) -> Result<(), Error> {
    let market = settings
        .market(&cart.market)
        .ok_or_else(|| errors::not_found("market", &cart.market))?;
    if !market.sites.contains(&cart.site) {
        cart.site.clone_from(&market.sites[0]);
    }
    Ok(())
}

impl State {
    /// Writers hold the cart lock while loading its lines.
    pub(super) async fn load(cart: &Cart) -> Result<Self, Error> {
        let rows: Vec<(Uuid, i64)> = db::table(LINES)
            .use_write_connection()
            .select(["variant_id", "quantity"])
            .filter(col("cart_id").eq(cart.id))
            .get()
            .await
            .map_err(db_failed)?;
        Self::from_rows(cart, rows)
    }

    fn from_rows(cart: &Cart, rows: impl IntoIterator<Item = (Uuid, i64)>) -> Result<Self, Error> {
        let destination = if let Some(country) = &cart.country {
            let country = country.parse().map_err(errors::internal)?;
            let region = cart
                .region
                .as_deref()
                .map(str::parse)
                .transpose()
                .map_err(errors::internal)?;
            Some(Destination::new(country, region).map_err(errors::internal)?)
        } else {
            None
        };
        let lines = rows
            .into_iter()
            .map(|(id, units)| Ok((id, Quantity::new(units).map_err(errors::internal)?)))
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            currency: stored_currency(&cart.currency)?,
            destination,
            shipping_method: cart.shipping_method.clone(),
            lines,
        })
    }

    fn country(&self) -> Option<&str> {
        self.destination
            .as_ref()
            .map(|place| place.country().as_str())
    }

    fn region(&self) -> Option<&str> {
        self.destination
            .as_ref()
            .and_then(Destination::region)
            .map(Region::as_str)
    }

    pub(super) async fn create(
        &self,
        cx: &OpCx<'_>,
        shop: &Shop<'_>,
        digest: String,
    ) -> Result<Cart, Error> {
        let cart = laravel::model::create!(Cart {
            token_digest: digest,
            market: shop.market.handle.clone(),
            site: shop.site.handle().to_owned(),
            currency: self.currency.code().to_owned(),
            country: self.country().map(str::to_owned),
            region: self.region().map(str::to_owned),
            shipping_method: self.shipping_method.clone(),
            version: 1,
            updated_by_kind: cx.updated_by_kind().to_owned(),
            updated_by_id: cx.updated_by_id(),
            visitor_changed_at: cx.now,
            created_at: cx.now,
            updated_at: cx.now,
        })
        .await
        .map_err(db_failed)?;
        self.save_lines(cart.id, &BTreeMap::new()).await?;
        Ok(cart)
    }

    /// The caller holds the cart lock and has checked any base version.
    pub(super) async fn update(
        &self,
        cx: &OpCx<'_>,
        site: &str,
        cart: &mut Cart,
        before: &Self,
        visitor_changed_at: Timestamp,
    ) -> Result<(), Error> {
        let version = cart
            .version
            .checked_add(1)
            .ok_or_else(|| errors::internal("The cart version is too large."))?;
        laravel::model::update!(cart {
            site: site.to_owned(),
            currency: self.currency.code().to_owned(),
            country: self.country().map(str::to_owned),
            region: self.region().map(str::to_owned),
            shipping_method: self.shipping_method.clone(),
            version: version,
            visitor_changed_at: visitor_changed_at,
            updated_by_kind: cx.updated_by_kind().to_owned(),
            updated_by_id: cx.updated_by_id(),
            updated_at: cx.now,
        })
        .await
        .map_err(db_failed)?;
        self.save_lines(cart.id, &before.lines).await
    }

    async fn save_lines(&self, cart: Uuid, before: &BTreeMap<Uuid, Quantity>) -> Result<(), Error> {
        let removed: Vec<_> = before
            .keys()
            .filter(|id| !self.lines.contains_key(id))
            .copied()
            .collect();
        if !removed.is_empty() {
            db::table(LINES)
                .filter(col("cart_id").eq(cart) & col("variant_id").is_in(removed))
                .delete()
                .await
                .map_err(db_failed)?;
        }
        let changed: Vec<_> = self
            .lines
            .iter()
            .filter(|(id, qty)| before.get(id) != Some(*qty))
            .map(|(id, qty)| values! { cart_id: cart, variant_id: *id, quantity: qty.get() })
            .collect();
        if !changed.is_empty() {
            db::table(LINES)
                .upsert(changed, ["cart_id", "variant_id"], ["quantity"])
                .await
                .map_err(db_failed)?;
        }
        Ok(())
    }
}
