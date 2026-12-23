use oxleaf::Error;
use oxleaf::action::{Action, ActionCx, ActionMeta, ErrorData, Outcome};
use oxleaf::id::LeafId;
use oxleaf_commerce_pricing::{PriceListId, Quantity, VariantId};
use oxleaf_money::Currency;
use serde::Deserialize;

use super::{DELETE, SET};
use crate::actions::op_cx;
use crate::catalog::db_failed;
use crate::models::Variant;
use crate::ops::errors::{self, problem, validation_failed};
use crate::ops::input::BoundedVec;
use crate::prices::set_prices::{PriceInput, PricesSet, SetPrices};
use crate::prices::{authorize_price_change, lock_list};
use crate::reads::settings;

pub(super) const AMOUNT_INVALID: &str = "commerce.admin.price.amount_invalid";

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SetAdminPrice {
    leaf: LeafId,
    price_list: PriceListId,
    variant: VariantId,
    currency: Currency,
    min_quantity: String,
    amount: String,
}

impl Action for SetAdminPrice {
    type Output = PricesSet;
    const META: ActionMeta = ActionMeta {
        name: "SetAdminPrice",
        wire_name: SET,
        title: "Set a product price",
        description: "Set one fixed price in the product editor.",
        user_only: true,
        cli: false,
        mcp: false,
        ..<SetPrices as Action>::META
    };

    async fn authorize(&self, cx: &mut ActionCx<'_>) -> Result<(), Error> {
        authorize(self.price_list, self.leaf, self.variant, cx).await
    }

    async fn validate(&self, cx: &mut ActionCx<'_>) -> Result<(), Error> {
        let settings = settings().await?;
        self.operation()?
            .validate(&op_cx(cx, &settings, Self::META.name))
            .await
            .map_err(form_error)
    }

    async fn execute(self, cx: &mut ActionCx<'_>) -> Result<Outcome<PricesSet>, Error> {
        let settings = settings().await?;
        self.operation()?
            .execute(&op_cx(cx, &settings, Self::META.name))
            .await
            .map_err(form_error)
    }
}

impl SetAdminPrice {
    fn operation(&self) -> Result<SetPrices, Error> {
        let amount = minor_units(&self.amount, self.currency)
            .ok_or_else(|| validation_failed(vec![problem("amount", AMOUNT_INVALID)]))?;
        operation(
            self.price_list,
            self.variant,
            self.currency,
            &self.min_quantity,
            Some(amount),
        )
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DeleteAdminPrice {
    leaf: LeafId,
    price_list: PriceListId,
    variant: VariantId,
    currency: Currency,
    min_quantity: String,
}

impl Action for DeleteAdminPrice {
    type Output = PricesSet;
    const META: ActionMeta = ActionMeta {
        name: "DeleteAdminPrice",
        wire_name: DELETE,
        title: "Remove a product price",
        description: "Remove one fixed price in the product editor.",
        user_only: true,
        cli: false,
        mcp: false,
        destructive: true,
        ..<SetPrices as Action>::META
    };

    async fn authorize(&self, cx: &mut ActionCx<'_>) -> Result<(), Error> {
        authorize(self.price_list, self.leaf, self.variant, cx).await
    }

    async fn validate(&self, cx: &mut ActionCx<'_>) -> Result<(), Error> {
        let settings = settings().await?;
        self.operation()?
            .validate(&op_cx(cx, &settings, Self::META.name))
            .await
            .map_err(form_error)
    }

    async fn execute(self, cx: &mut ActionCx<'_>) -> Result<Outcome<PricesSet>, Error> {
        let settings = settings().await?;
        self.operation()?
            .execute(&op_cx(cx, &settings, Self::META.name))
            .await
            .map_err(form_error)
    }
}

impl DeleteAdminPrice {
    fn operation(&self) -> Result<SetPrices, Error> {
        operation(
            self.price_list,
            self.variant,
            self.currency,
            &self.min_quantity,
            None,
        )
    }
}

async fn authorize(
    list: PriceListId,
    leaf: LeafId,
    variant: VariantId,
    cx: &ActionCx<'_>,
) -> Result<(), Error> {
    let settings = settings().await?;
    // Lock before checking market permissions so the list cannot move to another
    // market between authorization and the price write.
    lock_list(list.0).await?;
    authorize_price_change(list, cx.access(), cx.principal(), &settings).await?;
    if Variant::query()
        .use_write_connection()
        .filter(Variant::id.eq(variant.0) & Variant::leaf_id.eq(leaf.as_uuid()))
        .exists()
        .await
        .map_err(db_failed)?
    {
        return Ok(());
    }
    Err(errors::not_found("variant", variant.0))
}

fn operation(
    price_list: PriceListId,
    variant: VariantId,
    currency: Currency,
    min_quantity: &str,
    amount: Option<i64>,
) -> Result<SetPrices, Error> {
    let min_quantity = whole_number(min_quantity.trim())
        .and_then(|quantity| Quantity::new(quantity).ok())
        .ok_or_else(|| {
            validation_failed(vec![
                problem("min_quantity", "validation.intMin").with("min", 1_i64),
            ])
        })?;
    let prices = BoundedVec::new(vec![PriceInput {
        variant,
        currency,
        min_quantity,
        amount,
    }])
    .ok_or_else(|| errors::internal("a single price exceeds the price operation's limit"))?;
    Ok(SetPrices { price_list, prices })
}

fn form_error(mut error: Error) -> Error {
    if let ErrorData::ValidationFailed { problems } = &mut error.data {
        for problem in problems {
            if let Some(field) = problem.path.as_str().strip_prefix("prices.0.") {
                problem.path = field.into();
            }
        }
    }
    error
}

fn minor_units(text: &str, currency: Currency) -> Option<i64> {
    let text = text.trim();
    let (whole, fraction) = match text.split_once(['.', ',']) {
        Some((_, "")) => return None,
        Some(parts) => parts,
        None => (text, ""),
    };
    let scale = usize::from(currency.exponent());
    if fraction.len() > scale {
        return None;
    }
    let mut minor = whole_number(whole)?;
    for digit in fraction.bytes() {
        minor = append_digit(minor, digit)?;
    }
    minor.checked_mul(10_i64.pow(u32::try_from(scale - fraction.len()).ok()?))
}

fn whole_number(text: &str) -> Option<i64> {
    if text.is_empty() {
        return None;
    }
    text.bytes().try_fold(0, append_digit)
}

fn append_digit(value: i64, digit: u8) -> Option<i64> {
    if !digit.is_ascii_digit() {
        return None;
    }
    value.checked_mul(10)?.checked_add(i64::from(digit - b'0'))
}
