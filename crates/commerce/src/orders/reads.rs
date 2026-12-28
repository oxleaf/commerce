//! Management reads apply site permissions before pagination and expose contact details
//! only on a single authorized order.

use laravel::db;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::ReadCx;
use oxleaf::query::Page;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{ShippingOption, TaxResult};
use serde::{Deserialize, Serialize};

use super::input::{Address, CheckoutInput};
use crate::capabilities::ORDERS_VIEW;
use crate::cart::checkout::{FrozenLine, Quote};
use crate::catalog::db_failed;
use crate::models::{Order, OrderStatus};
use crate::ops::errors;
use crate::ops::input::{Paging, WireTime, stored_version};

/// No personal details or checkout confirmations in summaries, event payloads or lists.
#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct OrderSummary {
    pub(crate) id: Uuid,
    pub(crate) number: String,
    pub(crate) site: String,
    market: String,
    locale: String,
    pub(crate) status: OrderStatus,
    pub(crate) currency: String,
    pub(crate) net: i64,
    pub(crate) tax: i64,
    pub(crate) gross: i64,
    oversold: bool,
    pub(crate) no_payment_required: bool,
    gateway: Option<String>,
    payment_id: Option<Uuid>,
    vat_status: String,
    vat_unverified: bool,
    vat_review: Option<String>,
    vat_reviewed_by: Option<Reviewer>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    vat_reviewed_at: Option<Timestamp>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(serialize_with = "crate::ops::time::serialize_option")]
    vat_checked_at: Option<Timestamp>,
    version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    updated_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    expires_at: Timestamp,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
struct Reviewer {
    kind: String,
    id: Option<Uuid>,
}

pub(crate) fn summary(order: &Order) -> Result<OrderSummary, Error> {
    Ok(OrderSummary {
        id: order.id,
        number: order.number.clone(),
        site: order.site.clone(),
        market: order.market.clone(),
        locale: order.locale.clone(),
        status: order.status,
        currency: order.currency.clone(),
        net: order.net,
        tax: order.tax,
        gross: order.gross,
        oversold: order.oversold,
        no_payment_required: order.no_payment_required,
        gateway: order.gateway.clone(),
        payment_id: order.payment_id,
        vat_status: order.vat_status.clone(),
        vat_unverified: order.vat_status == "unverified",
        vat_review: order.vat_review.clone(),
        vat_reviewed_by: order.vat_reviewed_by_kind.as_ref().map(|kind| Reviewer {
            kind: kind.clone(),
            id: order.vat_reviewed_by_id,
        }),
        vat_reviewed_at: order.vat_reviewed_at,
        vat_checked_at: order.vat_checked_at,
        version: stored_version(order.version)?,
        created_at: order.created_at,
        updated_at: order.updated_at,
        expires_at: order.expires_at,
    })
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrderList {
    pub(crate) site: Option<String>,
    pub(crate) status: Option<OrderStatus>,
    pub(crate) vat_review: Option<String>,
    /// Prefix of the public order number.
    pub(crate) q: Option<String>,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl OrderList {
    pub(crate) async fn run(self, cx: &ReadCx<'_>) -> Result<Page<OrderSummary>, Error> {
        let sites = super::visible_sites(cx, self.site.as_deref()).await?;
        let page = self.page(&sites, None, None).await?;
        Ok(Page {
            items: page.items.iter().map(summary).collect::<Result<_, _>>()?,
            total: page.total,
            page: page.page,
            per_page: page.per_page,
        })
    }

    pub(crate) async fn page(
        &self,
        sites: &[String],
        market: Option<&str>,
        email_indexes: Option<&[String]>,
    ) -> Result<Page<Order>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let matching = || self.matching(sites, market, email_indexes);
        let total = matching().count().await.map_err(db_failed)?;
        let orders: Vec<Order> = matching()
            .order_by(Order::created_at.desc())
            .order_by(Order::id.desc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        Ok(paging.page(orders, total))
    }

    fn matching(
        &self,
        sites: &[String],
        market: Option<&str>,
        email_indexes: Option<&[String]>,
    ) -> db::Builder<Order> {
        let mut query = Order::query()
            .use_write_connection()
            .filter(Order::site.is_in(sites));
        if let Some(market) = market {
            query = query.filter(Order::market.eq(market));
        }
        if let Some(indexes) = email_indexes {
            query = query.filter(Order::email_index.is_in(indexes));
        }
        if let Some(status) = self.status {
            query = query.filter(Order::status.eq(status));
        }
        if let Some(review) = &self.vat_review {
            query = query.filter(Order::vat_review.eq(review.as_str()));
            if review == "pending" {
                query = query.filter(
                    !(Order::status.eq(OrderStatus::Cancelled)
                        | Order::status.eq(OrderStatus::Expired)),
                );
            }
        }
        if let Some(prefix) = self.q.as_deref().filter(|prefix| !prefix.is_empty()) {
            let length = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
            query = query.filter(db::raw!(
                "substr(number, 1, cast({length} as integer)) = {prefix}"
            ));
        }
        query
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct OrderGet {
    order: Uuid,
}

#[derive(Serialize, schemars::JsonSchema)]
pub(crate) struct OrderDetail {
    #[serde(flatten)]
    summary: OrderSummary,
    email: String,
    phone: Option<String>,
    billing: Address,
    shipping: Address,
    vat_number: Option<String>,
    lines: Vec<FrozenLine>,
    taxes: TaxResult,
    shipping_method: ShippingOption,
}

impl OrderGet {
    pub(crate) async fn run(self, cx: &ReadCx<'_>) -> Result<OrderDetail, Error> {
        let order = authorized_order(cx, self.order).await?;
        let (customer, snapshot) = purchase(&order)?;
        Ok(OrderDetail {
            summary: summary(&order)?,
            shipping: customer.delivery().clone(),
            billing: customer.billing,
            email: customer.email,
            phone: customer.phone,
            vat_number: customer.vat_number,
            lines: snapshot.lines,
            taxes: snapshot.taxes,
            shipping_method: snapshot.shipping_method,
        })
    }
}

/// Authorize the stored order site before exposing any part of the purchase.
pub(crate) async fn authorized_order(cx: &ReadCx<'_>, id: Uuid) -> Result<Order, Error> {
    let order = super::find(id).await?;
    cx.access()
        .capability(cx.principal(), ORDERS_VIEW.into(), Some(&order.site))
        .await?;
    Ok(order)
}

pub(crate) fn purchase(order: &Order) -> Result<(CheckoutInput, Quote), Error> {
    let customer = laravel::crypt::decrypt(&order.customer).map_err(errors::internal)?;
    let snapshot = serde_json::from_str(&order.snapshot).map_err(errors::internal)?;
    Ok((customer, snapshot))
}
