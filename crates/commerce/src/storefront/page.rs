//! [`ProductData`]: the page data of a purchasable leaf.

use std::collections::BTreeMap;

use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::delivery::{BoxFuture, LeafProps, PropsContext, PropsExtension};
use oxleaf::id::LeafId;
use oxleaf::site::Site;
use oxleaf_money::Currency;
use serde::Serialize;
use serde_json::{Map, Value};

use super::quote::{Prices, quote};
use crate::catalog::options_of;
use crate::catalog::reads::option_values_of;
use crate::ops::errors;

/// The props extension of the pages of a purchasable content type: adds `data.commerce` with the
/// currencies of the site's market, the leaf's options and its active variants, each with whether
/// it is sellable on the site and its price of one unit in every currency, for a visitor who is
/// not signed in. A site in no market gets `commerce: null`.
///
/// ```ignore
/// ox.renderer(renderer).extend("shirt", oxleaf_commerce::storefront::ProductData);
/// ```
///
/// The data depends on the site and the leaf only, never on the visitor, and names no price list,
/// rate or reason. A price that cannot be given is `null`.
#[derive(Clone, Copy, Debug, Default)]
pub struct ProductData;

impl PropsExtension for ProductData {
    fn extend<'a>(
        &'a self,
        cx: &'a PropsContext<'a>,
        props: &'a LeafProps,
    ) -> BoxFuture<'a, Result<Map<String, Value>, Error>> {
        Box::pin(async move {
            let page = product_page(cx.site(), props.leaf.id).await?;
            let mut data = Map::new();
            data.insert(
                "commerce".to_owned(),
                serde_json::to_value(page).map_err(errors::internal)?,
            );
            Ok(data)
        })
    }
}

/// `data.commerce` of the page of `leaf` on `site`.
#[derive(Serialize)]
struct ProductPage {
    currencies: Vec<PageCurrency>,
    default_currency: Currency,
    options: Vec<PageOption>,
    variants: Vec<PageVariant>,
}

#[derive(Serialize)]
struct PageCurrency {
    code: Currency,
    exponent: u8,
}

#[derive(Serialize)]
struct PageOption {
    handle: String,
    label: String,
    values: Vec<PageValue>,
}

#[derive(Serialize)]
struct PageValue {
    handle: String,
    label: String,
}

#[derive(Serialize)]
struct PageVariant {
    id: Uuid,
    sku: String,
    option_values: BTreeMap<String, String>,
    sellable: bool,
    in_stock: bool,
    prices: Prices,
}

/// The page data of `leaf` on `site`; `None` for a site in no market.
async fn product_page(site: &Site, leaf: LeafId) -> Result<Option<ProductPage>, Error> {
    let settings = crate::reads::settings().await?;
    let Some(quote) = quote(
        &settings,
        site.handle(),
        &[leaf.as_uuid()],
        oxleaf::clock::now(),
    )
    .await?
    else {
        return Ok(None);
    };
    let options = options_of(leaf.as_uuid()).await?;
    let ids: Vec<Uuid> = quote
        .variants
        .iter()
        .map(|quoted| quoted.variant.id)
        .collect();
    let mut values = option_values_of(&ids).await?;
    Ok(Some(ProductPage {
        currencies: quote
            .market
            .currencies
            .iter()
            .map(|&code| PageCurrency {
                code,
                exponent: code.exponent(),
            })
            .collect(),
        default_currency: quote.market.default_currency,
        options: options
            .into_iter()
            .map(|loaded| PageOption {
                handle: loaded.option.handle,
                label: loaded.option.label,
                values: loaded
                    .values
                    .into_iter()
                    .map(|value| PageValue {
                        handle: value.handle,
                        label: value.label,
                    })
                    .collect(),
            })
            .collect(),
        variants: quote
            .variants
            .into_iter()
            .map(|quoted| PageVariant {
                option_values: values.remove(&quoted.variant.id).unwrap_or_default(),
                id: quoted.variant.id,
                sku: quoted.variant.sku,
                sellable: quoted.sellable,
                in_stock: quoted.variant.stock.is_none_or(|units| units > 0),
                prices: quoted.prices,
            })
            .collect(),
    }))
}
