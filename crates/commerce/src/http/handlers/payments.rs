//! The shopper can ask to start payment. Only the server-side lookup triggered by
//! a notification can establish that money changed hands.

use laravel::http::{StatusCode, header};
use laravel::prelude::*;
use laravel::str::Uuid;
use serde::Deserialize;
use serde_json::json;

use super::{cart, orders};
use crate::payments::{self, start, sync};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    gateway: Option<String>,
}

pub(crate) async fn pay(
    Params((site, id)): Params<(String, Uuid)>,
    request: Request,
) -> laravel::Result<Response> {
    orders::receipt(&site, id, &request).await?;
    let choice: Choice = cart::input(&request)?;
    let started = payments::dispatch(start::StartPayment {
        order: id,
        gateway: choice.gateway,
        guest: true,
    })
    .await
    .map_err(oxleaf::Error::into_http)?;
    // Creation is recoverable by the scheduler if the browser disconnects here.
    start::process(started.id)
        .await
        .map_err(oxleaf::Error::into_http)?;
    let attempt = payments::find(started.id)
        .await
        .map_err(oxleaf::Error::into_http)?;
    let order = crate::orders::find(id)
        .await
        .map_err(oxleaf::Error::into_http)?;
    let checkout_url = payments::checkout_url(&order, &attempt, oxleaf::clock::now())
        .await
        .map_err(oxleaf::Error::into_http)?;
    Ok(
        Json(json!({"status":attempt.status,"checkout_url":checkout_url}))
            .into_response()
            .with_header("referrer-policy", "no-referrer"),
    )
}

#[laravel::input]
struct Notification {
    id: String,
}

pub(crate) async fn webhook(
    Params((gateway, attempt)): Params<(String, Uuid)>,
    request: Request,
) -> laravel::Result<Response> {
    let form = request
        .header(header::CONTENT_TYPE)
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| {
            mime.trim()
                .eq_ignore_ascii_case("application/x-www-form-urlencoded")
        });
    if !form {
        return Err(laravel::abort(415));
    }
    let Notification { id } = request.parse()?;
    let status = if sync::notify(&gateway, attempt, &id).await.is_ok() {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    Ok(status.into_response())
}
