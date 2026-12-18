//! The shipping method writes: `CreateShippingMethod`, `UpdateShippingMethod` and
//! `DeleteShippingMethod`.

use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{Country, WeightTier};
use oxleaf_money::Currency;
use serde::Deserialize;
use serde_json::json;

use super::reads::{ShippingMethodView, method_view, stored_method_view};
use super::{
    COUNTRIES, FREE_FROM, METHODS, MethodRows, RATES, handle_taken, lock_method, rows_of,
    sorted_countries, sorted_tiers, write_countries, write_free_from, write_rates,
};
use crate::catalog::{UniqueIndex, db_failed, next_version, taken_or_failed};
use crate::events::{ShippingMethodCreated, ShippingMethodDeleted, ShippingMethodUpdated};
use crate::markets::{CommerceSettings, ConfiguredMarket};
use crate::messages;
use crate::models::{ShippingMethod, ShippingMethodStatus, ShippingNames};
use crate::ops::errors::{Problems, problem};
use crate::ops::input::{Change, Handle, check_base, lost_race};
use crate::ops::{OpCx, Target, changed};

/// The handles of shipping methods.
const HANDLE_INDEX: UniqueIndex = UniqueIndex {
    postgres: "commerce_shipping_methods_handle_unique",
    sqlite: "commerce_shipping_methods.handle",
};

/// The input of `commerce_shipping_method_create`: a method such as `postnl` of one market, with a
/// handle no other method has, its name per locale, and its prices per currency.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateShippingMethod {
    pub(crate) handle: Handle,
    /// The handle of a configured market.
    pub(crate) market: String,
    /// The name by locale, at least one: `{ "en": "Pick up in store", "nl": "Afhalen in de
    /// winkel" }`. A quote shows the site's locale, else the first one given.
    pub(crate) names: ShippingNames,
    /// The carrier's name, only a name.
    pub(crate) carrier: Option<String>,
    #[serde(default = "active")]
    pub(crate) status: ShippingMethodStatus,
    /// Methods are listed by `position`, then `handle`.
    #[serde(default)]
    pub(crate) position: i32,
    /// Whether the amounts include tax.
    pub(crate) prices_include_tax: bool,
    /// The heaviest shipment in grams the method takes, at least 1; none for no maximum.
    pub(crate) max_weight_g: Option<i64>,
    /// The countries of the market the method serves; none for every one of them.
    #[serde(default)]
    pub(crate) countries: Vec<Country>,
    /// The weight tiers per currency of the market, each currency's first at 0 g: `{ "EUR": [{
    /// "min_weight_g": 0, "amount": 495 }, { "min_weight_g": 2000, "amount": 695 }] }`.
    #[serde(default)]
    pub(crate) rates: BTreeMap<Currency, Vec<WeightTier>>,
    /// Per currency of the market, the goods total from which a shipment costs nothing: `{
    /// "EUR": 10000 }`.
    #[serde(default)]
    pub(crate) free_from: BTreeMap<Currency, i64>,
}

fn active() -> ShippingMethodStatus {
    ShippingMethodStatus::Active
}

impl CreateShippingMethod {
    /// Checks the market, that the handle is free, the names, carrier, position and maximum
    /// weight, and the countries, rates and free-from amounts against the market.
    ///
    /// # Errors
    ///
    /// `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        let mut problems = Problems::default();
        let allowed = given_market(&mut problems, cx.settings, &self.market).map(Allowed::of);
        if handle_taken(&self.handle, None).await? {
            problems.add("handle", messages::HANDLE_TAKEN);
        }
        check_names(&mut problems, &self.names);
        check_carrier(&mut problems, self.carrier.as_deref());
        check_position(&mut problems, self.position);
        check_max_weight(&mut problems, self.max_weight_g);
        check_countries(&mut problems, allowed, &self.countries);
        check_rates(&mut problems, allowed, &self.rates);
        check_free_from(&mut problems, allowed, &self.free_from);
        problems.finish()
    }

    /// Stores the method at version 1, with its countries, rates and free-from amounts.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<ShippingMethodView>, Error> {
        self.validate(cx).await?;
        let method = laravel::model::create!(ShippingMethod {
            handle: self.handle.to_string(),
            market: self.market,
            names: self.names,
            carrier: self.carrier,
            status: self.status,
            position: self.position,
            prices_include_tax: self.prices_include_tax,
            max_weight_g: self.max_weight_g,
            version: 1,
            created_at: cx.now,
            updated_at: cx.now,
            updated_by_kind: cx.updated_by_kind().to_owned(),
            updated_by_id: cx.updated_by_id(),
        })
        .await
        .map_err(taken_or_failed(
            HANDLE_INDEX,
            "handle",
            messages::HANDLE_TAKEN,
        ))?;
        let id = method.id;
        let rows = MethodRows {
            countries: sorted_countries(self.countries),
            rates: sorted_tiers(self.rates),
            free_from: self.free_from,
        };
        write_countries(id, &rows.countries).await?;
        write_rates(id, &rows.rates).await?;
        write_free_from(id, &rows.free_from).await?;
        let view = method_view(method, rows)?;
        let label = view.handle.clone();
        let event = ShippingMethodCreated {
            meta: cx.event_meta(),
            shipping_method: id,
        };
        Ok(changed(
            view,
            Target::ShippingMethod,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }
}

