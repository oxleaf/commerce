//! Who may write a price list and its prices: a list's sites are the sites of its markets, and
//! writing it needs `commerce.prices.manage` on every one of them, before and after the change. A
//! stored market the configuration no longer has counts as every configured site, so only a
//! principal who manages prices everywhere changes such a list.
//!
//! A write that names a stored list loads it first, so a list that does not exist is `NotFound`
//! before any capability is checked. The first site where the capability is not held is named in
//! the denial, in market-then-site order: the markets by handle, each market's sites in
//! configuration order.

use oxleaf::Error;
use oxleaf::action::Principal;
use oxleaf::auth::Access;
use oxleaf_commerce_pricing::PriceListId;

use super::lists::{CreatePriceList, DeletePriceList, UpdatePriceList};
use super::set_prices::SetPrices;
use super::{find_list, markets_of};
use crate::access::{
    all_sites, has_removed_market, holds_on_any_site, require_on_every_site, sites_of_markets,
};
use crate::capabilities::PRICES_MANAGE;
use crate::markets::CommerceSettings;

impl CreatePriceList {
    /// Checks that `principal` manages prices on every site of the input's markets.
    ///
    /// # Errors
    ///
    /// The errors of [`require_manage`].
    pub(crate) async fn authorize(
        &self,
        access: &Access,
        principal: &Principal,
        settings: &CommerceSettings,
    ) -> Result<(), Error> {
        require_manage(access, principal, settings, &[], &self.markets).await
    }
}

impl UpdatePriceList {
    /// Checks that `principal` manages prices on every site of the stored list's markets and of
    /// the input's markets, so a list cannot be moved onto a site the principal does not manage.
    ///
    /// # Errors
    ///
    /// `NotFound` for a list that does not exist, then the errors of [`require_manage`].
    pub(crate) async fn authorize(
        &self,
        access: &Access,
        principal: &Principal,
        settings: &CommerceSettings,
    ) -> Result<(), Error> {
        let stored = stored_markets(self.price_list).await?;
        let input: Vec<String> = self.markets.iter().flatten().cloned().collect();
        require_manage(access, principal, settings, &stored, &input).await
    }
}

impl DeletePriceList {
    /// Checks that `principal` manages prices on every site of the stored list's markets.
    ///
    /// # Errors
    ///
    /// `NotFound` for a list that does not exist, then the errors of [`require_manage`].
    pub(crate) async fn authorize(
        &self,
        access: &Access,
        principal: &Principal,
        settings: &CommerceSettings,
    ) -> Result<(), Error> {
        let stored = stored_markets(self.price_list).await?;
        require_manage(access, principal, settings, &stored, &[]).await
    }
}

impl SetPrices {
    /// Checks that `principal` manages prices on every site of the stored list's markets.
    ///
    /// # Errors
    ///
    /// `NotFound` for a list that does not exist, then the errors of [`require_manage`].
    pub(crate) async fn authorize(
        &self,
        access: &Access,
        principal: &Principal,
        settings: &CommerceSettings,
    ) -> Result<(), Error> {
        authorize_price_change(self.price_list, access, principal, settings).await
    }
}

/// Checks management of the named list on all of its sites.
pub(crate) async fn authorize_price_change(
    list: PriceListId,
    access: &Access,
    principal: &Principal,
    settings: &CommerceSettings,
) -> Result<(), Error> {
    let stored = stored_markets(list).await?;
    require_manage(access, principal, settings, &stored, &[]).await
}

/// The stored markets of the list `list`.
///
/// # Errors
///
/// `NotFound` for a list that does not exist; `Internal` when the database fails.
async fn stored_markets(list: PriceListId) -> Result<Vec<String>, Error> {
    let list = find_list(list.0).await?;
    markets_of(list.id).await
}

/// Checks that `principal` holds `commerce.prices.manage` on every site of the list's `stored`
/// markets and of the `input` markets it would move to: on every configured site when a stored
/// market is no longer configured.
///
/// Input markets that name no configured site (none, or only unknown handles, which validation
/// refuses) need the capability on at least one configured site instead, so only a principal
/// that manages prices somewhere learns what is wrong with its input.
///
/// # Errors
///
/// The `PermissionDenied` of the first site where it is not held, which names that site, or with
/// the site `null` when the markets name no site and it is held on none; `Internal` or
/// `Unavailable` when the database fails.
async fn require_manage(
    access: &Access,
    principal: &Principal,
    settings: &CommerceSettings,
    stored: &[String],
    input: &[String],
) -> Result<(), Error> {
    let sites = management_sites(settings, stored, input);
    if !sites.is_empty() {
        return require_on_every_site(access, principal, PRICES_MANAGE, &sites).await;
    }
    if holds_on_any_site(access, principal, PRICES_MANAGE, &all_sites(settings)).await? {
        return Ok(());
    }
    access
        .capability(principal, PRICES_MANAGE.into(), None)
        .await
}

/// The sites a manager needs for the stored list and its new markets.
pub(crate) fn management_sites<'a>(
    settings: &'a CommerceSettings,
    stored: &[String],
    input: &[String],
) -> Vec<&'a str> {
    if has_removed_market(settings, stored) {
        return all_sites(settings);
    }
    let markets: Vec<&String> = stored.iter().chain(input).collect();
    sites_of_markets(settings, &markets)
}
