//! The read `commerce_shipping_quote`: prices each line for an anonymous customer through
//! [`price_lines`], sums the goods total and the weight, loads the market's methods, and lets
//! [`oxleaf_commerce_pricing::quote_shipping`] say what each method costs or why it does not
//! apply.

use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf_commerce_pricing::{
    Country, Destination, MarketHandle, ShipmentWeight, ShippingOption, ShippingQuoteInput,
    quote_shipping,
};
use oxleaf_money::Currency;
use serde::{Deserialize, Serialize};

use super::loader::load_snapshots;
use crate::access::ListScope;
use crate::markets::CommerceSettings;
use crate::messages::SHIPPING_COUNTRY_NOT_IN_MARKET;
use crate::ops::errors::{self, problem};
use crate::prices::lines::{LineInput, PricedLine, price_lines};
use crate::prices::resolve::configured_market;

/// The input of `commerce_shipping_quote`: the shipping of `lines` in `currency` to
/// `destination`, for a market given as the market itself or as one of its sites.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ShippingQuote {
    /// A site handle; the quote is for the market the site is in, and names each method in the
    /// site's locale. Give a site or a market.
    pub(crate) site: Option<String>,
    /// A market handle; a quote for a market names each method by its first name stored.
    pub(crate) market: Option<String>,
    /// Where the goods go: a country of the market. A region is ignored.
    pub(crate) destination: Destination,
    /// The variants shipped; each line's amount is its unit price times its quantity.
    pub(crate) lines: Vec<LineInput>,
    pub(crate) currency: Currency,
}

/// The options of a quote: one for each method of the market, by position, then handle.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct ShippingQuoteView {
    pub(crate) items: Vec<ShippingOption>,
}

impl ShippingQuote {
    /// The options of every method of the market for the shipment of the lines, named for
    /// `locale` (the site's, `None` for a market). Each line is priced as `commerce_price_resolve`
    /// prices it for an anonymous customer at `now`. The goods total is the sum of the lines'
    /// amounts; the weight is the sum of each variant's weight times its quantity, unknown when a
    /// variant has no weight.
    ///
    /// # Errors
    ///
    /// - `InvalidInput` when neither or both of `site` and `market` are given, or at
    ///   `/lines/<index>/quantity` when an amount or the weight leaves the range of `i64`.
    /// - `NotFound` for a market, a site in no market or a variant that does not exist; `NotFound`
    ///   with the resource `price` when no list gives a line a price.
    /// - `ValidationFailed` at `destination.country` with `commerce.shipping.countryNotInMarket`
    ///   when the market does not deliver to the destination's country; a market without
    ///   countries delivers to none.
    /// - `Internal` when a derived price cannot be calculated from a list's stored data, or the
    ///   database fails.
    pub(crate) async fn run(
        self,
        settings: &CommerceSettings,
        scope: &ListScope,
        locale: Option<&str>,
        now: Timestamp,
    ) -> Result<ShippingQuoteView, Error> {
        let market = configured_market(settings, self.site.as_deref(), self.market.as_deref())?;
        let country = self.destination.country();
        if !market.countries.contains(&country) {
            return Err(errors::validation_failed(vec![problem(
                "destination.country",
                SHIPPING_COUNTRY_NOT_IN_MARKET,
            )]));
        }
        let lines = price_lines(settings, market, self.currency, &self.lines, now, scope).await?;
        let items = options(&market.handle, self.currency, country, locale, &lines).await?;
        Ok(ShippingQuoteView { items })
    }
}

/// Quote the already priced lines so a cart and its shipping always use the same amounts.
pub(crate) async fn options(
    market: &str,
    currency: Currency,
    country: Country,
    locale: Option<&str>,
    lines: &[PricedLine],
) -> Result<Vec<ShippingOption>, Error> {
    let (goods_total, weight) = totals(lines)?;
    let input = ShippingQuoteInput {
        market: MarketHandle::new(market),
        currency,
        country,
        goods_total,
        weight,
    };
    let methods = load_snapshots(market, locale).await?;
    Ok(quote_shipping(&input, &methods))
}

/// The goods total of `lines` and their weight: unknown when a line's variant has no weight.
///
/// # Errors
///
/// `InvalidInput` at the quantity of the first line where the total or the weight leaves the range
/// of `i64`.
fn totals(lines: &[PricedLine]) -> Result<(i64, ShipmentWeight), Error> {
    let mut goods_total: i64 = 0;
    let mut weight = Some(0_i64);
    for (index, line) in lines.iter().enumerate() {
        let too_large = || {
            errors::invalid_input(
                &format!("/lines/{index}/quantity"),
                "range",
                "An amount is too large.",
            )
        };
        goods_total = goods_total.checked_add(line.amount).ok_or_else(too_large)?;
        weight = match (weight, line.weight_g) {
            (Some(sum), Some(weight_g)) => Some(
                i64::from(weight_g)
                    .checked_mul(line.quantity.get())
                    .and_then(|line_weight| sum.checked_add(line_weight))
                    .ok_or_else(too_large)?,
            ),
            _ => None,
        };
    }
    Ok((
        goods_total,
        weight.map_or(ShipmentWeight::Unknown, ShipmentWeight::Known),
    ))
}
