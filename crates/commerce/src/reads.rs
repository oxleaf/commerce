//! The reads of commerce as Oxleaf reads: each authorizes its principal and then runs the lookup of
//! its module, which knows nothing of principals.
//!
//! The catalog and customer reads need an install-wide capability. A price list's reads need
//! `commerce.prices.view` on at least one site of its markets, and the list read leaves out the
//! lists of the markets the principal may not view. The exchange rates are readable with
//! `commerce.rates.manage` or with `commerce.prices.view` on any site. The markets describe the
//! site's code, so any principal may list them; the tax categories, though code too, need
//! `commerce.tax.view`, as every tax read does. The shipping reads need `commerce.shipping.view`;
//! the shipping quote prices lines, so it also needs `commerce.prices.view` on a site of its
//! market, as the tax calculation does.

use laravel::container::Inject;
use oxleaf::Error;
use oxleaf::action::{ErrorKind, ExtensionBuilder, Permission, Read, ReadCx, ReadMeta};
use oxleaf::auth::{Capability, ExtensionCapability};
use oxleaf::query::Page;
use oxleaf::site::Site;
use oxleaf_commerce_pricing::{ResolvedPrice, TaxResult};

use crate::access::{
    all_sites, has_removed_market, holds_on_any_site, list_scope, require, require_on_every_site,
    sites_of_markets,
};
use crate::capabilities::{
    CATALOG_VIEW, CUSTOMERS_VIEW, PRICES_VIEW, RATES_MANAGE, SHIPPING_VIEW, TAX_VIEW,
};
use crate::cart::reads::{CartDetail, CartGet, CartList, CartSummary};
use crate::catalog::reads::{OptionList, OptionListView, VariantGet, VariantList, VariantView};
use crate::catalog::sellable::Where;
use crate::customers::reads::{
    CompanyGet, CompanyList, CompanyView, CustomerGroupGet, CustomerGroupList, CustomerGroupView,
};
use crate::markets::{CommerceSettings, MarketList, MarketListView};
use crate::ops::{OpCx, errors};
use crate::order_mail::management::{MailSummary, OrderMailList};
use crate::orders::checkout::{CheckoutReview, Reviewed};
use crate::orders::reads::{OrderDetail, OrderGet, OrderList, OrderSummary};
use crate::payments::reads::{PaymentDetail, PaymentGet, PaymentList, PaymentSummary};
use crate::prices::PriceListView;
use crate::prices::reads::{PriceListGet, PriceListList, PriceListPrices, PriceView};
use crate::prices::resolve::{PriceResolve, configured_market};
use crate::rates::reads::{EffectiveRateView, ExchangeRateList};
use crate::shipping::quote::{ShippingQuote, ShippingQuoteView};
use crate::shipping::reads::{ShippingMethodGet, ShippingMethodList, ShippingMethodView};
use crate::tax::calculate::TaxCalculate;
use crate::tax::reads::{TaxRateList, TaxRateView, TaxZoneGet, TaxZoneList, TaxZoneView};
use crate::tax::{TaxCategoryList, TaxCategoryListView};

/// Registers every read of commerce with the extension.
pub(crate) fn register(ext: &mut ExtensionBuilder) {
    ext.read::<MarketList>()
        .read::<OptionList>()
        .read::<VariantList>()
        .read::<VariantGet>()
        .read::<CustomerGroupList>()
        .read::<CustomerGroupGet>()
        .read::<CompanyList>()
        .read::<CompanyGet>()
        .read::<PriceListList>()
        .read::<PriceListGet>()
        .read::<PriceListPrices>()
        .read::<PriceResolve>()
        .read::<ExchangeRateList>()
        .read::<TaxCategoryList>()
        .read::<TaxZoneList>()
        .read::<TaxZoneGet>()
        .read::<TaxRateList>()
        .read::<TaxCalculate>()
        .read::<ShippingMethodList>()
        .read::<ShippingMethodGet>()
        .read::<ShippingQuote>()
        .read::<CartList>()
        .read::<CartGet>()
        .read::<CheckoutReview>()
        .read::<OrderList>()
        .read::<OrderGet>()
        .read::<OrderMailList>()
        .read::<PaymentList>()
        .read::<PaymentGet>();
}

