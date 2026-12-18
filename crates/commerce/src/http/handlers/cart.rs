//! Shop routes identify a cart only by its encrypted cookie and the site's configured market.

use laravel::cookie::Cookie;
use laravel::http::header;
use laravel::prelude::*;
use laravel::str::Uuid;
use oxleaf::action::{Dispatcher, Principal};
use oxleaf::site::{HostResolution, Site, SiteRegistry};
use oxleaf_commerce_pricing::{Quantity, VariantId};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::Commerce;
use crate::cart::actions::{CookieChange, Visit, VisitCart};
use crate::cart::{Choices, Edit, reads};
use crate::ops::errors;
use crate::prices::lines::LineInput;
use crate::reads::settings;

const PATH: &str = "/commerce";

pub(crate) async fn show(
    Params(site): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&site, &request).await?;
    let settings = settings().await.map_err(oxleaf::Error::into_http)?;
    let digest = visitor.token.as_deref().map(digest);
    let view = reads::visitor(
        &settings,
        &visitor.site,
        digest.as_deref(),
        oxleaf::clock::now(),
    )
    .await
    .map_err(oxleaf::Error::into_http)?;
    Ok(Json(view).into_response())
}

pub(crate) async fn store_line(
    Params(site): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&site, &request).await?;
    visitor
        .visit(Visit::Edit(Edit::Add(input::<LineInput>(&request)?)))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetQuantity {
    quantity: Quantity,
}

pub(crate) async fn update_line(
    Params((site, id)): Params<(String, Uuid)>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&site, &request).await?;
    let SetQuantity { quantity } = input(&request)?;
    visitor
        .visit(Visit::Edit(Edit::Set {
            variant: VariantId(id),
            quantity,
        }))
        .await
}

pub(crate) async fn destroy_line(
    Params((site, id)): Params<(String, Uuid)>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&site, &request).await?;
    no_input(&request)?;
    visitor
        .visit(Visit::Edit(Edit::Remove {
            variant: VariantId(id),
        }))
        .await
}

pub(crate) async fn update(
    Params(site): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&site, &request).await?;
    visitor
        .visit(Visit::Edit(Edit::Choices(input::<Choices>(&request)?)))
        .await
}

pub(crate) async fn destroy(
    Params(site): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&site, &request).await?;
    no_input(&request)?;
    visitor.visit(Visit::Clear).await
}

pub(crate) async fn refresh(
    Params(site): Params<String>,
    request: Request,
) -> laravel::Result<Response> {
    let visitor = Visitor::identify(&site, &request).await?;
    no_input(&request)?;
    visitor.visit(Visit::Refresh).await
}

fn no_input(request: &Request) -> laravel::Result<()> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Empty {}

    if matches!(request.content(), Some(body) if body.is_empty()) {
        return Ok(());
    }
    input::<Empty>(request).map(drop)
}

/// The same strict JSON types as commerce's actions. Laravel's form decoder accepts numeric
/// strings and ignores extra fields, but a shop must reject both here.
fn input<T: serde::de::DeserializeOwned>(request: &Request) -> laravel::Result<T> {
    let json = request
        .header(header::CONTENT_TYPE)
        .and_then(|value| value.split(';').next())
        .is_some_and(|mime| mime.trim().eq_ignore_ascii_case("application/json"));
    let bytes = request
        .content()
        .filter(|body| json && body.trim_ascii_start().starts_with(b"{"))
        .ok_or_else(|| errors::invalid_input("", "type", "Expected a JSON object.").into_http())?;
    serde_json::from_slice(bytes)
        .map_err(|error| errors::invalid_input("", "type", error.to_string()).into_http())
}

struct Visitor {
    site: Site,
    name: String,
    token: Option<String>,
}

impl Visitor {
    /// Resolve the site's own prefix on the request authority. The commerce path itself
    /// does not include that prefix, as a market can span multiple languages on one host.
    async fn identify(handle: &str, request: &Request) -> laravel::Result<Self> {
        let sites = laravel::resolve::<SiteRegistry>().await?;
        let site = sites.site(handle).or_abort(404)?;
        let origin = request.origin();
        let authority = origin
            .split_once("://")
            .map(|(_, authority)| authority)
            .or_abort(404)?;
        let HostResolution::Known(found) = sites.resolve(authority, &site.url_path("/")) else {
            return Err(laravel::abort(404));
        };
        let site = found
            .site
            .filter(|context| context.site.handle() == handle)
            .or_abort(404)?
            .site;
        let settings = settings().await.map_err(oxleaf::Error::into_http)?;
        let market = settings.market_of_site(handle).or_abort(404)?;
        let name = format!("commerce_cart_{}", market.handle);
        let token = request.cookie(&name);
        Ok(Self { site, name, token })
    }
}

fn digest(token: &str) -> String {
    use std::fmt::Write as _;

    Sha256::digest(token.as_bytes())
        .iter()
        .fold(String::with_capacity(64), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

impl Visitor {
    async fn visit(self, operation: Visit) -> laravel::Result<Response> {
        let fresh = laravel::str::random(48);
        let action = VisitCart {
            site: self.site.handle().to_owned(),
            digest: self.token.as_deref().map(digest),
            new_digest: digest(&fresh),
            operation,
        };
        let dispatcher = laravel::resolve::<Dispatcher>().await?;
        let result = dispatcher
            .dispatch(&Principal::extension::<Commerce>(), action)
            .await
            .map_err(oxleaf::Error::into_http)?;
        let response = Json(result.view).into_response();
        let token = match result.cookie {
            CookieChange::Keep => return Ok(response),
            CookieChange::Forget => {
                return Ok(response.without_cookie(Cookie::new(self.name, "").path(PATH)));
            }
            CookieChange::Start => fresh,
            CookieChange::Renew => self
                .token
                .ok_or_else(|| laravel::Error::msg("Missing active cart cookie."))?,
        };
        Ok(response.with_cookie(Cookie::new(self.name, token).path(PATH).max_age(30.days())))
    }
}