/// The input of `commerce_shipping_method_update`: the fields to change. A field left out keeps
/// its value; `carrier` and `max_weight_g` set to `null` are cleared. The countries, rates and
/// free-from amounts each replace the stored ones as a whole. A new market checks the stored
/// countries and currencies, where the input does not replace them, against that market.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateShippingMethod {
    pub(crate) shipping_method: Uuid,
    pub(crate) base_version: Version,
    pub(crate) handle: Option<Handle>,
    /// The handle of a configured market.
    pub(crate) market: Option<String>,
    /// The name by locale, at least one, as it should be.
    pub(crate) names: Option<ShippingNames>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) carrier: Change<String>,
    pub(crate) status: Option<ShippingMethodStatus>,
    pub(crate) position: Option<i32>,
    pub(crate) prices_include_tax: Option<bool>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) max_weight_g: Change<i64>,
    /// The countries of the market the method serves, as they should be; `[]` for every one.
    pub(crate) countries: Option<Vec<Country>>,
    /// The weight tiers per currency, as they should be.
    pub(crate) rates: Option<BTreeMap<Currency, Vec<WeightTier>>>,
    /// The free-from amounts per currency, as they should be.
    pub(crate) free_from: Option<BTreeMap<Currency, i64>>,
}

/// What an [`UpdateShippingMethod`] found valid: the stored method, locked, and its rows.
struct MethodPlan {
    stored: ShippingMethod,
    rows: MethodRows,
}

