//! The offer a customer can actually accept. A checkout requires every line, the chosen
//! method and a complete tax calculation. An estimate can never stand in for a selection.

use laravel::db::Condition;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::site::Site;
use oxleaf_commerce_pricing::{
    Derivation, Destination, Quantity, ShippingOption, TaxResult, VariantId,
};
use serde::{Deserialize, Serialize};

use super::storage::{self, Contents};
use super::{CartView, Shop, State, refused};
use crate::markets::CommerceSettings;
use crate::messages::CART_CURRENCY;
use crate::models::{Cart, Variant};
use crate::ops::errors;
use crate::prices::lines::PricedLine;

/// A server-side snapshot. Only the cart projection is suitable for the storefront.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct Quote {
    pub(crate) locale: String,
    pub(crate) cart: CartView,
    pub(crate) lines: Vec<FrozenLine>,
    pub(crate) taxes: TaxResult,
    pub(crate) shipping_method: ShippingOption,
}

/// A line preserves the published title, SKU and exchange rate at placement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub(crate) struct FrozenLine {
    pub(crate) variant: VariantId,
    /// Only needed to read the live title while pricing the order.
    #[serde(skip)]
    pub(crate) leaf_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) title: Option<String>,
    pub(crate) sku: String,
    pub(crate) quantity: Quantity,
    pub(crate) unit_price: i64,
    pub(crate) amount: i64,
    pub(crate) prices_include_tax: bool,
    pub(crate) tax_category: String,
    pub(crate) derivation: Option<Derivation>,
}

impl FrozenLine {
    pub(super) fn new(
        line: &PricedLine,
        variant: &Variant,
        derivation: Option<Derivation>,
    ) -> Self {
        Self {
            variant: line.variant,
            leaf_id: variant.leaf_id,
            title: None,
            sku: variant.sku.clone(),
            quantity: line.quantity,
            unit_price: line.amount / line.quantity.get(),
            amount: line.amount,
            prices_include_tax: line.includes_tax,
            tax_category: line.tax_category.clone(),
            derivation,
        }
    }
}

/// A review must bind its confirmation to the exact cart version and lines that were
/// priced. Read both in one statement, without taking a lock across the external VAT check.
pub(crate) async fn review_quote(
    settings: &CommerceSettings,
    site: &Site,
    condition: Condition,
    destination: Destination,
    method: &str,
    now: Timestamp,
) -> Result<(Cart, Quote), Error> {
    let shop = Shop::new(settings, site, now)?;
    let (cart, contents) =
        storage::snapshot(condition & Cart::market.eq(shop.market.handle.as_str()))
            .await?
            .ok_or_else(|| errors::not_found("cart", "current"))?;
    let Contents::Live(state) = contents else {
        return Err(storage::locked());
    };
    let offer = quote_state(&shop, state, destination, method).await?;
    Ok((cart, offer))
}

/// Reprice all items on the actual order site. The placement action locks the cart first.
/// VAT remains due while any potential intra-Community supply awaits manual assessment.
pub(crate) async fn quote(
    settings: &CommerceSettings,
    site: &Site,
    cart: &Cart,
    destination: Destination,
    method: &str,
    now: Timestamp,
) -> Result<Quote, Error> {
    let shop = Shop::new(settings, site, now)?;
    if shop.market.handle != cart.market {
        return Err(errors::not_found("cart", cart.id));
    }
    storage::ensure_unlocked(cart.id).await?;
    let state = State::load(cart).await?;
    quote_state(&shop, state, destination, method).await
}

async fn quote_state(
    shop: &Shop<'_>,
    mut state: State,
    destination: Destination,
    method: &str,
) -> Result<Quote, Error> {
    if state.lines.is_empty() {
        return Err(refused("lines", "validation.required"));
    }
    if !shop.market.currencies.contains(&state.currency) {
        return Err(refused("currency", CART_CURRENCY));
    }
    state.destination = Some(destination.clone());
    state.shipping_method = Some(method.to_owned());
    let mut lines = Vec::with_capacity(state.lines.len());
    let priced = state.checkout_lines(shop, &mut lines).await?;
    let (cart, shipping_method, taxes) = state.reviewed(shop, destination, &priced).await?;
    Ok(Quote {
        locale: shop.site.locale().to_owned(),
        cart,
        lines,
        taxes,
        shipping_method,
    })
}
