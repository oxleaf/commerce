//! The cart keeps only a guest's choices. Both the visitor and the management operations use
//! the same edit and live calculation, with persistence confined to the actions.

pub(crate) mod actions;
mod calculate;
pub(crate) mod checkout;
pub(crate) mod reads;
pub(crate) mod storage;

use std::collections::BTreeMap;

use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::site::Site;
use oxleaf_commerce_pricing::{Destination, Quantity, VariantId};
use oxleaf_money::Currency;
use serde::Deserialize;

use crate::markets::{CommerceSettings, ConfiguredMarket};
use crate::messages::{CART_CURRENCY, SHIPPING_COUNTRY_NOT_IN_MARKET};
use crate::ops::errors::{self, problem};
use crate::ops::input::Change;
use crate::prices::lines::LineInput;

pub(crate) use calculate::CartView;

/// The inputs for pricing on the current site, fixed for the duration of a request.
struct Shop<'a> {
    settings: &'a CommerceSettings,
    market: &'a ConfiguredMarket,
    site: &'a Site,
    now: Timestamp,
}

impl<'a> Shop<'a> {
    fn new(settings: &'a CommerceSettings, site: &'a Site, now: Timestamp) -> Result<Self, Error> {
        let market = settings
            .market_of_site(site.handle())
            .ok_or_else(|| errors::not_found("market", site.handle()))?;
        Ok(Self {
            settings,
            market,
            site,
            now,
        })
    }
}

/// Selections only. Defaults used in an estimate never enter the stored cart.
#[derive(Clone, Debug, PartialEq, Eq)]
struct State {
    currency: Currency,
    destination: Option<Destination>,
    shipping_method: Option<String>,
    lines: BTreeMap<Uuid, Quantity>,
}

#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Choices {
    #[serde(default)]
    currency: Change<Currency>,
    #[serde(default, deserialize_with = "destination_choice")]
    #[schemars(with = "Option<Destination>", extend("x-oxleaf-nullable" = true))]
    destination: Change<Destination>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    shipping_method: Change<String>,
}

/// Serde also accepts positional arrays for structs. Both guest and management edits
/// require named fields, including inside the destination.
fn destination_choice<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<Change<Destination>, D::Error> {
    let place = Option::<serde_json::Map<String, serde_json::Value>>::deserialize(input)?;
    let Some(place) =
        place.filter(|fields| fields.get("country").is_some_and(|value| !value.is_null()))
    else {
        return Ok(Change::Set(None));
    };
    let destination = serde_json::from_value(serde_json::Value::Object(place))
        .map_err(serde::de::Error::custom)?;
    Ok(Change::Set(Some(destination)))
}

/// The edits available to both a visitor and an authorized manager.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Edit {
    Add(LineInput),
    Set {
        variant: VariantId,
        quantity: Quantity,
    },
    Remove {
        variant: VariantId,
    },
    Choices(Choices),
}

impl State {
    fn empty(market: &ConfiguredMarket) -> Self {
        Self {
            currency: market.default_currency,
            destination: None,
            shipping_method: None,
            lines: BTreeMap::new(),
        }
    }

    /// Return the line the caller explicitly added or set. An invalid request for this
    /// line must fail, whereas an existing line can be corrected with a notice.
    fn apply(&mut self, edit: &Edit, market: &ConfiguredMarket) -> Result<Option<Uuid>, Error> {
        match edit {
            Edit::Add(line) => {
                let id = line.variant.0;
                let units = self
                    .lines
                    .get(&id)
                    .map_or(0, |quantity| quantity.get())
                    .checked_add(line.quantity.get())
                    .ok_or_else(|| {
                        errors::invalid_input("/quantity", "range", "The quantity is too large.")
                    })?;
                self.lines
                    .insert(id, Quantity::new(units).map_err(errors::internal)?);
                Ok(Some(id))
            }
            Edit::Set { variant, quantity } => {
                let units = self
                    .lines
                    .get_mut(&variant.0)
                    .ok_or_else(|| errors::not_found("cart_line", variant.0))?;
                *units = *quantity;
                Ok(Some(variant.0))
            }
            Edit::Remove { variant } => {
                self.lines
                    .remove(&variant.0)
                    .ok_or_else(|| errors::not_found("cart_line", variant.0))?;
                Ok(None)
            }
            Edit::Choices(choices) => {
                self.choose(choices, market)?;
                Ok(None)
            }
        }
    }

    fn choose(&mut self, choices: &Choices, market: &ConfiguredMarket) -> Result<(), Error> {
        if let Change::Set(currency) = choices.currency {
            self.currency = currency
                .filter(|code| market.currencies.contains(code))
                .ok_or_else(|| refused("currency", CART_CURRENCY))?;
        }
        if let Change::Set(destination) = &choices.destination {
            let Some(place) = destination else {
                return Err(refused("destination.country", "validation.required"));
            };
            if !market.countries.contains(&place.country()) {
                return Err(refused(
                    "destination.country",
                    SHIPPING_COUNTRY_NOT_IN_MARKET,
                ));
            }
            self.destination.clone_from(destination);
        }
        if let Change::Set(method) = &choices.shipping_method {
            if method.is_some() && self.destination.is_none() {
                return Err(refused("destination.country", "validation.required"));
            }
            self.shipping_method.clone_from(method);
        }
        Ok(())
    }
}

fn refused(path: &str, key: &str) -> Error {
    errors::validation_failed(vec![problem(path, key)])
}
