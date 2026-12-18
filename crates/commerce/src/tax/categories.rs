//! The tax categories of the configuration and the read `commerce_tax_category_list`.

use std::collections::BTreeMap;

use oxleaf::schema::Label;
use oxleaf_commerce_pricing::STANDARD_CATEGORY;
use serde::{Deserialize, Serialize};

use crate::markets::CommerceSettings;

/// A tax category: a handle (`^[a-z][a-z0-9-]{0,31}$`) that variants and rates name, and its label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaxCategory {
    pub(crate) handle: String,
    pub(crate) label: Label,
}

impl TaxCategory {
    /// `standard`, the category every configuration has and every variant starts in.
    pub(crate) fn standard() -> TaxCategory {
        TaxCategory {
            handle: STANDARD_CATEGORY.to_owned(),
            label: Label::new("Standard").with("nl", "Standaard"),
        }
    }
}

/// The input of `commerce_tax_category_list`: no fields (`{}`).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(deny_unknown_fields)]
pub(crate) struct TaxCategoryList {}

/// What `commerce_tax_category_list` returns: every category, `standard` first, then in
/// declaration order.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct TaxCategoryListView {
    pub(crate) items: Vec<TaxCategoryView>,
}

/// One tax category of the configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct TaxCategoryView {
    /// The record key: the category's handle.
    pub(crate) id: String,
    pub(crate) handle: String,
    /// The category's label: one member per language, `{ "en": …, "nl": … }`.
    pub(crate) label: BTreeMap<String, String>,
}

impl TaxCategoryList {
    /// The tax categories of `settings`.
    pub(crate) fn run(self, settings: &CommerceSettings) -> TaxCategoryListView {
        let TaxCategoryList {} = self;

        TaxCategoryListView {
            items: settings
                .tax_categories()
                .iter()
                .map(TaxCategoryView::from)
                .collect(),
        }
    }
}

impl From<&TaxCategory> for TaxCategoryView {
    fn from(category: &TaxCategory) -> TaxCategoryView {
        TaxCategoryView {
            id: category.handle.clone(),
            handle: category.handle.clone(),
            label: category
                .label
                .languages()
                .map(|(language, text)| (language.to_owned(), text.to_owned()))
                .collect(),
        }
    }
}
