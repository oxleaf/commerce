//! Reconcile stored quantities against the current site and price the corrected lines once.
//! GET returns the projection. Only a dispatched write persists the same corrections.

use laravel::str::Uuid;
use oxleaf::schema::Problem;
use oxleaf::{Error, ErrorKind};
use oxleaf_commerce_pricing::{
    Buyer, Country, Destination, Quantity, ShippingInput, ShippingOption, TaxInput, TaxLineInput,
    VariantId, calculate_tax,
};
use oxleaf_money::Currency;
use serde::Serialize;

use super::{Choices, Edit, Shop, State, refused};
use crate::access::ListScope;
use crate::catalog::db_failed;
use crate::catalog::sellable::Where;
use crate::messages::{CART_METHOD, CART_NO_PRICE, CART_STOCK, CART_UNAVAILABLE};
use crate::models::Variant;
use crate::ops::{errors, input::Change};
use crate::prices::lines::{LineInput, LinePrices, PricedLine};
use crate::shipping::quote;
use crate::tax::loader::load_tax_table;

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
pub(crate) struct CartView {
    currency: Currency,
    destination: Option<Destination>,
    shipping_method: Option<String>,
    lines: Vec<Line>,
    changes: Vec<Correction>,
    calculation: Option<Calculation>,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
struct Line {
    variant: VariantId,
    quantity: Quantity,
    unit_price: i64,
    amount: i64,
    prices_include_tax: bool,
}

impl From<&PricedLine> for Line {
    fn from(line: &PricedLine) -> Self {
        Self {
            variant: line.variant,
            quantity: line.quantity,
            unit_price: line.amount / line.quantity.get(),
            amount: line.amount,
            prices_include_tax: line.includes_tax,
        }
    }
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
#[serde(tag = "reason", rename_all = "snake_case")]
enum Correction {
    Stock { variant: Uuid, from: i64, to: i64 },
    Unavailable { variant: Uuid, from: i64, to: i64 },
    NoPrice { variant: Uuid, from: i64, to: i64 },
    ShippingMethodUnavailable,
    DestinationUnavailable,
    CurrencyUnavailable,
}

#[derive(Clone, Debug, Serialize, schemars::JsonSchema)]
struct Calculation {
    country: Country,
    method: Option<String>,
    estimated: bool,
    options: Vec<ShippingOption>,
    goods: Option<Amounts>,
    shipping: Option<Amounts>,
    total: Option<Amounts>,
    problem: Option<Problem>,
}

#[derive(Clone, Copy, Debug, Serialize, schemars::JsonSchema)]
struct Amounts {
    net: i64,
    tax: i64,
    gross: i64,
}

impl State {
    /// Apply the requested edit and normalize a previously stored choice only if it no longer
    /// applies. An explicitly requested invalid choice fails the whole operation.
    pub(super) async fn calculate(
        &mut self,
        shop: &Shop<'_>,
        edit: Option<&Edit>,
    ) -> Result<CartView, Error> {
        let mut changes = Vec::new();
        if !shop.market.currencies.contains(&self.currency) {
            self.currency = shop.market.default_currency;
            changes.push(Correction::CurrencyUnavailable);
        }
        if self
            .destination
            .as_ref()
            .is_some_and(|place| !shop.market.countries.contains(&place.country()))
        {
            self.destination = None;
            changes.push(Correction::DestinationUnavailable);
            if self.shipping_method.take().is_some() {
                changes.push(Correction::ShippingMethodUnavailable);
            }
        }
        let requested = match edit {
            Some(edit) => self.apply(edit, shop.market)?,
            None => None,
        };
        let lines = self.price_lines(shop, requested, &mut changes).await?;
        let destination = self
            .destination
            .clone()
            .or_else(|| shop.market.default_country.map(Destination::in_country));
        let calculation = if let Some(place) = destination.filter(|_| !lines.is_empty()) {
            Some(self.quote(shop, place, &lines).await?)
        } else {
            None
        };
        if self.shipping_method.is_some()
            && self.shipping_method.as_ref()
                != calculation.as_ref().and_then(|calc| calc.method.as_ref())
        {
            if matches!(
                edit,
                Some(Edit::Choices(Choices {
                    shipping_method: Change::Set(Some(_)),
                    ..
                }))
            ) {
                return Err(refused("shipping_method", CART_METHOD));
            }
            self.shipping_method = None;
            changes.push(Correction::ShippingMethodUnavailable);
        }
        Ok(CartView {
            currency: self.currency,
            destination: self.destination.clone(),
            shipping_method: self.shipping_method.clone(),
            lines: lines.iter().map(Line::from).collect(),
            changes,
            calculation,
        })
    }

