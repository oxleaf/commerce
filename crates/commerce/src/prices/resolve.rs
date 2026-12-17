//! The read `commerce_price_resolve`: loads the price lists with the variant's prices and the
//! exchange rates, and lets [`oxleaf_commerce_pricing::resolve_price`] choose and explain the
//! price.

use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{ErrorData, ErrorKind};
use oxleaf_commerce_pricing::{
    CompanyId, CustomerContext, CustomerGroupId, MarketHandle, NoPrice, PriceError, PriceQuery,
    Quantity, ResolvedPrice, VariantId, resolve_price,
};
use oxleaf_money::Currency;
use serde::Deserialize;

use super::loader::{load_price_lists, load_rates};
use crate::access::ListScope;
use crate::catalog::sellable::Where;
use crate::catalog::{Variants, find_variant};
use crate::customers::{find_company, find_group};
use crate::markets::{CommerceSettings, ConfiguredMarket};
use crate::ops::OpCx;
use crate::ops::errors;
use crate::ops::input::WireTime;

/// The input of `commerce_price_resolve`: the unit price of `variant` for `quantity` units in
/// `currency`, for a market given as the market itself or as one of its sites, for a customer
/// group, a company or nobody, at `at` (the operation's now when left out).
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PriceResolve {
    pub(crate) variant: VariantId,
    /// Picks the quantity tier; 1 when left out.
    #[serde(default = "one")]
    pub(crate) quantity: Quantity,
    pub(crate) currency: Currency,
    /// A site handle; the price is for the market the site is in. Give a site or a market.
    pub(crate) site: Option<String>,
    /// A market handle.
    pub(crate) market: Option<String>,
    /// A customer group; give a group or a company, or neither for an anonymous customer.
    pub(crate) customer_group: Option<CustomerGroupId>,
    /// A company; its own lists and those of its group apply.
    pub(crate) company: Option<CompanyId>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) at: Option<Timestamp>,
}

fn one() -> Quantity {
    Quantity::ONE
}

impl PriceResolve {
    /// The resolved price with its explanation, from the lists of `scope`: those the caller may
    /// view. Its `sellable` says whether the variant is sellable on the input's site, or in its
    /// market; a variant that is not is priced all the same.
    ///
    /// # Errors
    ///
    /// - `InvalidInput` when neither or both of `site` and `market` are given, or both
    ///   `customer_group` and `company`.
    /// - `NotFound` for a market, a site in no market, a variant, a customer group or a company
    ///   that does not exist; `NotFound` with the resource `price` when no list gives a price.
    /// - `Internal` when a derived price cannot be calculated from a list's stored data, or the
    ///   database fails.
    pub(crate) async fn run(
        self,
        cx: &OpCx<'_>,
        scope: &ListScope,
    ) -> Result<ResolvedPrice, Error> {
        let configured = self.market(cx.settings)?;
        let market = MarketHandle::new(configured.handle.as_str());
        let customer = self.customer().await?;
        let variant = find_variant(self.variant.0).await?;
        let provider = cx.settings.provider();
        let lists = load_price_lists(Variants::Ids(&[variant.id]), customer, scope).await?;
        let rates = load_rates(provider.name, provider.base).await?;
        let place = match &self.site {
            Some(site) => Where::Site(site),
            None => Where::Market(configured),
        };
        let sellable = place.sellable(cx.settings, variant.id).await?;
        let query = PriceQuery {
            variant: VariantId(variant.id),
            quantity: self.quantity,
            currency: self.currency,
            market,
            customer,
            at: self.at.unwrap_or(cx.now),
            sellable,
        };
        resolve_price(&query, &lists, &rates).map_err(|error| match error {
            PriceError::NoPrice(no_price) => no_price_found(&no_price),
            failed @ PriceError::CalculationFailed { .. } => errors::internal(failed),
        })
    }

    /// The configured market asked for, directly or through one of its sites: the market whose
    /// sites the read is authorized on.
    ///
    /// # Errors
    ///
    /// The errors of [`configured_market`].
    pub(crate) fn market<'s>(
        &self,
        settings: &'s CommerceSettings,
    ) -> Result<&'s ConfiguredMarket, Error> {
        configured_market(settings, self.site.as_deref(), self.market.as_deref())
    }

    /// Who the price is for: a company with its own group, a group, or nobody.
    async fn customer(&self) -> Result<CustomerContext, Error> {
        match (self.customer_group, self.company) {
            (Some(_), Some(_)) => Err(errors::invalid_input(
                "/company",
                "format",
                "Give a customer group or a company, not both.",
            )),
            (Some(group), None) => Ok(CustomerContext::Group(CustomerGroupId(
                find_group(group.0).await?.id,
            ))),
            (None, Some(company)) => {
                let company = find_company(company.0).await?;
                Ok(CustomerContext::Company {
                    id: CompanyId(company.id),
                    group: company.customer_group_id.map(CustomerGroupId),
                })
            }
            (None, None) => Ok(CustomerContext::Anonymous),
        }
    }
}

/// The configured market a read asks for, given as the market itself or as one of its sites.
///
/// # Errors
///
/// `InvalidInput` when neither or both of `site` and `market` are given; `NotFound` for a market,
/// or a site in no market, that `settings` does not have.
pub(crate) fn configured_market<'s>(
    settings: &'s CommerceSettings,
    site: Option<&str>,
    market: Option<&str>,
) -> Result<&'s ConfiguredMarket, Error> {
    match (site, market) {
        (None, None) => Err(errors::invalid_input(
            "/market",
            "missing",
            "Give a site or a market.",
        )),
        (Some(_), Some(_)) => Err(errors::invalid_input(
            "/site",
            "format",
            "Give a site or a market, not both.",
        )),
        (Some(site), None) => settings
            .market_of_site(site)
            .ok_or_else(|| errors::not_found("site", site)),
        (None, Some(handle)) => settings
            .market(handle)
            .ok_or_else(|| errors::not_found("market", handle)),
    }
}

/// `NotFound` with the resource `price` when no list gives a price. Core's `not_found` payload has
/// no `details` yet, so the lists passed over and their reasons are in the message:
/// `There is no price. The lists passed over: retail (default): no_rate.`.
pub(crate) fn no_price_found(no_price: &NoPrice) -> Error {
    let mut message = "There is no price.".to_owned();
    let passed_over: Vec<String> = no_price
        .skipped
        .iter()
        .map(|skipped| {
            format!(
                "{} ({}): {}",
                skipped.handle,
                wire(&skipped.kind),
                wire(&skipped.reason)
            )
        })
        .collect();
    if !passed_over.is_empty() {
        message = format!(
            "{message} The lists passed over: {}.",
            passed_over.join(", ")
        );
    }
    Error::new(
        ErrorKind::NotFound,
        message,
        ErrorData::NotFound {
            resource: "price".to_owned(),
            id: None,
        },
    )
}

/// The wire name of a snake-case enum, such as `no_rate`.
fn wire(value: &impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}
