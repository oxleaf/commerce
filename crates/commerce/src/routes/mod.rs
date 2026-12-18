//! Register just the cart routes in Laravel's session and CSRF protected web group.

use laravel::container::Registrar;
use laravel::http::{Next, Request, Response, header, middleware};

use crate::http::handlers::cart;

pub(crate) fn register(app: &mut Registrar) {
    app.routing().web(|router| {
        router.get("/commerce/{site}/cart", cart::show);
        router.patch("/commerce/{site}/cart", cart::update);
        router.delete("/commerce/{site}/cart", cart::destroy);
        router.post("/commerce/{site}/cart/refresh", cart::refresh);
        router.post("/commerce/{site}/cart/lines", cart::store_line);
        router.patch("/commerce/{site}/cart/lines/{variant}", cart::update_line);
        router.delete("/commerce/{site}/cart/lines/{variant}", cart::destroy_line);
    });
    app.middleware().web(|web| {
        web.prepend(private_cart);
    });
}

/// Run outside the CSRF middleware so a refusal receives the same cache policy as a cart.
#[middleware]
async fn private_cart(request: Request, next: Next) -> Response {
    let is_cart = request.route_is(cart::show)
        || request.route_is(cart::update)
        || request.route_is(cart::destroy)
        || request.route_is(cart::refresh)
        || request.route_is(cart::store_line)
        || request.route_is(cart::update_line)
        || request.route_is(cart::destroy_line);
    let response = next.run(request).await;
    if is_cart {
        response.with_header(header::CACHE_CONTROL, "private, no-store")
    } else {
        response
    }
}