    async fn price_lines(
        &mut self,
        shop: &Shop<'_>,
        requested: Option<Uuid>,
        changes: &mut Vec<Correction>,
    ) -> Result<Vec<PricedLine>, Error> {
        if self.lines.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<_> = self.lines.keys().copied().collect();
        let sellable = Where::Site(shop.site.handle()).condition(shop.settings);
        let variants = Variant::query()
            .use_write_connection()
            .filter(Variant::id.is_in(&ids) & sellable)
            .get()
            .await
            .map_err(db_failed)?;
        let variants: std::collections::HashMap<_, _> = variants
            .into_iter()
            .map(|variant| (variant.id, variant))
            .collect();
        let pricing = LinePrices::load(
            shop.settings,
            shop.market,
            self.currency,
            &ids,
            shop.now,
            &ListScope::All,
        )
        .await?;
        let mut priced = Vec::with_capacity(ids.len());
        for (index, (&id, &units)) in self.lines.iter().enumerate() {
            let from = units.get();
            let explicit = Some(id) == requested;
            let Some(variant) = variants.get(&id) else {
                if explicit {
                    return Err(refused("variant", CART_UNAVAILABLE));
                }
                changes.push(Correction::Unavailable {
                    variant: id,
                    from,
                    to: 0,
                });
                continue;
            };
            let to = variant
                .stock
                .map_or(from, |stock| from.min(i64::from(stock).max(0)));
            if to != from && explicit {
                return Err(refused("quantity", CART_STOCK));
            }
            if to == 0 {
                changes.push(Correction::Stock {
                    variant: id,
                    from,
                    to,
                });
                continue;
            }
            let line = LineInput {
                variant: VariantId(id),
                quantity: Quantity::new(to).map_err(errors::internal)?,
            };
            match pricing.price(index, line, variant) {
                Ok(price) => {
                    if to != from {
                        changes.push(Correction::Stock {
                            variant: id,
                            from,
                            to,
                        });
                    }
                    priced.push(price);
                }
                Err(error) if error.kind == ErrorKind::NotFound => {
                    if explicit {
                        return Err(refused("variant", CART_NO_PRICE));
                    }
                    changes.push(Correction::NoPrice {
                        variant: id,
                        from,
                        to: 0,
                    });
                }
                Err(error) => return Err(error),
            }
        }
        self.lines = priced
            .iter()
            .map(|line| (line.variant.0, line.quantity))
            .collect();
        Ok(priced)
    }

    async fn quote(
        &self,
        shop: &Shop<'_>,
        destination: Destination,
        lines: &[PricedLine],
    ) -> Result<Calculation, Error> {
        let country = destination.country();
        let mut options = quote::options(
            &shop.market.handle,
            self.currency,
            country,
            Some(shop.site.locale()),
            lines,
        )
        .await?;
        options.retain(|option| option.available);
        let find = |name: &String| options.iter().find(|option| option.method == *name);
        let selected = self.shipping_method.as_ref().and_then(find);
        let method = selected.or_else(|| {
            shop.market
                .preferred_shipping_methods
                .get(&country)
                .and_then(find)
        });
        let input = TaxInput {
            currency: self.currency,
            origin: shop.market.tax_origin,
            destination,
            buyer: Buyer::Consumer,
            categories: shop
                .settings
                .tax_categories()
                .iter()
                .map(|category| category.handle.clone())
                .collect(),
            lines: lines.iter().map(TaxLineInput::from).collect(),
            shipping: method.and_then(|option| {
                option.amount.map(|amount| ShippingInput {
                    amount,
                    includes_tax: option.prices_include_tax,
                })
            }),
            at: shop.now,
        };
        let mut calculation = Calculation {
            country,
            method: method.map(|option| option.method.clone()),
            estimated: self.destination.is_none() || selected.is_none(),
            options,
            goods: None,
            shipping: None,
            total: None,
            problem: None,
        };
        let table = load_tax_table().await?;
        match calculate_tax(&input, &table) {
            Ok(tax) => {
                let delivery = tax.shipping;
                calculation.goods = Some(Amounts {
                    net: tax.net - delivery.net,
                    tax: tax.tax - delivery.tax,
                    gross: tax.gross - delivery.gross,
                });
                if calculation.method.is_some() {
                    calculation.shipping = Some(Amounts {
                        net: delivery.net,
                        tax: delivery.tax,
                        gross: delivery.gross,
                    });
                    calculation.total = Some(Amounts {
                        net: tax.net,
                        tax: tax.tax,
                        gross: tax.gross,
                    });
                }
            }
            Err(error) => {
                calculation.problem = Some(crate::tax::calculate::tax_problem(&input, error)?);
            }
        }
        Ok(calculation)
    }
}