impl UpdateShippingMethod {
    /// Checks the method, its version and the fields given: the market, that the new handle is
    /// free, the names, carrier, position and maximum weight, and the countries, rates and
    /// free-from amounts against the method's market.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        self.check(cx.settings).await.map(drop)
    }

    /// Writes the fields that differ from the stored ones, at the next version. Nothing changes
    /// when all are as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<ShippingMethodView>, Error> {
        let MethodPlan { stored, rows } = self.check(cx.settings).await?;
        let id = stored.id;
        let mut changes: Vec<&str> = Vec::new();
        self.write_columns(&stored, &mut changes).await?;
        self.write_rows(id, &rows, &mut changes).await?;
        if changes.is_empty() {
            return Ok(Outcome::unchanged(method_view(stored, rows)?));
        }
        let written = db::table(METHODS)
            .filter(col("id").eq(id) & col("version").eq(stored.version))
            .update(values! {
                version: next_version(stored.version)?,
                updated_at: cx.now,
                updated_by_kind: cx.updated_by_kind(),
                updated_by_id: cx.updated_by_id(),
            })
            .await
            .map_err(db_failed)?;
        if written == 0 {
            return Err(lost_race(METHODS, "shipping_method", id, self.base_version).await);
        }
        let view = stored_method_view(id).await?;
        let label = view.handle.clone();
        let event = ShippingMethodUpdated {
            meta: cx.event_meta(),
            shipping_method: id,
        };
        Ok(changed(
            view,
            Target::ShippingMethod,
            Some(id),
            label,
            json!({ "changed": changes }),
            event,
        ))
    }

    /// Writes the method's own columns that the input gives and that differ from `stored`,
    /// adding each to `changes`.
    async fn write_columns(
        &self,
        stored: &ShippingMethod,
        changes: &mut Vec<&'static str>,
    ) -> Result<(), Error> {
        let id = stored.id;
        let row =
            || db::table(METHODS).filter(col("id").eq(id) & col("version").eq(stored.version));
        if let Some(handle) = self
            .handle
            .as_ref()
            .filter(|handle| ***handle != stored.handle)
        {
            changes.push("handle");
            row()
                .update(values! { handle: handle.to_string() })
                .await
                .map_err(taken_or_failed(
                    HANDLE_INDEX,
                    "handle",
                    messages::HANDLE_TAKEN,
                ))?;
        }
        if let Some(market) = self
            .market
            .as_ref()
            .filter(|market| **market != stored.market)
        {
            changes.push("market");
            row()
                .update(values! { market: market.as_str() })
                .await
                .map_err(db_failed)?;
        }
        if let Some(names) = self.names.as_ref().filter(|names| **names != stored.names) {
            changes.push("names");
            row()
                .update(values! { names: db::Json(names.clone()) })
                .await
                .map_err(db_failed)?;
        }
        if let Change::Set(carrier) = &self.carrier
            && *carrier != stored.carrier
        {
            changes.push("carrier");
            row()
                .update(values! { carrier: carrier.as_deref() })
                .await
                .map_err(db_failed)?;
        }
        if let Some(status) = self.status.filter(|status| *status != stored.status) {
            changes.push("status");
            row()
                .update(values! { status: status })
                .await
                .map_err(db_failed)?;
        }
        if let Some(position) = self
            .position
            .filter(|position| *position != stored.position)
        {
            changes.push("position");
            row()
                .update(values! { position: position })
                .await
                .map_err(db_failed)?;
        }
        if let Some(include) = self
            .prices_include_tax
            .filter(|include| *include != stored.prices_include_tax)
        {
            changes.push("prices_include_tax");
            row()
                .update(values! { prices_include_tax: include })
                .await
                .map_err(db_failed)?;
        }
        if let Change::Set(max_weight_g) = self.max_weight_g
            && max_weight_g != stored.max_weight_g
        {
            changes.push("max_weight_g");
            row()
                .update(values! { max_weight_g: max_weight_g })
                .await
                .map_err(db_failed)?;
        }
        Ok(())
    }

    /// Replaces the countries, rates and free-from amounts that the input gives and that differ
    /// from the stored `rows`, adding each to `changes`.
    async fn write_rows(
        &self,
        id: Uuid,
        rows: &MethodRows,
        changes: &mut Vec<&'static str>,
    ) -> Result<(), Error> {
        if let Some(countries) = self
            .countries
            .clone()
            .map(sorted_countries)
            .filter(|countries| *countries != rows.countries)
        {
            changes.push("countries");
            write_countries(id, &countries).await?;
        }
        if let Some(rates) = self
            .rates
            .clone()
            .map(sorted_tiers)
            .filter(|rates| *rates != rows.rates)
        {
            changes.push("rates");
            write_rates(id, &rates).await?;
        }
        if let Some(free_from) = self
            .free_from
            .as_ref()
            .filter(|free_from| **free_from != rows.free_from)
        {
            changes.push("free_from");
            write_free_from(id, free_from).await?;
        }
        Ok(())
    }

    async fn check(&self, settings: &CommerceSettings) -> Result<MethodPlan, Error> {
        let stored = lock_method(self.shipping_method).await?;
        check_base("shipping_method", self.base_version, &stored)?;
        let rows = rows_of(&[stored.id])
            .await?
            .remove(&stored.id)
            .unwrap_or_default();
        let mut problems = Problems::default();
        // A market the input names must be configured; the stored one may have been removed from
        // the configuration since, and then no country or currency is one of its own.
        let allowed = match &self.market {
            Some(market) => given_market(&mut problems, settings, market).map(Allowed::of),
            None => Some(
                settings
                    .market(&stored.market)
                    .map_or(Allowed::NOTHING, Allowed::of),
            ),
        };
        if let Some(handle) = &self.handle
            && handle_taken(handle, Some(stored.id)).await?
        {
            problems.add("handle", messages::HANDLE_TAKEN);
        }
        if let Some(names) = &self.names {
            check_names(&mut problems, names);
        }
        if let Change::Set(carrier) = &self.carrier {
            check_carrier(&mut problems, carrier.as_deref());
        }
        if let Some(position) = self.position {
            check_position(&mut problems, position);
        }
        if let Change::Set(max_weight_g) = self.max_weight_g {
            check_max_weight(&mut problems, max_weight_g);
        }
        // A new market checks the stored rows the input keeps as well.
        let moves = self
            .market
            .as_ref()
            .is_some_and(|market| *market != stored.market);
        let countries = self
            .countries
            .as_ref()
            .or_else(|| moves.then_some(&rows.countries));
        let rates = self.rates.as_ref().or_else(|| moves.then_some(&rows.rates));
        let free_from = self
            .free_from
            .as_ref()
            .or_else(|| moves.then_some(&rows.free_from));
        if let Some(countries) = countries {
            check_countries(&mut problems, allowed, countries);
        }
        if let Some(rates) = rates {
            check_rates(&mut problems, allowed, rates);
        }
        if let Some(free_from) = free_from {
            check_free_from(&mut problems, allowed, free_from);
        }
        problems.finish()?;
        Ok(MethodPlan { stored, rows })
    }
}

