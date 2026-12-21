//! The installation keeps its providers even when a site stops accepting new charges.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use laravel::task;
use laravel::time::ToSpan;
use oxleaf::Error;
use serde_json::json;

use super::mollie::Mollie;
use super::{Amount, PaymentProvider};
use crate::markets::CommerceSettings;
use crate::ops::errors;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Gateways {
    pub(crate) providers: Vec<Registered>,
    pub(crate) sites: BTreeMap<String, Vec<String>>,
    pub(crate) return_paths: BTreeMap<String, String>,
}

#[derive(Clone)]
pub(crate) struct Registered(pub(crate) Arc<dyn PaymentProvider>);

impl fmt::Debug for Registered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("PaymentProvider")
            .field(&self.0.name())
            .finish()
    }
}

impl PartialEq for Registered {
    fn eq(&self, other: &Self) -> bool {
        self.0.name() == other.0.name() && self.0.mode() == other.0.mode()
    }
}

impl Eq for Registered {}

impl CommerceSettings {
    pub(crate) fn register_mollie(&mut self, key: Option<&str>) {
        if let Some(provider) = key.and_then(Mollie::new) {
            self.gateways.providers.push(Registered(Arc::new(provider)));
        }
    }

    /// The provider for an existing attempt, including a gateway disabled for new sales.
    pub(crate) fn payment_provider(&self, handle: &str) -> Option<Arc<dyn PaymentProvider>> {
        self.gateways
            .providers
            .iter()
            .find(|provider| provider.0.name() == handle)
            .filter(|provider| !provider.0.credential_id().is_empty())
            .map(|provider| Arc::clone(&provider.0))
    }

    /// Only a site that explicitly enabled a configured gateway can take a new charge.
    pub(crate) fn gateway(&self, site: &str, handle: &str) -> Option<Arc<dyn PaymentProvider>> {
        let active = self.gateways.sites.get(site)?;
        if !active.iter().any(|name| name == handle) {
            return None;
        }
        self.payment_provider(handle)
    }

    pub(crate) fn payment_return_path(&self, site: &str) -> &str {
        self.gateways
            .return_paths
            .get(site)
            .map_or("/", String::as_str)
    }

    /// Check the exact offer outside the placement transaction. A provider failure only
    /// rules out that provider. An explicit choice can never fall back to another one.
    pub(crate) async fn select_gateway(
        &self,
        site: &str,
        amount: Amount,
        choice: Option<&str>,
    ) -> Result<Option<String>, Error> {
        if amount.minor == 0 && choice.is_none() {
            return Ok(None);
        }
        if amount.minor <= 0 || laravel::db::in_transaction().map_err(errors::internal)? {
            return Err(unavailable());
        }
        let handles = self.gateways.sites.get(site).ok_or_else(unavailable)?;
        let providers: Vec<_> = handles
            .iter()
            .filter(|handle| choice.is_none_or(|selected| selected == handle.as_str()))
            .filter_map(|handle| self.payment_provider(handle))
            .collect();
        let results = task::map(providers, 5, async |provider| {
            let response = task::timeout(10.seconds(), provider.available(amount)).await;
            Ok::<_, Error>(matches!(response, Ok(Ok(true))).then(|| provider.name()))
        })
        .await?;
        let available: Vec<_> = results.into_iter().flatten().collect();
        match available.as_slice() {
            [] => Err(unavailable()),
            [handle] => Ok(Some((*handle).to_owned())),
            _ => Err(errors::conflict(
                "gateway_required",
                json!({"gateways":available}),
                "Choose a payment gateway before confirming the order.",
            )),
        }
    }
}

pub(crate) fn unavailable() -> Error {
    errors::conflict(
        "payment_unavailable",
        json!({}),
        "Payment is unavailable for this order. Check the payment options and try again.",
    )
}
