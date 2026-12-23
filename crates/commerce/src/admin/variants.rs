//! The product's variants and stock in the Oxleaf editor.

use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::{ExtensionBuilder, Permission, Read, ReadCx};
use oxleaf::admin::resource::{
    Column, Cond, Confirm, Control, Detail, FieldLimits, Form, FormField, LeafSlot, Options, Ref,
    Resource, Section, Success, Table, Text, Tone,
};
use oxleaf::auth::Capability;
use oxleaf::id::LeafId;
use oxleaf::query::Page;
use oxleaf::schema::{FieldType, Label};
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::VariantId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::access::require;
use crate::capabilities::CATALOG_VIEW;
use crate::catalog::reads::{
    OptionList, OptionView, VariantGet, VariantList, VariantSort, VariantView,
};
use crate::models::VariantStatus;
use crate::ops::Target;
use crate::ops::input::Paging;

mod changes;

const LIST: &str = "commerce_admin_variant_list";
const GET: &str = "commerce_admin_variant_get";
const CREATE: &str = "commerce_admin_variant_create";
const UPDATE: &str = "commerce_admin_variant_update";
const STOCK: &str = "commerce_admin_stock_update";
const LABEL: (&str, &str) = ("Variants", "Varianten");

pub(super) fn register(ext: &mut ExtensionBuilder, types: &[&'static str]) {
    ext.read::<AdminVariantList>()
        .read::<AdminVariantGet>()
        .action::<changes::CreateAdminVariant>()
        .action::<changes::UpdateAdminVariant>()
        .action::<changes::UpdateAdminStock>()
        .action::<changes::ArchiveAdminVariant>()
        .action::<changes::UnarchiveAdminVariant>()
        .message(
            changes::REQUIRED_CHOICE,
            Label::new("Enter one value for each option listed above.")
                .with("nl", "Vul voor elke optie hierboven één waarde in."),
        )
        .resource(
            Resource::new("variants", LABEL)
                .singular(("Variant", "Variant"))
                .nav(false)
                .needs([Permission::Capability(Capability::Extension(CATALOG_VIEW))])
                .title("sku")
                .audit_target(Target::Variant.kind())
                .create(create_form(types))
                .detail(
                    Detail::read(GET, "variant").section(Section::Fields {
                        heading: None,
                        columns: vec![
                            Column::text("combination", ("Options", "Opties")),
                            status_column(),
                            stock_column(),
                            Column::text("tax_category", ("Tax category code", "Btw-categoriecode")),
                        ],
                    }),
                )
                .index(
                    Table::read(LIST)
                        .intro((
                            "Catalogue changes take effect immediately across sites that share this product.",
                            "Cataloguswijzigingen gaan direct in op alle sites die dit product delen.",
                        ))
                        .search(("Search by SKU", "Zoeken op SKU"))
                        .column(Column::text("sku", ("SKU", "SKU")))
                        .column(Column::text("combination", ("Options", "Opties")))
                        .column(status_column())
                        .column(
                            Column::badge("sellable", ("Site availability", "Beschikbaar op deze site"))
                                .tone("true", Tone::Success, ("Available", "Beschikbaar"))
                                .tone("false", Tone::Neutral, ("Unavailable", "Niet beschikbaar")),
                        )
                        .column(stock_column())
                        .header_control(
                            Control::create()
                                .label(("Add variant", "Variant toevoegen"))
                                .visible_when(Cond::NotNull(Ref::SlotLeaf))
                                .disabled_when(
                                    Cond::Null(Ref::Data("rows.available")),
                                    ("The options are still loading.", "De opties worden nog geladen."),
                                ),
                        )
                        .row_control(edit_variant())
                        .row_control(edit_stock())
                        .row_control(archive_variant())
                        .row_control(restore_variant())
                        .empty(("No variants yet.", "Nog geen varianten."))
                        .filtered_empty(("No matching variants.", "Geen overeenkomende varianten.")),
                ),
        )
        .leaf_slot(
            LeafSlot::tab("variants", LABEL)
                .content_types(types)
                .resource("variants")
                .site_input("site"),
        );
}

fn edit_variant() -> Control {
    Control::dispatch(UPDATE, ("Edit variant", "Variant bewerken"))
        .input("variant", Ref::Row("id"))
        .visible_when(active_or_inactive())
        .form(
            variant_fields(
                Form::update(UPDATE)
                    .dialog(("Edit variant", "Variant bewerken"))
                    .version("version"),
            )
            .submit(("Save", "Opslaan")),
        )
        .success(Success::toast(("Variant saved", "Variant opgeslagen")))
}

fn edit_stock() -> Control {
    Control::dispatch(STOCK, ("Edit stock", "Voorraad bewerken"))
        .input("variant", Ref::Row("id"))
        .form(
            Form::update(STOCK)
                .dialog(("Edit stock for {sku}", "Voorraad voor {sku} bewerken"))
                .version("version")
                .field(
                    FormField::of(FieldType::Text, "stock", ("Stock", "Voorraad")).help((
                        "Enter zero or a positive whole number. Leave the field empty to stop tracking stock.",
                        "Voer nul of een positief geheel getal in. Laat het veld leeg om voorraad niet meer bij te houden.",
                    )),
                )
                .submit(("Save", "Opslaan")),
        )
        .success(Success::toast(("Stock saved", "Voorraad opgeslagen")))
}

fn archive_variant() -> Control {
    Control::dispatch("commerce_admin_variant_archive", ("Archive", "Archiveren"))
        .input("variant", Ref::Row("id"))
        .input("base_version", Ref::Row("version"))
        .visible_when(active_or_inactive())
        .confirm(
            Confirm::new(("Archive {sku}?", "{sku} archiveren?"))
                .text((
                    "This variant stops being sold. Its prices and order history are retained.",
                    "Deze variant gaat uit de verkoop. De prijzen en bestelgeschiedenis blijven bewaard.",
                ))
                .confirm_label(("Archive", "Archiveren"))
                .danger(),
        )
        .success(Success::toast(("Variant archived", "Variant gearchiveerd")))
}

fn restore_variant() -> Control {
    Control::dispatch(
        "commerce_admin_variant_unarchive",
        ("Restore", "Herstellen"),
    )
    .input("variant", Ref::Row("id"))
    .input("base_version", Ref::Row("version"))
    .visible_when(Cond::Eq(Ref::Row("status"), json!("archived")))
    .confirm(
        Confirm::new(("Restore {sku}?", "{sku} herstellen?"))
            .text((
                "The variant returns as inactive. Activate it when it is ready to sell.",
                "De variant wordt inactief hersteld. Activeer deze zodra hij in de verkoop mag.",
            ))
            .confirm_label(("Restore", "Herstellen")),
    )
    .success(Success::toast(("Variant restored", "Variant hersteld")))
}

fn active_or_inactive() -> Cond {
    Cond::Ne(Ref::Row("status"), json!("archived"))
}

fn stock_column() -> Column {
    Column::text("stock", ("Stock", "Voorraad")).null_text(("Untracked", "Niet bijgehouden"))
}

fn create_form(types: &[&'static str]) -> Form {
    variant_fields(
        Form::create(CREATE)
            .dialog(("Add variant", "Variant toevoegen"))
            .field(
                FormField::of(FieldType::Relation, "leaf", ("Product", "Product"))
                    .relation(types)
                    .required(),
            ),
    )
    .submit(("Create", "Toevoegen"))
    .success(Success::toast(("Variant created", "Variant toegevoegd")))
}

fn variant_fields(form: Form) -> Form {
    let codes = Text::from((
        "Enter one value per option. Use the codes in parentheses. {available}",
        "Vul één waarde per optie in. Gebruik de codes tussen haakjes. {available}",
    ))
    .arg("available", Ref::Data("rows.available"));
    let form = form
        .field(
            FormField::of(FieldType::Text, "sku", ("SKU", "SKU"))
                .required()
                .limits(FieldLimits::new().max_length(64)),
        )
        .field(
            FormField::of(FieldType::Select, "status", ("Status", "Status"))
                .required()
                .default(json!("active"))
                .options(Options::Fixed(vec![
                    ("active", ("Active", "Actief").into()),
                    ("inactive", ("Inactive", "Inactief").into()),
                ])),
        )
        .field(
            FormField::of(
                FieldType::List,
                "option_values",
                ("Option values", "Optiewaarden"),
            )
            .help(codes)
            .items([
                FormField::of(FieldType::Text, "option", ("Option code", "Optiecode"))
                    .required()
                    .limits(FieldLimits::new().max_length(32)),
                FormField::of(FieldType::Text, "value", ("Value code", "Waardecode"))
                    .required()
                    .limits(FieldLimits::new().max_length(32)),
            ]),
        )
        .field(
            FormField::of(
                FieldType::Text,
                "tax_category",
                ("Tax category code", "Btw-categoriecode"),
            )
            .required()
            .default(json!("standard")),
        );
    [
        ("weight_g", ("Weight (g)", "Gewicht (g)")),
        ("length_mm", ("Length (mm)", "Lengte (mm)")),
        ("width_mm", ("Width (mm)", "Breedte (mm)")),
        ("height_mm", ("Height (mm)", "Hoogte (mm)")),
    ]
    .into_iter()
    .fold(form, |form, (input, label)| {
        form.field(
            FormField::of(FieldType::Number, input, label).limits(
                FieldLimits::new()
                    .min(0.0)
                    .max(f64::from(i32::MAX))
                    .integer(),
            ),
        )
    })
}

fn status_column() -> Column {
    Column::badge("status", ("Status", "Status"))
        .tone("active", Tone::Success, ("Active", "Actief"))
        .tone("inactive", Tone::Neutral, ("Inactive", "Inactief"))
        .tone("archived", Tone::Neutral, ("Archived", "Gearchiveerd"))
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AdminVariantList {
    leaf: Option<LeafId>,
    site: Option<String>,
    q: Option<String>,
    page: Option<u32>,
    per_page: Option<u32>,
}

#[derive(Serialize, JsonSchema)]
struct VariantRows {
    items: Vec<VariantRow>,
    page: u32,
    per_page: u32,
    total: u64,
    available: String,
}

impl AdminVariantList {
    async fn run(self, cx: &ReadCx<'_>) -> Result<VariantRows, Error> {
        require(cx, CATALOG_VIEW).await?;
        let Some(leaf) = self.leaf else {
            let paging = Paging::checked(self.page, self.per_page)?;
            return Ok(VariantRows {
                items: Vec::new(),
                page: paging.page,
                per_page: paging.per_page,
                total: 0,
                available: String::new(),
            });
        };
        let Page {
            items,
            page,
            per_page,
            total,
        } = Read::run(
            VariantList {
                leaf: Some(leaf),
                site: self.site,
                q: self.q,
                page: self.page,
                per_page: self.per_page,
                status: None,
                sellable: None,
                sort: VariantSort::Position,
            },
            cx,
        )
        .await?;
        let options = OptionList { leaf }.run().await?.items;
        Ok(VariantRows {
            items: items
                .into_iter()
                .map(|variant| VariantRow::from_view(variant, &options))
                .collect(),
            page,
            per_page,
            total,
            available: available_codes(&options),
        })
    }
}

read!(AdminVariantList -> VariantRows, "commerce_admin_variant_list", CATALOG_VIEW);

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AdminVariantGet {
    variant: VariantId,
    site: Option<String>,
}

impl AdminVariantGet {
    async fn run(self, cx: &ReadCx<'_>) -> Result<VariantRow, Error> {
        let variant = Read::run(
            VariantGet {
                variant: self.variant,
                site: self.site,
            },
            cx,
        )
        .await?;
        let options = OptionList { leaf: variant.leaf }.run().await?.items;
        Ok(VariantRow::from_view(variant, &options))
    }
}

read!(AdminVariantGet -> VariantRow, "commerce_admin_variant_get", CATALOG_VIEW);

/// The option rows have stable keys so Oxleaf can focus a field with a validation error.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct OptionChoice {
    #[serde(rename = "_uid")]
    uid: Uuid,
    option: String,
    value: String,
}

#[derive(Serialize, JsonSchema)]
struct VariantRow {
    id: VariantId,
    leaf: LeafId,
    sku: String,
    status: VariantStatus,
    sellable: bool,
    stock: Option<String>,
    combination: String,
    option_values: Vec<OptionChoice>,
    tax_category: String,
    weight_g: Option<i32>,
    length_mm: Option<i32>,
    width_mm: Option<i32>,
    height_mm: Option<i32>,
    version: Version,
}

impl VariantRow {
    fn from_view(variant: VariantView, options: &[OptionView]) -> Self {
        let selected = options.iter().filter_map(|option| {
            let handle = variant.option_values.get(&option.handle)?;
            let value = option.values.iter().find(|value| &value.handle == handle)?;
            Some((option, value))
        });
        let combination = selected
            .clone()
            .map(|(option, value)| format!("{} · {}", option.label, value.label))
            .collect::<Vec<_>>()
            .join(", ");
        let option_values = selected
            .map(|(option, value)| OptionChoice {
                uid: value.id,
                option: option.handle.clone(),
                value: value.handle.clone(),
            })
            .collect();
        Self {
            id: variant.id,
            leaf: variant.leaf,
            sku: variant.sku,
            status: variant.status,
            sellable: variant.sellable,
            stock: variant.stock.map(|stock| stock.to_string()),
            combination,
            option_values,
            tax_category: variant.tax_category,
            weight_g: variant.weight_g,
            length_mm: variant.length_mm,
            width_mm: variant.width_mm,
            height_mm: variant.height_mm,
            version: variant.version,
        }
    }
}

fn available_codes(options: &[OptionView]) -> String {
    options
        .iter()
        .map(|option| {
            let values = option
                .values
                .iter()
                .map(|value| format!("{} ({})", value.label, value.handle))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{} ({}) — {values}", option.label, option.handle)
        })
        .collect::<Vec<_>>()
        .join(" · ")
}