/// The permission of `capability`, for a read's `needs`.
const fn needs(capability: ExtensionCapability) -> Permission {
    Permission::Capability(Capability::Extension(capability))
}

/// Implements [`Read`] for the input `$input`: the `META` of the wire name, title, description and
/// `needs`, with `user_only: false` and both transports, and `run` as `$body`, which sees the input
/// as `$read` and the read's context as `$cx`.
macro_rules! read {
    (
        $input:ident -> $output:ty,
        $name:literal,
        $title:literal,
        $description:literal,
        needs: [$($needs:expr),*],
        |$read:ident, $cx:ident| $body:block
    ) => {
        impl Read for $input {
            type Output = $output;
            const META: ReadMeta = ReadMeta {
                name: $name,
                struct_name: stringify!($input),
                title: $title,
                description: $description,
                needs: &[$(needs($needs)),*],
                user_only: false,
                cli: true,
                mcp: true,
            };

            async fn run(self, $cx: &ReadCx<'_>) -> Result<$output, Error> {
                let $read = self;
                $body
            }
        }
    };
}

read!(
    OrderMailList -> Page<MailSummary>,
    "commerce_order_mail_list",
    "List order emails",
    "See delivery attempts and outcomes on the order's site without its address or links.",
    needs: [crate::capabilities::ORDERS_VIEW],
    |read, cx| { read.run(cx).await }
);

read!(
    PaymentList -> Page<PaymentSummary>,
    "commerce_payment_list",
    "List payments",
    "List payment attempts or outstanding financial exceptions on authorized sites.",
    needs: [crate::capabilities::ORDERS_VIEW],
    |read, cx| { read.run(cx).await }
);

read!(
    PaymentGet -> PaymentDetail,
    "commerce_payment_get",
    "Inspect a payment",
    "Show the attempt, refundable balance and refund history of a payment.",
    needs: [crate::capabilities::ORDERS_VIEW],
    |read, cx| { read.run(cx).await }
);

read!(
    CheckoutReview -> Reviewed,
    "commerce_checkout_review",
    "Review a checkout",
    "Check a cart and customer details before placement and return the offer for confirmation.",
    needs: [crate::capabilities::ORDERS_MANAGE,crate::capabilities::CARTS_MANAGE],
    |read,cx| {
        read.run(cx,&*settings().await?).await
    }
);

read!(
    OrderList -> Page<OrderSummary>,
    "commerce_order_list",
    "List orders",
    "List orders on the sites you may view, with filters for status, site and VAT review.",
    needs: [crate::capabilities::ORDERS_VIEW],
    |read,cx| {read.run(cx).await}
);

read!(
    OrderGet -> OrderDetail,
    "commerce_order_get",
    "Get an order",
    "Inspect a placed order, including its customer details, frozen lines, VAT and shipping.",
    needs: [crate::capabilities::ORDERS_VIEW],
    |read,cx| {read.run(cx).await}
);

read!(
    CartList -> Page<CartSummary>,
    "commerce_cart_list",
    "List active carts",
    "List active carts by most recent change, optionally filtered by market.",
    needs: [crate::capabilities::CARTS_VIEW],
    |read, cx| {
        crate::access::require_for_carts(cx, cx.sites(), crate::capabilities::CARTS_VIEW).await?;
        read.run(&*settings().await?,cx.now()).await
    }
);

read!(
    CartGet -> CartDetail,
    "commerce_cart_get",
    "Get a cart",
    "Show an active cart at current prices on its last site.",
    needs: [crate::capabilities::CARTS_VIEW],
    |read, cx| {
        crate::access::require_for_carts(cx,cx.sites(),crate::capabilities::CARTS_VIEW).await?;
        read.run(&*settings().await?,cx.now()).await
    }
);

read!(
    MarketList -> MarketListView,
    "commerce_market_list",
    "List the markets",
    "The markets of the site's commerce configuration, with their sites and currencies. Any \
     principal may list them.",
    needs: [],
    |read, _cx| {
        Ok(read.run(&*settings().await?))
    }
);

