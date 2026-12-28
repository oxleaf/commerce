//! A checkout is priced on its site. Only a confirmed review becomes an order.
//! All later reads use the immutable purchase, regardless of catalogue changes.

pub(crate) mod checkout;
pub(crate) mod email_index;
pub(crate) mod input;
pub(crate) mod lifecycle;
pub(crate) mod messages;
pub(crate) mod number;
pub(crate) mod reads;
pub(crate) mod vies;

use laravel::str::Uuid;
use oxleaf::action::ReadCx;
use oxleaf::site::SiteRegistry;
use oxleaf::{Error, ErrorKind};

use crate::access::{Guarded, require_for_carts};
use crate::capabilities::{CARTS_MANAGE, ORDERS_MANAGE, ORDERS_VIEW};
use crate::catalog::db_failed;
use crate::models::Order;
use crate::ops::errors;

/// Receipt access always expires relative to the original placement.
pub(crate) const RECEIPT_LIFETIME: std::time::Duration = std::time::Duration::from_hours(30 * 24);

/// Placing someone else's cart requires access to the cart as well as the destination site.
pub(crate) async fn staff_checkout(
    cx: &impl Guarded,
    sites: &SiteRegistry,
    site: &str,
) -> Result<(), Error> {
    require_for_carts(cx, sites, CARTS_MANAGE).await?;
    cx.access()
        .capability(cx.principal(), ORDERS_MANAGE.into(), Some(site))
        .await
}

pub(crate) async fn find(id: Uuid) -> Result<Order, Error> {
    Order::query()
        .use_write_connection()
        .filter(Order::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("order", id))
}

pub(crate) async fn manage(cx: &impl Guarded, id: Uuid) -> Result<(), Error> {
    let order = find(id).await?;
    cx.access()
        .capability(cx.principal(), ORDERS_MANAGE.into(), Some(&order.site))
        .await
}

pub(crate) async fn visible_sites(
    cx: &ReadCx<'_>,
    filter: Option<&str>,
) -> Result<Vec<String>, Error> {
    let mut visible = Vec::new();
    let mut denial = None;
    for site in cx
        .sites()
        .sites()
        .filter(|site| filter.is_none_or(|handle| site.handle() == handle))
    {
        match cx
            .access()
            .capability(cx.principal(), ORDERS_VIEW.into(), Some(site.handle()))
            .await
        {
            Ok(()) => visible.push(site.handle().to_owned()),
            Err(error) if error.kind == ErrorKind::PermissionDenied => {
                denial.get_or_insert(error);
            }
            Err(error) => return Err(error),
        }
    }
    if visible.is_empty() {
        return Err(denial.unwrap_or_else(|| errors::not_found("site", filter.unwrap_or_default())));
    }
    Ok(visible)
}
