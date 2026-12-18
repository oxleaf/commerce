//! A visitor reads by market and cookie. Staff can inspect active carts by id, with no credential.

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::query::Page;
use oxleaf::site::{Site, SiteRegistry};
use oxleaf::storage::Version;
use serde::{Deserialize, Serialize};

use super::{CartView, Shop, State, storage};
use crate::catalog::db_failed;
use crate::markets::CommerceSettings;
use crate::models::Cart;
use crate::ops::errors;
use crate::ops::input::{Paging, WireTime, stored_version};

pub(crate) async fn visitor(
    settings: &CommerceSettings,
    site: &Site,
    digest: Option<&str>,
    now: Timestamp,
) -> Result<CartView, Error> {
    let shop = Shop::new(settings, site, now)?;
    let mut state = match digest {
        Some(digest) => storage::snapshot(storage::visitor(&shop, digest)?)
            .await?
            .map_or_else(|| State::empty(shop.market), |(_, state)| state),
        None => State::empty(shop.market),
    };
    state.calculate(&shop, None).await
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CartList {
    market: Option<String>,
    page: Option<u32>,
    per_page: Option<u32>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct CartSummary {
    id: Uuid,
    market: String,
    site: String,
    currency: String,
    version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    updated_at: Timestamp,
}

impl TryFrom<Cart> for CartSummary {
    type Error = Error;

    fn try_from(cart: Cart) -> Result<Self, Error> {
        Ok(Self {
            id: cart.id,
            market: cart.market,
            site: cart.site,
            currency: cart.currency,
            version: stored_version(cart.version)?,
            updated_at: cart.updated_at,
        })
    }
}

impl CartList {
    pub(crate) async fn run(
        self,
        settings: &CommerceSettings,
        now: Timestamp,
    ) -> Result<Page<CartSummary>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let matching = || {
            let query = Cart::query()
                .use_write_connection()
                .filter(storage::active(settings, now)?);
            Ok::<_, Error>(match self.market.as_deref() {
                Some(market) => query.filter(Cart::market.eq(market)),
                None => query,
            })
        };
        let total = matching()?.count().await.map_err(db_failed)?;
        let carts: Vec<Cart> = matching()?
            .order_by(Cart::updated_at.desc())
            .order_by(Cart::id.desc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        let items = carts
            .into_iter()
            .map(|mut cart| {
                storage::management_site(&mut cart, settings)?;
                CartSummary::try_from(cart)
            })
            .collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CartGet {
    cart: Uuid,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct CartDetail {
    #[serde(flatten)]
    pub(super) summary: CartSummary,
    pub(super) cart: CartView,
}

impl CartGet {
    pub(crate) async fn run(
        self,
        settings: &CommerceSettings,
        now: Timestamp,
    ) -> Result<CartDetail, Error> {
        let (mut cart, mut state) =
            storage::snapshot(storage::active(settings, now)? & Cart::id.eq(self.cart))
                .await?
                .ok_or_else(|| errors::not_found("cart", self.cart))?;
        storage::management_site(&mut cart, settings)?;
        let site = site(&cart.site).await?;
        let shop = Shop::new(settings, &site, now)?;
        let view = state.calculate(&shop, None).await?;
        Ok(CartDetail {
            summary: cart.try_into()?,
            cart: view,
        })
    }
}

pub(super) async fn site(handle: &str) -> Result<Site, Error> {
    laravel::resolve::<SiteRegistry>()
        .await
        .map_err(errors::internal)?
        .site(handle)
        .cloned()
        .ok_or_else(|| errors::not_found("site", handle))
}
