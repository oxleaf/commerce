//! The price list writes (spec `catalog.md` 7 and 11): `CreatePriceList`, `UpdatePriceList` and
//! `DeletePriceList`.

use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::action::{ContentEvent, Outcome};
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{CompanyId, CustomerGroupId, PriceListId};
use oxleaf_money::Currency;
use serde::Deserialize;
use serde_json::json;

use super::{
    Offer, OfferedCurrency, PriceListView, canonical, check_offer, company_exists, currencies_of,
    find_list, handle_taken, list_view, lock_list, markets_of, stored_currency,
};
use crate::catalog::{UniqueIndex, db_failed, next_version, taken_or_failed};
use crate::customers::{check_name, group_exists};
use crate::messages;
use crate::models::{CurrencyMode, PriceList, PriceListKind, PriceListStatus};
use crate::ops::errors::{self, Problems};
use crate::ops::input::{Change, Handle, WireTime, check_base, lost_race};

/// The table of price lists.
const LISTS: &str = "commerce_price_lists";

/// The handles of price lists.
const HANDLE_INDEX: UniqueIndex = UniqueIndex {
    postgres: "commerce_price_lists_handle_unique",
    sqlite: "commerce_price_lists.handle",
};
use crate::events::{PriceListCreated, PriceListDeleted, PriceListUpdated};
use crate::ops::{OpCx, Target, changed};

/// The input of `commerce_price_list_create`: a list for everyone (`default`), for one customer
/// group (`group`, with `customer_group`) or for one company (`company`, with `company`), with
/// prices in `base_currency` for the `markets`, and the other `currencies` it offers by code.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreatePriceList {
    pub(crate) handle: Handle,
    pub(crate) name: String,
    pub(crate) kind: PriceListKind,
    pub(crate) customer_group: Option<CustomerGroupId>,
    pub(crate) company: Option<CompanyId>,
    pub(crate) base_currency: Currency,
    pub(crate) prices_include_tax: bool,
    #[serde(default)]
    pub(crate) priority: i32,
    #[serde(default = "active")]
    pub(crate) status: PriceListStatus,
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) starts_at: Option<Timestamp>,
    #[schemars(with = "Option<WireTime>")]
    #[serde(default, deserialize_with = "crate::ops::time::deserialize_option")]
    pub(crate) ends_at: Option<Timestamp>,
    /// The market handles it prices for, at least one: `["eu"]`.
    pub(crate) markets: Vec<String>,
    /// The currencies it offers beside the base currency, by code: `{ "USD": { "mode":
    /// "derived", "rounding": { "kind": "ending", "modulus": 100, "remainder": 99 } } }`; a
    /// `fixed` currency takes its own prices.
    #[serde(default)]
    pub(crate) currencies: BTreeMap<Currency, OfferedCurrency>,
}

fn active() -> PriceListStatus {
    PriceListStatus::Active
}