/// The input of `commerce_shipping_method_delete`. The method's countries, rates and free-from
/// amounts go with it; orders keep the shipping they were placed with, so nothing else refers to
/// them.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteShippingMethod {
    pub(crate) shipping_method: Uuid,
    pub(crate) base_version: Version,
}

impl DeleteShippingMethod {
    /// Checks the method and its version.
    ///
    /// # Errors
    ///
    /// `NotFound`, then `StaleVersion`.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Deletes the method with its countries, rates and free-from amounts.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<ShippingMethodView>, Error> {
        let method = self.check().await?;
        let id = method.id;
        let rows = rows_of(&[id]).await?.remove(&id).unwrap_or_default();
        for table in [COUNTRIES, RATES, FREE_FROM] {
            db::table(table)
                .filter(col("method_id").eq(id))
                .delete()
                .await
                .map_err(db_failed)?;
        }
        let deleted = db::table(METHODS)
            .filter(col("id").eq(id) & col("version").eq(method.version))
            .delete()
            .await
            .map_err(db_failed)?;
        if deleted == 0 {
            return Err(lost_race(METHODS, "shipping_method", id, self.base_version).await);
        }
        let view = method_view(method, rows)?;
        let label = view.handle.clone();
        let event = ShippingMethodDeleted {
            meta: cx.event_meta(),
            shipping_method: id,
        };
        Ok(changed(
            view,
            Target::ShippingMethod,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }

    async fn check(&self) -> Result<ShippingMethod, Error> {
        let method = lock_method(self.shipping_method).await?;
        check_base("shipping_method", self.base_version, &method)?;
        Ok(method)
    }
}

/// The configured market `handle` the input names, or `None` with `market` /
/// `commerce.shippingMethod.market.unknown`.
fn given_market<'a>(
    problems: &mut Problems,
    settings: &'a CommerceSettings,
    handle: &str,
) -> Option<&'a ConfiguredMarket> {
    let market = settings.market(handle);
    if market.is_none() {
        problems.add("market", messages::SHIPPING_METHOD_MARKET_UNKNOWN);
    }
    market
}

/// The countries and currencies of a method's market, which its own must be among.
#[derive(Clone, Copy)]
struct Allowed<'a> {
    countries: &'a [Country],
    currencies: &'a [Currency],
}

impl<'a> Allowed<'a> {
    /// What a market the configuration no longer has allows: no country and no currency.
    const NOTHING: Allowed<'static> = Allowed {
        countries: &[],
        currencies: &[],
    };

    /// What the configured market `market` allows.
    fn of(market: &'a ConfiguredMarket) -> Self {
        Allowed {
            countries: &market.countries,
            currencies: &market.currencies,
        }
    }
}

/// `names` / `validation.required` without any name, and `names.<locale>` /
/// `validation.required` for a text that is empty or only white space.
fn check_names(problems: &mut Problems, names: &ShippingNames) {
    if names.iter().next().is_none() {
        problems.add("names", "validation.required");
    }
    for (locale, text) in names.iter() {
        if text.trim().is_empty() {
            problems.add(format!("names.{locale}"), "validation.required");
        }
    }
}

/// `carrier` / `validation.required` for a carrier that is empty or only white space; leave it
/// out for none.
fn check_carrier(problems: &mut Problems, carrier: Option<&str>) {
    if carrier.is_some_and(|carrier| carrier.trim().is_empty()) {
        problems.add("carrier", "validation.required");
    }
}

