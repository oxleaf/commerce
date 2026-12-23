//! Adapt Oxleaf's list inputs to the catalogue operations.

use std::collections::{BTreeMap, btree_map::Entry};

use oxleaf::Error;
use oxleaf::action::ErrorData;
use oxleaf::id::LeafId;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::VariantId;
use schemars::JsonSchema;
use serde::de::value::{Error as DeserializeError, StrDeserializer};
use serde::{Deserialize, Serialize};

use super::OptionChoice;
use crate::catalog::reads::VariantView;
use crate::catalog::variants::{
    ArchiveVariant, CreateVariant, SettableStatus, UnarchiveVariant, UpdateVariant,
};
use crate::messages::{OPTION_UNKNOWN, SKU_INVALID};
use crate::models::VariantStatus;
use crate::ops::errors::{Problems, problem, validation_failed};
use crate::ops::input::{Change, Sku};

pub(super) const REQUIRED_CHOICE: &str = "commerce.admin.variant.optionRequired";

/// Keep counts exact even when the browser decodes an action's response.
#[derive(Serialize, JsonSchema)]
pub(super) struct SavedVariant {
    id: VariantId,
    version: Version,
    status: VariantStatus,
    option_values: BTreeMap<String, String>,
    stock: Option<String>,
}

impl From<VariantView> for SavedVariant {
    fn from(variant: VariantView) -> Self {
        Self {
            id: variant.id,
            version: variant.version,
            status: variant.status,
            option_values: variant.option_values,
            stock: variant.stock.map(|count| count.to_string()),
        }
    }
}

catalog_action!(ArchiveAdminVariant(ArchiveVariant) -> SavedVariant, "commerce_admin_variant_archive");
catalog_action!(UnarchiveAdminVariant(UnarchiveVariant) -> SavedVariant, "commerce_admin_variant_unarchive");

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateAdminVariant {
    leaf: LeafId,
    sku: String,
    status: Option<SettableStatus>,
    tax_category: Option<String>,
    #[serde(default)]
    option_values: Vec<OptionChoice>,
    #[schemars(extend("x-oxleaf-nullable" = true))]
    weight_g: Option<i32>,
    #[schemars(extend("x-oxleaf-nullable" = true))]
    length_mm: Option<i32>,
    #[schemars(extend("x-oxleaf-nullable" = true))]
    width_mm: Option<i32>,
    #[schemars(extend("x-oxleaf-nullable" = true))]
    height_mm: Option<i32>,
}

impl CreateAdminVariant {
    fn operation(&self) -> Result<CreateVariant, Error> {
        Ok(CreateVariant {
            leaf: self.leaf,
            sku: sku_of(&self.sku)?,
            status: self.status,
            tax_category: self.tax_category.clone(),
            option_values: selected(&self.option_values)?,
            stock: None,
            weight_g: self.weight_g,
            length_mm: self.length_mm,
            width_mm: self.width_mm,
            height_mm: self.height_mm,
        })
    }

    fn form_error(&self, error: Error) -> Error {
        choice_error(&self.option_values, error)
    }
}

catalog_action!(CreateAdminVariant => CreateVariant -> SavedVariant, "commerce_admin_variant_create", errors: form_error);

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateAdminVariant {
    variant: VariantId,
    base_version: Version,
    sku: Option<String>,
    status: Option<SettableStatus>,
    tax_category: Option<String>,
    option_values: Option<Vec<OptionChoice>>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    weight_g: Change<i32>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    length_mm: Change<i32>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    width_mm: Change<i32>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    height_mm: Change<i32>,
}

impl UpdateAdminVariant {
    fn operation(&self) -> Result<UpdateVariant, Error> {
        Ok(UpdateVariant {
            variant: self.variant,
            base_version: self.base_version,
            sku: self.sku.as_deref().map(sku_of).transpose()?,
            status: self.status,
            tax_category: self.tax_category.clone(),
            option_values: self.option_values.as_deref().map(selected).transpose()?,
            stock: Change::Keep,
            weight_g: self.weight_g,
            length_mm: self.length_mm,
            width_mm: self.width_mm,
            height_mm: self.height_mm,
        })
    }

    fn form_error(&self, error: Error) -> Error {
        choice_error(self.option_values.as_deref().unwrap_or_default(), error)
    }
}

catalog_action!(UpdateAdminVariant => UpdateVariant -> SavedVariant, "commerce_admin_variant_update", errors: form_error);

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateAdminStock {
    variant: VariantId,
    base_version: Version,
    stock: String,
}

impl UpdateAdminStock {
    fn operation(&self) -> Result<UpdateVariant, Error> {
        let stock = self.stock.trim();
        let units = if stock.is_empty() {
            None
        } else {
            Some(
                stock
                    .parse::<i64>()
                    .map_err(|_| validation_failed(vec![problem("stock", "validation.int")]))?,
            )
        };
        Ok(UpdateVariant {
            variant: self.variant,
            base_version: self.base_version,
            sku: None,
            status: None,
            tax_category: None,
            option_values: None,
            stock: Change::Set(units),
            weight_g: Change::Keep,
            length_mm: Change::Keep,
            width_mm: Change::Keep,
            height_mm: Change::Keep,
        })
    }
}

catalog_action!(UpdateAdminStock => UpdateVariant -> SavedVariant, "commerce_admin_stock_update");

fn sku_of(value: &str) -> Result<Sku, Error> {
    Sku::deserialize(StrDeserializer::<DeserializeError>::new(value))
        .map_err(|_| validation_failed(vec![problem("sku", SKU_INVALID)]))
}

fn selected(choices: &[OptionChoice]) -> Result<BTreeMap<String, String>, Error> {
    let mut result = BTreeMap::new();
    let mut problems = Problems::default();
    for choice in choices {
        let row = format!("option_values.{}", choice.uid);
        if choice.option.is_empty() {
            problems.add(format!("{row}.option"), "validation.required");
        }
        if choice.value.is_empty() {
            problems.add(format!("{row}.value"), "validation.required");
        }
        match result.entry(choice.option.clone()) {
            Entry::Vacant(slot) => {
                slot.insert(choice.value.clone());
            }
            Entry::Occupied(_) => problems.add(format!("{row}.option"), "validation.duplicate"),
        }
    }
    problems.finish()?;
    Ok(result)
}

/// Oxleaf locates list fields by their row key. The catalogue reports the option's handle instead.
fn choice_error(choices: &[OptionChoice], mut error: Error) -> Error {
    if let ErrorData::ValidationFailed { problems } = &mut error.data {
        for issue in problems {
            let Some(handle) = issue.path.as_str().strip_prefix("option_values.") else {
                continue;
            };
            if let Some(choice) = choices.iter().find(|choice| choice.option == handle) {
                let field = if issue.key == OPTION_UNKNOWN {
                    "option"
                } else {
                    "value"
                };
                issue.path = format!("option_values.{}.{field}", choice.uid).into();
            } else if issue.key == "validation.required" {
                *issue = problem("option_values", REQUIRED_CHOICE);
            }
        }
    }
    error
}