impl CreatePriceList {
    /// Checks the input against spec 7.1 and 7.2.
    ///
    /// # Errors
    ///
    /// `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        let mut problems = Problems::default();
        check_name(&mut problems, "name", &self.name);
        if handle_taken(&self.handle, None).await? {
            problems.add("handle", messages::HANDLE_TAKEN);
        }
        self.check_audience(&mut problems).await?;
        let offer = Offer {
            markets: &self.markets,
            base_currency: self.base_currency,
            currencies: &self.currencies,
            starts_at: self.starts_at,
            ends_at: self.ends_at,
        };
        check_offer(&mut problems, cx.settings, &offer);
        problems.finish()
    }

    /// Spec 7.1: `customer_group` is set exactly for a `group` list and `company` exactly for a
    /// `company` list, and each names a record that exists.
    async fn check_audience(&self, problems: &mut Problems) -> Result<(), Error> {
        let (wants_group, wants_company) = match self.kind {
            PriceListKind::Default => (false, false),
            PriceListKind::Group => (true, false),
            PriceListKind::Company => (false, true),
        };
        match (self.customer_group, wants_group) {
            (None, true) => problems.add("customer_group", "validation.required"),
            (Some(_), false) => problems.add("customer_group", messages::PRICE_LIST_NOT_FOR_KIND),
            (Some(group), true) if !group_exists(group.0).await? => {
                problems.add("customer_group", messages::CUSTOMER_GROUP_UNKNOWN);
            }
            _ => {}
        }
        match (self.company, wants_company) {
            (None, true) => problems.add("company", "validation.required"),
            (Some(_), false) => problems.add("company", messages::PRICE_LIST_NOT_FOR_KIND),
            (Some(company), true) if !company_exists(company.0).await? => {
                problems.add("company", messages::COMPANY_UNKNOWN);
            }
            _ => {}
        }
        Ok(())
    }

    /// Stores the list at version 1 with its markets and currencies.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<PriceListView>, Error> {
        self.validate(cx).await?;
        let list = laravel::model::create!(PriceList {
            handle: self.handle.to_string(),
            name: self.name,
            kind: self.kind,
            customer_group_id: self.customer_group.map(|group| group.0),
            company_id: self.company.map(|company| company.0),
            base_currency: self.base_currency.code(),
            prices_include_tax: self.prices_include_tax,
            priority: self.priority,
            status: self.status,
            starts_at: self.starts_at,
            ends_at: self.ends_at,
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
        let id = list.id;
        write_markets(id, &self.markets).await?;
        write_currencies(id, &self.currencies).await?;
        let view = list_view(list).await?;
        let event = PriceListCreated {
            meta: cx.event_meta(),
            price_list: view.id,
        };
        Ok(list_changed(view, json!({}), event))
    }
}

/// The outcome of a change of the list `view`, audited under its handle, that emits `event`.
fn list_changed(
    view: PriceListView,
    details: serde_json::Value,
    event: impl ContentEvent,
) -> Outcome<PriceListView> {
    let id = view.id.0;
    let label = view.handle.clone();
    changed(view, Target::PriceList, Some(id), label, details, event)
}

/// Stores `markets` as the markets of the list `id`, in place of the stored ones.
async fn write_markets(id: Uuid, markets: &[String]) -> Result<(), Error> {
    db::table("commerce_price_list_markets")
        .filter(col("price_list_id").eq(id))
        .delete()
        .await
        .map_err(db_failed)?;
    for market in markets {
        db::table("commerce_price_list_markets")
            .insert(values! { price_list_id: id, market: market.as_str() })
            .await
            .map_err(db_failed)?;
    }
    Ok(())
}

/// Stores `currencies` as the offered currencies of the list `id`, in place of the stored ones.
async fn write_currencies(
    id: Uuid,
    currencies: &BTreeMap<Currency, OfferedCurrency>,
) -> Result<(), Error> {
    db::table("commerce_price_list_currencies")
        .filter(col("price_list_id").eq(id))
        .delete()
        .await
        .map_err(db_failed)?;
    for (currency, offered) in currencies {
        let rounding = serde_json::to_value(offered.rounding).map_err(errors::internal)?;
        db::table("commerce_price_list_currencies")
            .insert(values! {
                price_list_id: id,
                currency: currency.code(),
                mode: offered.mode,
                margin: offered.margin.map(canonical),
                rounding: db::Value::json(rounding),
            })
            .await
            .map_err(db_failed)?;
    }
    Ok(())
}

/// The input of `commerce_price_list_update`. A list's kind, audience and base currency are fixed
/// once it is created; every other field left out keeps its value. `markets` and `currencies`
/// replace the stored ones as a whole, and `null` clears `starts_at` or `ends_at`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdatePriceList {
    pub(crate) price_list: PriceListId,
    pub(crate) base_version: Version,
    pub(crate) handle: Option<Handle>,
    pub(crate) name: Option<String>,
    pub(crate) prices_include_tax: Option<bool>,
    pub(crate) priority: Option<i32>,
    pub(crate) status: Option<PriceListStatus>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    #[schemars(with = "Option<WireTime>")]
    #[serde(deserialize_with = "crate::ops::time::deserialize_change")]
    pub(crate) starts_at: Change<Timestamp>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    #[schemars(with = "Option<WireTime>")]
    #[serde(deserialize_with = "crate::ops::time::deserialize_change")]
    pub(crate) ends_at: Change<Timestamp>,
    /// The market handles it prices for, as they should be: `["eu"]`.
    pub(crate) markets: Option<Vec<String>>,
    /// The currencies it offers beside the base currency, as they should be, by code: `{ "USD":
    /// { "mode": "derived", "rounding": { "kind": "ending", "modulus": 100, "remainder": 99 } } }`.
    pub(crate) currencies: Option<BTreeMap<Currency, OfferedCurrency>>,
}

