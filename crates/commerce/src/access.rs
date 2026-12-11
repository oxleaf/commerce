//! Who may use commerce (spec `catalog.md` 10): the checks of the capabilities of
//! [`crate::capabilities`], on top of core's [`Access`].
//!
//! An install-wide capability is checked with [`require`], without a site, so a denial carries
//! the site `null`. A price list's sites are the sites of its markets ([`sites_of_markets`]):
//! writing one needs `commerce.prices.manage` on every one of them ([`require_on_every_site`]),
//! viewing one `commerce.prices.view` on at least one ([`holds_on_any_site`]), and a list read
//! keeps the lists of the markets the principal may view ([`viewable_markets`]).

use std::future::Future;

use oxleaf::action::{ActionCx, Principal, ReadCx};
use oxleaf::auth::{Access, ExtensionCapability};
use oxleaf::{Error, ErrorKind};

use crate::capabilities;
use crate::markets::CommerceSettings;

/// What an action or a read is checked with: core's permission evaluation and the principal.
pub(crate) trait Guarded {
    /// Core's permission evaluation.
    fn access(&self) -> &Access;
    /// Who acts.
    fn principal(&self) -> &Principal;
}

impl Guarded for ActionCx<'_> {
    fn access(&self) -> &Access {
        ActionCx::access(self)
    }

    fn principal(&self) -> &Principal {
        ActionCx::principal(self)
    }
}

impl Guarded for ReadCx<'_> {
    fn access(&self) -> &Access {
        ReadCx::access(self)
    }

    fn principal(&self) -> &Principal {
        ReadCx::principal(self)
    }
}

/// Checks that the principal of `cx` holds the install-wide `capability`. The future borrows
/// only what it checks with, not `cx`.
///
/// # Errors
///
/// `PermissionDenied` with the capability as `permission` and the site `null`; `Internal` or
/// `Unavailable` when the database fails.
pub(crate) fn require(
    cx: &impl Guarded,
    capability: ExtensionCapability,
) -> impl Future<Output = Result<(), Error>> + Send + '_ {
    debug_assert!(!capability.is_scoped(), "{} is per site", capability.key());
    let access = cx.access();
    let principal = cx.principal();
    async move { access.capability(principal, capability.into(), None).await }
}

/// The sites of the configured `markets`: the markets by handle, each once, and each market's
/// sites in configuration order. A site belongs to one market at most (boot check), so every site
/// is listed once. A handle the configuration does not have adds no site: validation refuses it.
pub(crate) fn sites_of_markets<'s>(
    settings: &'s CommerceSettings,
    markets: &[impl AsRef<str>],
) -> Vec<&'s str> {
    let mut handles: Vec<&str> = markets.iter().map(AsRef::as_ref).collect();
    handles.sort_unstable();
    handles.dedup();

    handles
        .into_iter()
        .filter_map(|handle| settings.market(handle))
        .flat_map(|market| market.sites.iter().map(String::as_str))
        .collect()
}

/// Checks that `principal` holds the scoped `capability` on every one of `sites`, in their order.
///
/// # Errors
///
/// The `PermissionDenied` of the first site where it is not held, which names that site;
/// `Internal` or `Unavailable` when the database fails.
pub(crate) async fn require_on_every_site(
    access: &Access,
    principal: &Principal,
    capability: ExtensionCapability,
    sites: &[&str],
) -> Result<(), Error> {
    for site in sites {
        access
            .capability(principal, capability.into(), Some(site))
            .await?;
    }
    Ok(())
}

/// Whether `principal` holds the scoped `capability` on at least one of `sites`; `false` for no
/// sites.
///
/// # Errors
///
/// `Internal` or `Unavailable` when the database fails; a denial is `false`, not an error.
pub(crate) async fn holds_on_any_site(
    access: &Access,
    principal: &Principal,
    capability: ExtensionCapability,
    sites: &[&str],
) -> Result<bool, Error> {
    for site in sites {
        match access
            .capability(principal, capability.into(), Some(site))
            .await
        {
            Ok(()) => return Ok(true),
            Err(error) if error.kind == ErrorKind::PermissionDenied => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

/// The handles of the configured markets on at least one of whose sites `principal` holds
/// `commerce.prices.view`, in configuration order.
///
/// # Errors
///
/// `Internal` or `Unavailable` when the database fails.
pub(crate) async fn viewable_markets(
    access: &Access,
    principal: &Principal,
    settings: &CommerceSettings,
) -> Result<Vec<String>, Error> {
    let mut viewable = Vec::new();
    for market in settings.markets() {
        let sites: Vec<&str> = market.sites.iter().map(String::as_str).collect();
        if holds_on_any_site(access, principal, capabilities::PRICES_VIEW, &sites).await? {
            viewable.push(market.handle.clone());
        }
    }
    Ok(viewable)
}
