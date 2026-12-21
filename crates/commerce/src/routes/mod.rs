//! Shop routes use Laravel's session and CSRF protected web group.

use laravel::container::Registrar;
use laravel::http::{Next, Request, Response, header, middleware};

use crate::http::handlers::{cart, order_status, orders, payments};

pub(crate) fn register(app: &mut Registrar) {
    app.routing().web(|router| {
        router.post("/commerce/{site}/checkout", orders::review);
        router.post("/commerce/{site}/orders", orders::store);
        router
            .post("/commerce/{site}/orders/{order}", payments::pay)
            .middleware(laravel::http::middleware::ValidateSignature);
        // The receipt GET never stores its URL in a session. The provider has no browser session.
        router
            .without_middleware::<laravel::session::StartSession>()
            .without_middleware::<laravel::http::middleware::PreventRequestForgery>()
            .group(|router| {
                router.get("/commerce/{site}/order-status", order_status::show);
                router
                    .get("/commerce/{site}/orders/{order}", orders::show)
                    .middleware(laravel::http::middleware::ValidateSignature);
                router.post(
                    "/commerce/payments/{gateway}/webhook/{attempt}",
                    payments::webhook,
                );
            });
        router.get("/commerce/{site}/cart", cart::show);
        router.patch("/commerce/{site}/cart", cart::update);
        router.delete("/commerce/{site}/cart", cart::destroy);
        router.post("/commerce/{site}/cart/refresh", cart::refresh);
        router.post("/commerce/{site}/cart/lines", cart::store_line);
        router.patch("/commerce/{site}/cart/lines/{variant}", cart::update_line);
        router.delete("/commerce/{site}/cart/lines/{variant}", cart::destroy_line);
    });
    app.middleware().web(|web| {
        web.prepend(private_shop);
    });
}

/// Run outside the CSRF middleware so a refusal receives the same cache policy as a cart.
#[middleware]
async fn private_shop(request: Request, next: Next) -> Response {
    let status_page = request.route_is(order_status::show);
    let is_shop = status_page
        || request.route_is(cart::show)
        || request.route_is(cart::update)
        || request.route_is(cart::destroy)
        || request.route_is(cart::refresh)
        || request.route_is(cart::store_line)
        || request.route_is(cart::update_line)
        || request.route_is(cart::destroy_line)
        || request.route_is(orders::review)
        || request.route_is(orders::store)
        || request.route_is(payments::pay)
        || request.route_is(payments::webhook)
        || request.route_is(orders::show);
    let response = next.run(request).await;
    if status_page {
        response
            .with_header(header::CACHE_CONTROL, "private, no-store")
            .with_header("referrer-policy", "no-referrer")
            .with_header("x-robots-tag", "noindex, nofollow")
    } else if is_shop {
        response.with_header(header::CACHE_CONTROL, "private, no-store")
    } else {
        response
    }
}
