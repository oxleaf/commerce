//! The price write: `SetPrices`.

use std::collections::{BTreeMap, BTreeSet};

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf_commerce_pricing::{PriceListId, Quantity, VariantId};
use oxleaf_money::Currency;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::json;

use super::{currencies_of, lock_list, stored_currency};
use crate::catalog::db_failed;
use crate::events;
use crate::messages;
use crate::models::{CurrencyMode, Price, PriceList, Variant};
use crate::ops::errors::{Problems, problem};
use crate::ops::input::{BoundedVec, Nullable};
use crate::ops::{OpCx, Target, changed};

/// The most rows one `SetPrices` takes.
pub(crate) const MAX_ROWS: usize = 500;

/// The input of `commerce_prices_set`: price rows of one list to store or remove, at most
/// [`MAX_ROWS`].
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetPrices {
    pub(crate) price_list: PriceListId,
    /// The rows to set: `[{ "variant": "<id>", "currency": "EUR", "min_quantity": 1, "amount":
    /// 4995 }, ..]`, an amount in minor units; a row with `amount` `null` removes its price, and a
    /// row without `min_quantity` is the tier from 1.
    pub(crate) prices: BoundedVec<PriceInput, MAX_ROWS>,
}

/// One row of [`SetPrices`]: the variant's unit price in `currency` from `min_quantity` on, in
/// minor units. `min_quantity` left out is 1, for a row that sets and one that removes alike.
/// `amount` must be given; `null` removes the row.
#[derive(Clone, Copy, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PriceInput {
    pub(crate) variant: VariantId,
    pub(crate) currency: Currency,
    #[serde(default = "tier_one")]
    pub(crate) min_quantity: Quantity,
    #[serde(deserialize_with = "present")]
    #[schemars(with = "Nullable<i64>")]
    pub(crate) amount: Option<i64>,
}

/// The tier a row without `min_quantity` is: from 1 unit on.
fn tier_one() -> Quantity {
    Quantity::ONE
}

/// Reads a nullable field that must be present: without `#[serde(default)]`, a field read with
/// `deserialize_with` is missing when it is left out, where a plain `Option` would be `None`.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<i64>, D::Error> {
    Option::<i64>::deserialize(deserializer)
}

/// What a `SetPrices` did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct PricesSet {
    pub(crate) price_list: PriceListId,
    /// The rows stored with a new amount.
    pub(crate) set: u64,
    /// The stored rows removed.
    pub(crate) removed: u64,
}

impl SetPrices {
    /// Checks the rows against the list and the prices they would leave.
    ///
    /// # Errors
    ///
    /// `NotFound` for a list that does not exist, then `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Stores and removes the rows. Nothing changes when every row is as stored; otherwise the
    /// outcome emits [`events::PricesSet`] with the variants and currencies of the changed rows.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<PricesSet>, Error> {
        let list = self.check().await?;
        let mut set = 0_u64;
        let mut removed = 0_u64;
        let mut variants = BTreeSet::new();
        let mut currencies = BTreeSet::new();
        for row in self.prices.iter() {
            let key = || {
                db::table("commerce_prices").filter(
                    col("price_list_id").eq(list.id)
                        & col("variant_id").eq(row.variant.0)
                        & col("currency").eq(row.currency.code())
                        & col("min_quantity").eq(row.min_quantity.get()),
                )
            };
            let stored: Option<Price> = key()
                .use_write_connection()
                .first()
                .await
                .map_err(db_failed)?;
            match (stored, row.amount) {
                (Some(stored), Some(amount)) if stored.amount == amount => continue,
                (Some(_), Some(amount)) => {
                    key()
                        .update(values! { amount: amount })
                        .await
                        .map_err(db_failed)?;
                    set += 1;
                }
                (None, Some(amount)) => {
                    insert(list.id, row, amount).await?;
                    set += 1;
                }
                (Some(_), None) => {
                    removed += key().delete().await.map_err(db_failed)?;
                }
                (None, None) => continue,
            }
            variants.insert(row.variant);
            currencies.insert(row.currency);
        }
        let output = PricesSet {
            price_list: self.price_list,
            set,
            removed,
        };
        if set == 0 && removed == 0 {
            return Ok(Outcome::unchanged(output));
        }
        let details = json!({ "set": set, "removed": removed, "currencies": currencies });
        let event = events::PricesSet {
            meta: cx.event_meta(),
            price_list: self.price_list,
            variants: variants.into_iter().collect(),
            currencies: currencies.into_iter().collect(),
        };
        Ok(changed(
            output,
            Target::PriceList,
            Some(list.id),
            list.handle,
            details,
            event,
        ))
    }
}