/// `position` / `validation.intMin` with `min: 0` below 0.
fn check_position(problems: &mut Problems, position: i32) {
    if position < 0 {
        problems.push(problem("position", "validation.intMin").with("min", 0_i64));
    }
}

/// `max_weight_g` / `validation.intMin` with `min: 1` below 1.
fn check_max_weight(problems: &mut Problems, max_weight_g: Option<i64>) {
    if max_weight_g.is_some_and(|max| max < 1) {
        problems.push(problem("max_weight_g", "validation.intMin").with("min", 1_i64));
    }
}

/// Each country at most once (`countries.<i>` / `validation.duplicate`) and, unless the market
/// is unknown (`None`), one of its own (`countries.<i>` /
/// `commerce.shippingMethod.country.notInMarket`).
fn check_countries(problems: &mut Problems, allowed: Option<Allowed<'_>>, countries: &[Country]) {
    let mut seen = BTreeSet::new();
    for (index, country) in countries.iter().enumerate() {
        let path = format!("countries.{index}");
        if !seen.insert(country) {
            problems.add(path, "validation.duplicate");
        } else if allowed.is_some_and(|allowed| !allowed.countries.contains(country)) {
            problems.add(path, messages::SHIPPING_METHOD_COUNTRY_NOT_IN_MARKET);
        }
    }
}

/// Unless the market is unknown (`None`), each currency one of its own (`rates.<CUR>` /
/// `commerce.shippingMethod.currency.notInMarket`); and the tiers of [`check_tiers`].
fn check_rates(
    problems: &mut Problems,
    allowed: Option<Allowed<'_>>,
    rates: &BTreeMap<Currency, Vec<WeightTier>>,
) {
    for currency in rates.keys() {
        if allowed.is_some_and(|allowed| !allowed.currencies.contains(currency)) {
            problems.add(
                format!("rates.{}", currency.code()),
                messages::SHIPPING_METHOD_CURRENCY_NOT_IN_MARKET,
            );
        }
    }
    check_tiers(problems, rates);
}

/// Each currency's tiers: one at 0 g, so an empty list too is refused (`rates.<CUR>` /
/// `commerce.shippingMethod.rates.noBase`); each weight at least 0 and named once
/// (`rates.<CUR>.<i>.min_weight_g` / `validation.intMin` with `min: 0`, or
/// `validation.duplicate`); each amount at least 0 (`rates.<CUR>.<i>.amount` /
/// `validation.intMin` with `min: 0`).
fn check_tiers(problems: &mut Problems, rates: &BTreeMap<Currency, Vec<WeightTier>>) {
    for (currency, tiers) in rates {
        let path = format!("rates.{}", currency.code());
        if !tiers.iter().any(|tier| tier.min_weight_g == 0) {
            problems.add(path.clone(), messages::SHIPPING_METHOD_RATES_NO_BASE);
        }
        let mut weights = BTreeSet::new();
        for (index, tier) in tiers.iter().enumerate() {
            let weight = format!("{path}.{index}.min_weight_g");
            if tier.min_weight_g < 0 {
                problems.push(problem(weight, "validation.intMin").with("min", 0_i64));
            } else if !weights.insert(tier.min_weight_g) {
                problems.add(weight, "validation.duplicate");
            }
            if tier.amount < 0 {
                problems.push(
                    problem(format!("{path}.{index}.amount"), "validation.intMin")
                        .with("min", 0_i64),
                );
            }
        }
    }
}

/// Unless the market is unknown (`None`), each currency one of its own (`free_from.<CUR>` /
/// `commerce.shippingMethod.currency.notInMarket`); and each amount at least 0 (`free_from.<CUR>`
/// / `validation.intMin` with `min: 0`).
fn check_free_from(
    problems: &mut Problems,
    allowed: Option<Allowed<'_>>,
    free_from: &BTreeMap<Currency, i64>,
) {
    for currency in free_from.keys() {
        if allowed.is_some_and(|allowed| !allowed.currencies.contains(currency)) {
            problems.add(
                format!("free_from.{}", currency.code()),
                messages::SHIPPING_METHOD_CURRENCY_NOT_IN_MARKET,
            );
        }
    }
    for (currency, amount) in free_from {
        if *amount < 0 {
            problems.push(
                problem(
                    format!("free_from.{}", currency.code()),
                    "validation.intMin",
                )
                .with("min", 0_i64),
            );
        }
    }
}