/// A stored list with the markets and currencies it has after an update.
struct Updated {
    list: PriceList,
    markets: Vec<String>,
    stored_markets: Vec<String>,
    currencies: BTreeMap<Currency, OfferedCurrency>,
    stored_currencies: BTreeMap<Currency, OfferedCurrency>,
    starts_at: Option<Timestamp>,
    ends_at: Option<Timestamp>,
}

impl UpdatePriceList {
    /// Checks the list, its version and the list the update leaves.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `ValidationFailed` with the problems of
    /// [`CreatePriceList::validate`] on the list as updated, then `Conflict` with the reason
    /// `currency_has_prices` when a currency with stored prices would no longer be the base
    /// currency or a `fixed` one.
    pub(crate) async fn validate(&self, cx: &OpCx<'_>) -> Result<(), Error> {
        self.check(cx).await.map(drop)
    }

    /// Writes the fields that differ from the stored ones, at the next version. Nothing changes
    /// when every field is as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<PriceListView>, Error> {
        let updated = self.check(cx).await?;
        let list = &updated.list;
        let id = list.id;
        let row = || {
            db::table("commerce_price_lists")
                .filter(col("id").eq(id) & col("version").eq(list.version))
        };
        let mut changes = Vec::new();
        if let Some(handle) = self
            .handle
            .as_deref()
            .filter(|handle| *handle != list.handle)
        {
            changes.push("handle");
            row()
                .update(values! { handle: handle })
                .await
                .map_err(taken_or_failed(
                    HANDLE_INDEX,
                    "handle",
                    messages::HANDLE_TAKEN,
                ))?;
        }
        if let Some(name) = self.name.as_deref().filter(|name| *name != list.name) {
            changes.push("name");
            row()
                .update(values! { name: name })
                .await
                .map_err(db_failed)?;
        }
        if let Some(include) = self
            .prices_include_tax
            .filter(|include| *include != list.prices_include_tax)
        {
            changes.push("prices_include_tax");
            row()
                .update(values! { prices_include_tax: include })
                .await
                .map_err(db_failed)?;
        }
        if let Some(priority) = self.priority.filter(|priority| *priority != list.priority) {
            changes.push("priority");
            row()
                .update(values! { priority: priority })
                .await
                .map_err(db_failed)?;
        }
        if let Some(status) = self.status.filter(|status| *status != list.status) {
            changes.push("status");
            row()
                .update(values! { status: status })
                .await
                .map_err(db_failed)?;
        }
        if updated.starts_at != list.starts_at {
            changes.push("starts_at");
            row()
                .update(values! { starts_at: updated.starts_at })
                .await
                .map_err(db_failed)?;
        }
        if updated.ends_at != list.ends_at {
            changes.push("ends_at");
            row()
                .update(values! { ends_at: updated.ends_at })
                .await
                .map_err(db_failed)?;
        }
        if updated.markets != updated.stored_markets {
            changes.push("markets");
            write_markets(id, &updated.markets).await?;
        }
        if updated.currencies != updated.stored_currencies {
            changes.push("currencies");
            write_currencies(id, &updated.currencies).await?;
        }
        if changes.is_empty() {
            return Ok(Outcome::unchanged(list_view(updated.list).await?));
        }
        let written = row()
            .update(values! { version: next_version(list.version)?, updated_at: cx.now, updated_by_kind: cx.updated_by_kind(), updated_by_id: cx.updated_by_id() })
            .await
            .map_err(db_failed)?;
        if written == 0 {
            return Err(lost_race(LISTS, "price_list", id, self.base_version).await);
        }
        let view = list_view(find_list(id).await?).await?;
        let event = PriceListUpdated {
            meta: cx.event_meta(),
            price_list: view.id,
        };
        Ok(list_changed(view, json!({ "changed": changes }), event))
    }

    async fn check(&self, cx: &OpCx<'_>) -> Result<Updated, Error> {
        let list = lock_list(self.price_list.0).await?;
        check_base("price_list", self.base_version, &list)?;
        let mut problems = Problems::default();
        if let Some(name) = &self.name {
            check_name(&mut problems, "name", name);
        }
        if let Some(handle) = &self.handle
            && handle_taken(handle, Some(list.id)).await?
        {
            problems.add("handle", messages::HANDLE_TAKEN);
        }
        let stored_markets = markets_of(list.id).await?;
        let stored_currencies = currencies_of(list.id).await?;
        let mut markets = self
            .markets
            .clone()
            .unwrap_or_else(|| stored_markets.clone());
        let currencies = self
            .currencies
            .clone()
            .unwrap_or_else(|| stored_currencies.clone());
        let starts_at = updated_time(self.starts_at, list.starts_at);
        let ends_at = updated_time(self.ends_at, list.ends_at);
        let base_currency = stored_currency(&list.base_currency)?;
        let offer = Offer {
            markets: &markets,
            base_currency,
            currencies: &currencies,
            starts_at,
            ends_at,
        };
        check_offer(&mut problems, cx.settings, &offer);
        problems.finish()?;
        let stranded: Vec<&str> = priced_currencies(list.id)
            .await?
            .into_iter()
            .filter(|currency| {
                *currency != base_currency
                    && currencies.get(currency).map(|offered| offered.mode)
                        != Some(CurrencyMode::Fixed)
            })
            .map(|currency| currency.code())
            .collect();
        if !stranded.is_empty() {
            return Err(errors::conflict(
                "currency_has_prices",
                json!({ "currencies": stranded }),
                format!(
                    "The price list has prices in {}. Remove them with SetPrices first.",
                    stranded.join(", ")
                ),
            ));
        }
        markets.sort();
        Ok(Updated {
            list,
            markets,
            stored_markets,
            currencies,
            stored_currencies,
            starts_at,
            ends_at,
        })
    }
}

