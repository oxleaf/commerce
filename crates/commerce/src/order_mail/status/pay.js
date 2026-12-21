const form = document.getElementById("payment");
const button = document.getElementById("pay");
const error = document.getElementById("payment-error");
const unavailable = document.getElementById("gateway-error");

// A fresh GET can offer other gateways after a failed attempt. Carry only the
// message through the refresh, without putting payment details in the URL.
if (location.hash === "#gateway-unavailable") {
    history.replaceState(null, "", location.pathname + location.search);
    unavailable.hidden = false;
    unavailable.focus();
}

form.addEventListener("submit", async event => {
    event.preventDefault();
    if (button.disabled) return;

    const choice = form.elements.namedItem("gateway");
    const gateway = choice?.value;
    if (choice) choice.disabled = true;
    button.disabled = true;
    button.textContent = button.dataset.busy;
    const options = {
        mode: "same-origin",
        credentials: "same-origin",
        referrerPolicy: "no-referrer",
        redirect: "error",
        cache: "no-store",
        headers: { Accept: "application/json" },
    };

    try {
        // This GET only establishes the Laravel session. A site that left a market
        // can return 404 for the cart while still accepting payment for an order.
        await fetch(form.dataset.cartUrl, options);
        const token = document.cookie.match(/(?:^|;\s*)XSRF-TOKEN=([^;]+)/);
        const headers = { ...options.headers, "Content-Type": "application/json" };
        // Origin-only applications intentionally issue no CSRF cookie. The middleware
        // checks the browser's origin on the same protected endpoint in both modes.
        if (token) headers["X-XSRF-TOKEN"] = decodeURIComponent(token[1]);

        const result = await fetch(form.action, {
            ...options,
            method: "POST",
            headers,
            body: JSON.stringify(gateway ? { gateway } : {}),
        });
        const response = await result.json();
        if (response.error?.reason === "payment_unavailable" ||
            (result.ok && ["failed", "expired", "canceled"].includes(response.status))) {
            history.replaceState(null, "", "#gateway-unavailable");
            location.reload();
            return;
        }
        if (!result.ok) throw new Error();

        const { checkout_url } = response;
        if (!checkout_url) {
            location.reload();
            return;
        }
        const checkout = new URL(checkout_url);
        if (checkout.protocol !== "https:" || checkout.username || checkout.password) throw new Error();
        location.assign(checkout.href);
    } catch {
        form.hidden = true;
        error.hidden = false;
        error.querySelector("a").focus();
    }
});
window.addEventListener("pageshow", event => {
    if (event.persisted) location.reload();
});
form.hidden = false;