read!(
    OptionList -> OptionListView,
    "commerce_option_list",
    "List a leaf's options",
    "The options of a purchasable leaf with their values, by position.",
    needs: [CATALOG_VIEW],
    |read, cx| {
        require(cx, CATALOG_VIEW).await?;
        read.run().await
    }
);

read!(
    VariantList -> Page<VariantView>,
    "commerce_variant_list",
    "List variants",
    "A page of variants, filtered by leaf, status, sellability on a site or in any market, and a \
     SKU prefix.",
    needs: [CATALOG_VIEW],
    |read, cx| {
        require(cx, CATALOG_VIEW).await?;
        let settings = settings().await?;
        let site = read.site.clone();
        read.run(&settings, sellable_where(cx, site.as_deref())?).await
    }
);

read!(
    VariantGet -> VariantView,
    "commerce_variant_get",
    "Get a variant",
    "A variant with its option values, its version, and whether it is sellable on a site or in \
     any market.",
    needs: [CATALOG_VIEW],
    |read, cx| {
        require(cx, CATALOG_VIEW).await?;
        let settings = settings().await?;
        let site = read.site.clone();
        read.run(&settings, sellable_where(cx, site.as_deref())?).await
    }
);

read!(
    CustomerGroupList -> Page<CustomerGroupView>,
    "commerce_customer_group_list",
    "List customer groups",
    "A page of customer groups.",
    needs: [CUSTOMERS_VIEW],
    |read, cx| {
        require(cx, CUSTOMERS_VIEW).await?;
        read.run().await
    }
);

read!(
    CustomerGroupGet -> CustomerGroupView,
    "commerce_customer_group_get",
    "Get a customer group",
    "A customer group with its version.",
    needs: [CUSTOMERS_VIEW],
    |read, cx| {
        require(cx, CUSTOMERS_VIEW).await?;
        read.run().await
    }
);

read!(
    CompanyList -> Page<CompanyView>,
    "commerce_company_list",
    "List companies",
    "A page of companies, filtered by customer group.",
    needs: [CUSTOMERS_VIEW],
    |read, cx| {
        require(cx, CUSTOMERS_VIEW).await?;
        read.run().await
    }
);

read!(
    CompanyGet -> CompanyView,
    "commerce_company_get",
    "Get a company",
    "A company with its customer group and its version.",
    needs: [CUSTOMERS_VIEW],
    |read, cx| {
        require(cx, CUSTOMERS_VIEW).await?;
        read.run().await
    }
);

read!(
    PriceListList -> Page<PriceListView>,
    "commerce_price_list_list",
    "List price lists",
    "A page of the price lists the principal may view, filtered by kind, market, status and the \
     moment they are in effect at.",
    needs: [PRICES_VIEW],
    |read, cx| {
        let settings = settings().await?;
        let scope = list_scope(cx.access(), cx.principal(), &settings).await?;
        if scope.is_empty() {
            // Not a page without items: a principal who views prices nowhere is refused, as by
            // every other commerce read.
            require_prices_view_on_any(cx, &all_sites(&settings)).await?;
        }
        read.run(&scope).await
    }
);

read!(
    PriceListGet -> PriceListView,
    "commerce_price_list_get",
    "Get a price list",
    "A price list with its markets, its offered currencies and its version.",
    needs: [PRICES_VIEW],
    |read, cx| {
        let markets = read.markets().await?;
        require_list_view(cx, &markets).await?;
        read.run().await
    }
);

read!(
    PriceListPrices -> Page<PriceView>,
    "commerce_price_list_prices",
    "List a price list's prices",
    "A page of the stored prices of a price list, filtered by variant, currency and a SKU \
     prefix.",
    needs: [PRICES_VIEW],
    |read, cx| {
        let markets = read.markets().await?;
        require_list_view(cx, &markets).await?;
        read.run().await
    }
);