/// The time an update leaves: the stored one when the field is left out.
fn updated_time(change: Change<Timestamp>, stored: Option<Timestamp>) -> Option<Timestamp> {
    match change {
        Change::Keep => stored,
        Change::Set(time) => time,
    }
}

/// The currencies the list `id` has stored prices in, in code order.
async fn priced_currencies(id: Uuid) -> Result<BTreeSet<Currency>, Error> {
    let codes: Vec<String> = db::table("commerce_prices")
        .use_write_connection()
        .select(["currency"])
        .filter(col("price_list_id").eq(id))
        .distinct()
        .get()
        .await
        .map_err(db_failed)?;
    codes.iter().map(|code| stored_currency(code)).collect()
}

/// The input of `commerce_price_list_delete`. The list's markets, currencies and prices go with it.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeletePriceList {
    pub(crate) price_list: PriceListId,
    pub(crate) base_version: Version,
}

impl DeletePriceList {
    /// Checks the list and its version.
    ///
    /// # Errors
    ///
    /// `NotFound`, then `StaleVersion`.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Deletes the list. Its markets, currencies and prices go with it through the foreign keys
    /// of their tables, which cascade on delete.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<PriceListView>, Error> {
        let list = self.check().await?;
        let id = list.id;
        let version = list.version;
        let view = list_view(list).await?;
        let deleted = db::table("commerce_price_lists")
            .filter(col("id").eq(id) & col("version").eq(version))
            .delete()
            .await
            .map_err(db_failed)?;
        if deleted == 0 {
            return Err(lost_race(LISTS, "price_list", id, self.base_version).await);
        }
        let event = PriceListDeleted {
            meta: cx.event_meta(),
            price_list: view.id,
        };
        Ok(list_changed(view, json!({}), event))
    }

    async fn check(&self) -> Result<PriceList, Error> {
        let list = lock_list(self.price_list.0).await?;
        check_base("price_list", self.base_version, &list)?;
        Ok(list)
    }
}