impl SetPrices {
    /// The list once every row is checked:
    ///
    /// - the variant exists (`prices.<i>.variant` / `commerce.variant.unknown`);
    /// - the currency is the base currency or a `fixed` one (`prices.<i>.currency` /
    ///   `commerce.price.currency_derived` or `commerce.price.currency_not_offered`);
    /// - the amount is not below 0 (`prices.<i>.amount` / `validation.intMin`);
    /// - no earlier row has the same variant, currency and quantity (`prices.<i>` /
    ///   `validation.duplicate`);
    /// - every variant left with prices in a currency has a tier from 1, at the first row of that
    ///   variant and currency (`prices.<i>.min_quantity` / `commerce.price.tier_one_missing`).
    async fn check(&self) -> Result<PriceList, Error> {
        let list = lock_list(self.price_list.0).await?;
        let base = stored_currency(&list.base_currency)?;
        let offered = currencies_of(list.id).await?;
        let variant_ids: Vec<Uuid> = self.prices.iter().map(|row| row.variant.0).collect();
        let known: BTreeSet<Uuid> = Variant::query()
            .use_write_connection()
            .filter(Variant::id.is_in(&variant_ids))
            .get()
            .await
            .map_err(db_failed)?
            .into_iter()
            .map(|variant| variant.id)
            .collect();
        let mut problems = Problems::default();
        let mut seen = BTreeSet::new();
        // The first row of each checked variant and currency, by index.
        let mut groups: BTreeMap<(Uuid, Currency), usize> = BTreeMap::new();
        for (index, row) in self.prices.iter().enumerate() {
            let path = format!("prices.{index}");
            let mut valid = true;
            if !known.contains(&row.variant.0) {
                problems.add(format!("{path}.variant"), messages::VARIANT_UNKNOWN);
                valid = false;
            }
            if row.currency != base {
                let key = match offered.get(&row.currency).map(|offer| offer.mode) {
                    Some(CurrencyMode::Fixed) => None,
                    Some(CurrencyMode::Derived | CurrencyMode::DerivedMargin) => {
                        Some(messages::PRICE_CURRENCY_DERIVED)
                    }
                    None => Some(messages::PRICE_CURRENCY_NOT_OFFERED),
                };
                if let Some(key) = key {
                    problems.add(format!("{path}.currency"), key);
                    valid = false;
                }
            }
            if row.amount.is_some_and(|amount| amount < 0) {
                problems.push(
                    problem(format!("{path}.amount"), "validation.intMin").with("min", 0_i64),
                );
            }
            if !seen.insert((row.variant.0, row.currency, row.min_quantity)) {
                problems.add(path, "validation.duplicate");
            }
            if valid {
                groups.entry((row.variant.0, row.currency)).or_insert(index);
            }
        }
        let mut firsts: Vec<((Uuid, Currency), usize)> = groups.into_iter().collect();
        firsts.sort_by_key(|(_, index)| *index);
        for ((variant, currency), index) in firsts {
            if !self.leaves_tier_one(list.id, variant, currency).await? {
                problems.add(
                    format!("prices.{index}.min_quantity"),
                    messages::PRICE_TIER_ONE_MISSING,
                );
            }
        }
        problems.finish()?;
        Ok(list)
    }

    /// Whether the variant has no prices in the currency, or a tier from 1, on the state the rows
    /// leave.
    async fn leaves_tier_one(
        &self,
        list: Uuid,
        variant: Uuid,
        currency: Currency,
    ) -> Result<bool, Error> {
        let stored: Vec<i64> = db::table("commerce_prices")
            .use_write_connection()
            .select(["min_quantity"])
            .filter(
                col("price_list_id").eq(list)
                    & col("variant_id").eq(variant)
                    & col("currency").eq(currency.code()),
            )
            .get()
            .await
            .map_err(db_failed)?;
        let mut tiers: BTreeSet<i64> = stored.into_iter().collect();
        for row in self.prices.iter() {
            if row.variant.0 == variant && row.currency == currency {
                if row.amount.is_some() {
                    tiers.insert(row.min_quantity.get());
                } else {
                    tiers.remove(&row.min_quantity.get());
                }
            }
        }
        Ok(tiers.is_empty() || tiers.contains(&1))
    }
}

async fn insert(list: Uuid, row: &PriceInput, amount: i64) -> Result<(), Error> {
    db::table("commerce_prices")
        .insert(values! {
            price_list_id: list,
            variant_id: row.variant.0,
            currency: row.currency.code(),
            min_quantity: row.min_quantity.get(),
            amount: amount,
        })
        .await
        .map_err(db_failed)?;
    Ok(())
}