read!(
    PriceResolve -> ResolvedPrice,
    "commerce_price_resolve",
    "Resolve a price",
    "The unit price of a variant for a quantity, a currency, a market or site and a customer \
     group or company, with how it was found.",
    needs: [PRICES_VIEW],
    |read, cx| {
        let settings = settings().await?;
        let market = read.market(&settings)?;
        let sites: Vec<&str> = market.sites.iter().map(String::as_str).collect();
        require_prices_view_on_any(cx, &sites).await?;
        let scope = list_scope(cx.access(), cx.principal(), &settings).await?;
        read.run(&op_cx(cx, &settings, PriceResolve::META.struct_name), &scope)
            .await
    }
);

read!(
    ExchangeRateList -> Page<EffectiveRateView>,
    "commerce_exchange_rate_list",
    "List exchange rates",
    "The effective exchange rate of every stored pair, with its source, when it was observed, \
     whether it is pinned and whether it is stale.",
    needs: [PRICES_VIEW, RATES_MANAGE],
    |read, cx| {
        match require(cx, RATES_MANAGE).await {
            Ok(()) => {}
            Err(error) if error.kind == ErrorKind::PermissionDenied => {
                let sites: Vec<&str> = cx.sites().sites().map(Site::handle).collect();
                require_prices_view_on_any(cx, &sites).await?;
            }
            Err(error) => return Err(error),
        }
        let settings = settings().await?;
        read.run(&op_cx(cx, &settings, ExchangeRateList::META.struct_name)).await
    }
);

read!(
    TaxCategoryList -> TaxCategoryListView,
    "commerce_tax_category_list",
    "List the tax categories",
    "The tax categories of the site's commerce configuration with their labels, standard first, \
     then in the order the site declares them.",
    needs: [TAX_VIEW],
    |read, cx| {
        require(cx, TAX_VIEW).await?;
        Ok(read.run(&*settings().await?))
    }
);

read!(
    TaxZoneList -> Page<TaxZoneView>,
    "commerce_tax_zone_list",
    "List tax zones",
    "A page of tax zones with the countries and regions they cover, found by the start of their \
     handle or name.",
    needs: [TAX_VIEW],
    |read, cx| {
        require(cx, TAX_VIEW).await?;
        read.run().await
    }
);

read!(
    TaxZoneGet -> TaxZoneView,
    "commerce_tax_zone_get",
    "Get a tax zone",
    "A tax zone with the countries and regions it covers and its version.",
    needs: [TAX_VIEW],
    |read, cx| {
        require(cx, TAX_VIEW).await?;
        read.run().await
    }
);

read!(
    TaxRateList -> Page<TaxRateView>,
    "commerce_tax_rate_list",
    "List tax rates",
    "A page of tax rates, filtered by zone, category and the moment they are in effect at.",
    needs: [TAX_VIEW],
    |read, cx| {
        require(cx, TAX_VIEW).await?;
        read.run().await
    }
);

read!(
    TaxCalculate -> TaxResult,
    "commerce_tax_calculate",
    "Calculate tax",
    "The net, tax and gross of lines of variants and a shipping cost for a market or site, a \
     destination and a buyer, with each line priced as for an anonymous customer and taxed at the \
     rate in effect for its tax category.",
    needs: [TAX_VIEW, PRICES_VIEW],
    |read, cx| {
        require(cx, TAX_VIEW).await?;
        // The read prices each line, so it needs what `commerce_price_resolve` needs.
        let settings = settings().await?;
        let market = configured_market(&settings, read.site.as_deref(), read.market.as_deref())?;
        let sites: Vec<&str> = market.sites.iter().map(String::as_str).collect();
        require_prices_view_on_any(cx, &sites).await?;
        let scope = list_scope(cx.access(), cx.principal(), &settings).await?;
        read.run(&settings, &scope, cx.now()).await
    }
);

read!(
    ShippingMethodList -> Page<ShippingMethodView>,
    "commerce_shipping_method_list",
    "List shipping methods",
    "A page of shipping methods, by position then handle unless sorted otherwise, filtered by \
     market and found by the start of their handle or of a name.",
    needs: [SHIPPING_VIEW],
    |read, cx| {
        require(cx, SHIPPING_VIEW).await?;
        read.run().await
    }
);

