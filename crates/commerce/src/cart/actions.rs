//! The HTTP routes and authorized staff share the business rules. Only a guest action can
//! create or forget a cart. Both entry points lock the cart before reading its lines.

use laravel::db::{self, col};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::storage::Version;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::reads::{CartDetail, site};
use super::{CartView, Choices, Edit, Shop, State, storage};
use crate::catalog::db_failed;
use crate::events::{CartUpdated, CartsPruned};
use crate::models::Cart;
use crate::ops::{OpCx, Target, changed, errors, input::check_base};

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct VisitCart {
    pub(crate) site: String,
    pub(crate) digest: Option<String>,
    pub(crate) new_digest: String,
    pub(crate) operation: Visit,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) enum Visit {
    Edit(Edit),
    Refresh,
    Clear,
}

/// The handler alone knows the cookie that corresponds to each digest.
#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct VisitedCart {
    pub(crate) view: CartView,
    pub(crate) cookie: CookieChange,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) enum CookieChange {
    Keep,
    Start,
    Renew,
    Forget,
}

impl VisitCart {
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        let site = site(&self.site).await?;
        Shop::new(cx.settings, &site, cx.now).map(drop)
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<VisitedCart>, Error> {
        let site = site(&self.site).await?;
        let shop = Shop::new(cx.settings, &site, cx.now)?;
        let current = match self.digest {
            Some(digest) => Cart::query()
                .filter(storage::visitor(&shop.market.handle, &digest, cx.now)?)
                .lock_for_update()
                .first()
                .await
                .map_err(db_failed)?,
            None => None,
        };
        if let Some(cart) = &current {
            storage::ensure_unlocked(cart.id).await?;
        }
        let edit = match &self.operation {
            Visit::Clear => return clear(cx, &shop, current).await,
            Visit::Edit(edit) => Some(edit),
            Visit::Refresh => None,
        };
        let before = match &current {
            Some(cart) => State::load(cart).await?,
            None => State::empty(shop.market),
        };
        let mut state = before.clone();
        let view = state.calculate(&shop, edit).await?;
        let chose_currency = matches!(
            edit,
            Some(Edit::Choices(Choices {
                currency: crate::ops::input::Change::Set(Some(_)),
                ..
            }))
        );
        let (id, cookie) = match current {
            None if before == state && !chose_currency => {
                return Ok(Outcome::unchanged(VisitedCart {
                    view,
                    cookie: CookieChange::Keep,
                }));
            }
            None => (
                state.create(cx, &shop, self.new_digest).await?.id,
                CookieChange::Start,
            ),
            Some(cart) if before == state && cart.site == self.site => {
                return Ok(Outcome::unchanged(VisitedCart {
                    view,
                    cookie: CookieChange::Keep,
                }));
            }
            Some(mut cart) => {
                state
                    .update(cx, &self.site, &mut cart, &before, cx.now)
                    .await?;
                (cart.id, CookieChange::Renew)
            }
        };
        Ok(updated(cx, id, VisitedCart { view, cookie }))
    }
}

async fn clear(
    cx: &OpCx<'_>,
    shop: &Shop<'_>,
    current: Option<Cart>,
) -> Result<Outcome<VisitedCart>, Error> {
    let output = VisitedCart {
        view: State::empty(shop.market).calculate(shop, None).await?,
        cookie: CookieChange::Forget,
    };
    let Some(cart) = current else {
        return Ok(Outcome::unchanged(output));
    };
    db::table(storage::CARTS)
        .filter(col("id").eq(cart.id))
        .delete()
        .await
        .map_err(db_failed)?;
    Ok(updated(cx, cart.id, output))
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateCart {
    cart: Uuid,
    base_version: Version,
    change: Edit,
}

impl UpdateCart {
    async fn locked(&self, cx: &OpCx<'_>) -> Result<Cart, Error> {
        let mut cart = Cart::query()
            .filter(storage::active(cx.settings, cx.now)?)
            .filter(Cart::id.eq(self.cart))
            .lock_for_update()
            .first()
            .await
            .map_err(db_failed)?
            .ok_or_else(|| errors::not_found("cart", self.cart))?;
        storage::ensure_unlocked(cart.id).await?;
        check_base("cart", self.base_version, &cart)?;
        storage::management_site(&mut cart, cx.settings)?;
        Ok(cart)
    }

    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        self.locked(cx).await.map(drop)
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<CartDetail>, Error> {
        let mut cart = self.locked(cx).await?;
        let site = site(&cart.site).await?;
        let shop = Shop::new(cx.settings, &site, cx.now)?;
        let before = State::load(&cart).await?;
        let mut state = before.clone();
        let view = state.calculate(&shop, Some(&self.change)).await?;
        let modified = state != before;
        if modified {
            let last_visit = cart.visitor_changed_at;
            state
                .update(cx, site.handle(), &mut cart, &before, last_visit)
                .await?;
        }
        let output = CartDetail {
            summary: cart.try_into()?,
            cart: view,
        };
        Ok(if modified {
            updated(cx, self.cart, output)
        } else {
            Outcome::unchanged(output)
        })
    }
}

/// Audit the opaque record id only. The cart credential never enters either payload.
fn updated<T>(cx: &OpCx<'_>, id: Uuid, output: T) -> Outcome<T> {
    changed(
        output,
        Target::Cart,
        Some(id),
        id.to_string(),
        json!({}),
        CartUpdated {
            meta: cx.event_meta(),
            cart: id,
        },
    )
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PruneCarts {}

impl PruneCarts {
    pub(crate) fn validate(&self, _cx: &OpCx<'_>) -> std::future::Ready<Result<(), Error>> {
        let Self {} = self;
        std::future::ready(Ok(()))
    }

    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<u64>, Error> {
        let cutoff = storage::expired_by(cx.now)?;
        // A placement may commit while a PostgreSQL prune waits for the cart lock.
        // Rechecking in a new statement sees that order even if the visitor time stayed put.
        let candidates = Cart::query()
            .filter(Cart::visitor_changed_at.le(cutoff))
            .order_by(Cart::id.asc())
            .lock_for_update()
            .pluck(Cart::id)
            .await
            .map_err(db_failed)?;
        let mut count = 0;
        // Bound the number of SQL parameters even after a long gap between cleanups.
        for ids in candidates.chunks(500) {
            count += db::table(storage::CARTS)
                .filter(
                    Cart::id.is_in(ids) & Cart::visitor_changed_at.le(cutoff) & !storage::pending(),
                )
                .delete()
                .await
                .map_err(db_failed)?;
        }
        if count == 0 {
            return Ok(Outcome::unchanged(0));
        }
        Ok(changed(
            count,
            Target::Cart,
            None,
            "Expired carts",
            json!({"deleted":count}),
            CartsPruned {
                meta: cx.event_meta(),
                count,
            },
        ))
    }
}
