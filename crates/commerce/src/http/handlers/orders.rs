//! Guests confirm the server's review. A signed receipt gives status and amounts only.

use laravel::cookie::Cookie;
use laravel::prelude::*;
use laravel::str::Uuid;
use oxleaf::action::{Dispatcher, Principal};
use serde::Deserialize;
use serde_json::json;

use super::cart::{Visitor, input, request_site};
use crate::Commerce;
use crate::ops::{digest, errors};
use crate::orders::checkout::{PlaceOrder, guest_review};

use crate::orders::RECEIPT_LIFETIME;

pub(crate) async fn review(
    Params(handle): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&handle, &request).await?;
    let token = visitor.token.or_abort(404)?;
    let checkout = input(&request)?;
    let reviewed = guest_review(&visitor.site, digest(&token), checkout)
        .await
        .map_err(oxleaf::Error::into_http)?;
    Ok(Json(reviewed).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    confirmation: String,
}

pub(crate) async fn store(
    Params(handle): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&handle, &request).await?;
    let Confirmation { confirmation } = input(&request)?;
    let token = visitor.token.or_abort(403)?;
    let action = PlaceOrder::guest(handle, digest(&token), confirmation)
        .map_err(oxleaf::Error::into_http)?;
    let order = laravel::resolve::<Dispatcher>()
        .await?
        .dispatch(&Principal::extension::<Commerce>(), action)
        .await
        .map_err(oxleaf::Error::into_http)?;
    // The deadline follows the original placement. Generating another link cannot extend it.
    let link = laravel::url::signed_route(show, (order.site.as_str(), order.id))?;
    let mut result = json!({
        "number":order.number,"status":order.status,"currency":order.currency,
        "net":order.net,"tax":order.tax,"gross":order.gross,"link":link
    });
    if order.no_payment_required {
        result["no_payment_required"] = json!(true);
    }
    let response = Json(result).into_response();
    Ok(response.with_cookie(
        Cookie::new(visitor.name, token)
            .path("/commerce")
            .max_age(RECEIPT_LIFETIME),
    ))
}

pub(crate) async fn show(
    Params((site, id)): Params<(String, Uuid)>,
    request: Request,
) -> laravel::Result<Response> {
    let order = receipt(&site, id, &request).await?;
    Ok(Json(json!({
        "status":order.status,"currency":order.currency,"net":order.net,
        "tax":order.tax,"gross":order.gross,"shipping":order.shipping,
    }))
    .into_response()
    .with_header("referrer-policy", "no-referrer"))
}

/// Both signed routes use the original order's deadline, regardless of payment retries.
pub(super) async fn receipt(
    site: &str,
    id: Uuid,
    request: &Request,
) -> laravel::Result<crate::models::Order> {
    request_site(site, request).await?;
    let order = crate::orders::find(id)
        .await
        .map_err(oxleaf::Error::into_http)?;
    let deadline = order
        .created_at
        .checked_add(RECEIPT_LIFETIME)
        .map_err(|error| errors::internal(error).into_http())?;
    if order.site != site || oxleaf::clock::now() >= deadline {
        return Err(laravel::abort(403));
    }
    Ok(order)
}