read!(
    ShippingMethodGet -> ShippingMethodView,
    "commerce_shipping_method_get",
    "Get a shipping method",
    "A shipping method with its countries, rates, free-from amounts and version.",
    needs: [SHIPPING_VIEW],
    |read, cx| {
        require(cx, SHIPPING_VIEW).await?;
        read.run().await
    }
);

read!(
    ShippingQuote -> ShippingQuoteView,
    "commerce_shipping_quote",
    "Quote shipping",
    "What each shipping method of a market or site costs for lines of variants sent to a country \
     of the market, with each line priced as for an anonymous customer, or why the method does \
     not apply.",
    needs: [SHIPPING_VIEW, PRICES_VIEW],
    |read, cx| {
        require(cx, SHIPPING_VIEW).await?;
        // The read prices each line, so it needs what `commerce_price_resolve` needs.
        let settings = settings().await?;
        let market = configured_market(&settings, read.site.as_deref(), read.market.as_deref())?;
        let sites: Vec<&str> = market.sites.iter().map(String::as_str).collect();
        require_prices_view_on_any(cx, &sites).await?;
        let locale = read
            .site
            .as_deref()
            .and_then(|site| cx.sites().site(site))
            .map(Site::locale);
        let scope = list_scope(cx.access(), cx.principal(), &settings).await?;
        read.run(&settings, &scope, locale, cx.now()).await
    }
);

/// Checks that the principal of `cx` may view a price list on `markets`: `commerce.prices.view`
/// on at least one of their sites, or on every configured site when one of them is no longer
/// configured.
///
/// # Errors
///
/// The errors of [`require_prices_view_on_any`] or [`require_on_every_site`].
async fn require_list_view(cx: &ReadCx<'_>, markets: &[String]) -> Result<(), Error> {
    let settings = settings().await?;
    if has_removed_market(&settings, markets) {
        return require_on_every_site(
            cx.access(),
            cx.principal(),
            PRICES_VIEW,
            &all_sites(&settings),
        )
        .await;
    }
    require_prices_view_on_any(cx, &sites_of_markets(&settings, markets)).await
}

/// Checks that the principal of `cx` holds `commerce.prices.view` on at least one of `sites`.
///
/// # Errors
///
/// `PermissionDenied` with the permission `commerce.prices.view` and the site `null`, as no one
/// site would be the right one to name; `Internal` or `Unavailable` when the database fails.
async fn require_prices_view_on_any(cx: &ReadCx<'_>, sites: &[&str]) -> Result<(), Error> {
    if holds_on_any_site(cx.access(), cx.principal(), PRICES_VIEW, sites).await? {
        return Ok(());
    }
    // A per-site capability checked without a site is never held: core's own denial, site null...
    cx.access()
        .capability(cx.principal(), PRICES_VIEW.into(), None)
        .await
}

/// Where a variant read tells `sellable`: on `site` when given, else in any market.
///
/// # Errors
///
/// `NotFound` with the resource `site` for a handle that is no site of the installation.
fn sellable_where<'a>(cx: &ReadCx<'_>, site: Option<&'a str>) -> Result<Where<'a>, Error> {
    if let Some(site) = site
        && cx.sites().site(site).is_none()
    {
        return Err(errors::not_found("site", site));
    }
    Ok(Where::of(site))
}

/// The checked configuration, the container's singleton since boot.
pub(crate) async fn settings() -> Result<Inject<CommerceSettings>, Error> {
    laravel::resolve::<CommerceSettings>()
        .await
        .map_err(errors::internal)
}

/// The context of an operation that a read runs, for the read `action`: the read's now, its
/// principal's actor and source, and its committed storage.
fn op_cx<'a>(cx: &'a ReadCx<'_>, settings: &'a CommerceSettings, action: &'static str) -> OpCx<'a> {
    OpCx {
        now: cx.now(),
        actor: *cx.principal().actor(),
        source: cx.principal().source(),
        action,
        storage: cx.storage(),
        settings,
    }
}
