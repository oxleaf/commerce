//! A private, read-only view for the email recipient. Start payment through the signed
//! receipt on the original site, under the same CSRF check as the rest of the shop.

use laravel::prelude::*;
use oxleaf::ErrorKind;

use super::{cart::request_site, orders};
use crate::order_mail::{self, OrderView, PaymentAction, StatusPage};

#[laravel::query]
pub(crate) struct Link {
    access: Option<String>,
}

pub(crate) async fn show(
    Params(handle): Params<String>,
    Query(link): Query<Link>,
    request: Request,
) -> laravel::Result<Response> {
    let site = request_site(&handle, &request).await?;
    let now = oxleaf::clock::now();
    let order = order_mail::from_access(&handle, &link.access.or_abort(403)?, now)
        .await
        .map_err(|error| {
            if error.kind == ErrorKind::NotFound {
                laravel::abort(403)
            } else {
                error.into_http()
            }
        })?;
    let settings = crate::reads::settings()
        .await
        .map_err(oxleaf::Error::into_http)?;
    let (action, gateways) = order_mail::payment_action(&order, &settings, now)
        .await
        .map_err(oxleaf::Error::into_http)?;
    let (payment_url, cart_url) = if action == PaymentAction::Pay {
        (
            laravel::url::signed_route(orders::show, (site.handle(), order.id))?,
            format!("/commerce/{handle}/cart"),
        )
    } else {
        (String::new(), String::new())
    };
    let page = StatusPage {
        order: OrderView::from_order(&order, site.name()).map_err(oxleaf::Error::into_http)?,
        action,
        payment_url,
        cart_url,
        gateways,
        nonce: laravel::str::random(32),
    };
    let policy = format!(
        "default-src 'none'; script-src 'nonce-{0}'; style-src 'nonce-{0}'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'",
        page.nonce
    );
    Ok(settings
        .render_status(&handle, &page)
        .into_response()
        .with_header("content-type", "text/html; charset=utf-8")
        .with_header("content-security-policy", policy)
        .with_header("x-content-type-options", "nosniff"))
}
