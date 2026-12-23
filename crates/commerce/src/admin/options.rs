//! The product's option table and its native Oxleaf forms.

use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::{ErrorData, ExtensionBuilder, Permission, ReadCx};
use oxleaf::admin::resource::{
    Column, Cond, Confirm, Control, Detail, FieldLimits, Form, FormField, LeafSlot, Ref, Resource,
    Section, Success, Table, Then,
};
use oxleaf::auth::Capability;
use oxleaf::id::LeafId;
use oxleaf::query::Page;
use oxleaf::schema::FieldType;
use oxleaf::storage::Version;
use serde::de::value::{Error as DeserializeError, StrDeserializer};
use serde::{Deserialize, Serialize};

use crate::access::require;
use crate::capabilities::CATALOG_VIEW;
use crate::catalog::options::{CreateOption, UpdateOption, ValueInput};
use crate::catalog::reads::{OptionView, option_view};
use crate::catalog::{LoadedOption, db_failed, find_option, values_of};
use crate::messages::HANDLE_INVALID;
use crate::models::ProductOption;
use crate::ops::Target;
use crate::ops::errors::{problem, validation_failed};
use crate::ops::input::{Handle, Paging};

const LIST: &str = "commerce_admin_option_list";
const GET: &str = "commerce_admin_option_get";
const CREATE: &str = "commerce_admin_option_create";
const UPDATE: &str = "commerce_admin_option_update";
const DELETE: &str = "commerce_option_delete";

pub(super) fn register(ext: &mut ExtensionBuilder, types: &[&'static str]) {
    ext.read::<AdminOptionList>()
        .read::<AdminOptionGet>()
        .action::<CreateAdminOption>()
        .action::<UpdateAdminOption>()
        .resource(resource(types))
        .leaf_slot(
            LeafSlot::tab("options", ("Options", "Opties"))
                .content_types(types)
                .resource("options"),
        );
}

fn resource(types: &[&'static str]) -> Resource {
    let columns = || {
        [
            Column::text("label", ("Option", "Optie")),
            Column::text("handle", ("Code", "Code")),
            Column::text("value_summary", ("Values", "Waarden")),
        ]
    };
    let [label, handle, values] = columns();
    Resource::new("options", ("Options", "Opties"))
        .singular(("Option", "Optie"))
        .nav(false)
        .needs([Permission::Capability(Capability::Extension(CATALOG_VIEW))])
        .title("label")
        .audit_target(Target::Option.kind())
        .index(
            Table::read(LIST)
                .intro((
                    "Options are shared across sites. Changes take effect immediately.",
                    "Opties worden gedeeld tussen sites. Wijzigingen gelden meteen.",
                ))
                .column(label)
                .column(handle)
                .column(values)
                .header_control(
                    Control::create()
                        .label(("Add option", "Optie toevoegen"))
                        .visible_when(Cond::NotNull(Ref::SlotLeaf)),
                )
                .row_control(edit(Ref::Row("id")))
                .row_control(
                    Control::dispatch(DELETE, ("Delete option", "Optie verwijderen"))
                        .input("option", Ref::Row("id"))
                        .input("base_version", Ref::Row("version"))
                        .confirm(
                            Confirm::new(("Delete {label}?", "{label} verwijderen?"))
                                .text((
                                    "This also removes its values from the product's variants.",
                                    "Hiermee verwijder je de waarden ook van de productvarianten.",
                                ))
                                .danger(),
                        )
                        .error(
                            "in_use",
                            (
                                "Archive all but one variant before deleting this option.",
                                "Archiveer op één na alle varianten voordat je deze optie verwijdert.",
                            ),
                        )
                        .error(
                            "stale_version",
                            (
                                "This option has changed. Reload the product and try again.",
                                "Deze optie is gewijzigd. Herlaad het product en probeer het opnieuw.",
                            ),
                        )
                        .success(Success::new().then(Then::RemoveRow)),
                )
                .empty(("No options yet.", "Nog geen opties.")),
        )
        .create(
            Form::create(CREATE)
                .dialog(("Add option", "Optie toevoegen"))
                .field(
                    FormField::of(FieldType::Relation, "leaf", ("Product", "Product"))
                        .required()
                        .relation(types),
                )
                .field(handle_field())
                .field(label_field())
                .field(values_field().help((
                    "Existing variants get the first value.",
                    "Bestaande varianten krijgen de eerste waarde.",
                )))
                .submit(("Add option", "Optie toevoegen"))
                .success(Success::new()),
        )
        .detail(
            Detail::read(GET, "option")
                .header_control(edit(Ref::Record("id")))
                .section(Section::Fields {
                    heading: None,
                    columns: columns().into(),
                }),
        )
}

fn edit(option: Ref) -> Control {
    Control::dispatch(UPDATE, ("Edit option", "Optie bewerken"))
        .input("option", option)
        .form(
            Form::update(UPDATE)
                .dialog(("Edit option", "Optie bewerken"))
                .version("version")
                .field(label_field())
                .field(values_field())
                .submit(("Save", "Opslaan")),
        )
        .error(
            "in_use",
            (
                "A variant still uses a value you removed.",
                "Een variant gebruikt nog een waarde die je hebt verwijderd.",
            ),
        )
}

fn handle_field() -> FormField {
    FormField::of(FieldType::Text, "handle", ("Code", "Code"))
        .required()
        .help((
            "Start with a lowercase letter. Use lowercase letters, digits and hyphens.",
            "Begin met een kleine letter. Gebruik kleine letters, cijfers en streepjes.",
        ))
        .limits(FieldLimits::new().max_length(32))
}

fn label_field() -> FormField {
    FormField::of(FieldType::Text, "label", ("Label", "Label")).required()
}

fn values_field() -> FormField {
    FormField::of(FieldType::List, "values", ("Values", "Waarden"))
        .required()
        .limits(FieldLimits::new().count(Some(1), None))
        .items([handle_field(), label_field()])
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct AdminOptionList {
    leaf: Option<LeafId>,
    page: Option<u32>,
    per_page: Option<u32>,
}

read!(AdminOptionList -> Page<AdminOptionView>, "commerce_admin_option_list", CATALOG_VIEW);

impl AdminOptionList {
    async fn run(self, cx: &ReadCx<'_>) -> Result<Page<AdminOptionView>, Error> {
        require(cx, CATALOG_VIEW).await?;
        let page = Paging::checked(self.page, self.per_page)?;
        let Some(leaf) = self.leaf else {
            return Ok(page.page(Vec::new(), 0));
        };
        let query = || {
            ProductOption::query()
                .use_write_connection()
                .filter(ProductOption::leaf_id.eq(leaf.as_uuid()))
        };
        let total = query().count().await.map_err(db_failed)?;
        let options: Vec<ProductOption> = query()
            .order_by(ProductOption::position.asc())
            .order_by(ProductOption::handle.asc())
            .limit(page.limit())
            .offset(page.offset())
            .get()
            .await
            .map_err(db_failed)?;
        let ids: Vec<_> = options.iter().map(|option| option.id).collect();
        let mut values = values_of(&ids).await?;
        let items = options
            .into_iter()
            .map(|option| {
                let values = values.remove(&option.id).unwrap_or_default();
                option_view(LoadedOption { option, values }).map(AdminOptionView::from)
            })
            .collect::<Result<_, _>>()?;
        Ok(page.page(items, total))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct AdminOptionGet {
    option: Uuid,
}

read!(AdminOptionGet -> AdminOptionView, "commerce_admin_option_get", CATALOG_VIEW);

impl AdminOptionGet {
    async fn run(self, cx: &ReadCx<'_>) -> Result<AdminOptionView, Error> {
        require(cx, CATALOG_VIEW).await?;
        option_view(find_option(self.option).await?).map(AdminOptionView::from)
    }
}

#[derive(Serialize, schemars::JsonSchema)]
struct AdminOptionView {
    id: Uuid,
    handle: String,
    label: String,
    version: Version,
    values: Vec<AdminOptionValue>,
    value_summary: String,
}

impl From<OptionView> for AdminOptionView {
    fn from(option: OptionView) -> Self {
        let value_summary = option
            .values
            .iter()
            .map(|value| format!("{} ({})", value.label, value.handle))
            .collect::<Vec<_>>()
            .join(", ");
        Self {
            id: option.id,
            handle: option.handle,
            label: option.label,
            version: option.version,
            values: option
                .values
                .into_iter()
                .map(|value| AdminOptionValue {
                    uid: value.id,
                    handle: value.handle,
                    label: value.label,
                })
                .collect(),
            value_summary,
        }
    }
}

/// Oxleaf's list field needs a stable UI key for each list row.
#[derive(Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct AdminOptionValue {
    #[serde(rename = "_uid")]
    uid: Uuid,
    handle: String,
    label: String,
}

fn handle_of(text: &str, path: &str) -> Result<Handle, Error> {
    Handle::deserialize(StrDeserializer::<DeserializeError>::new(text))
        .map_err(|_| validation_failed(vec![problem(path, HANDLE_INVALID)]))
}

/// Commerce keeps a value's identity by its handle, including after a change of position.
fn values_input(values: &[AdminOptionValue]) -> Result<Vec<ValueInput>, Error> {
    values
        .iter()
        .map(|value| {
            Ok(ValueInput {
                handle: handle_of(&value.handle, &format!("values.{}.handle", value.uid))?,
                label: value.label.clone(),
            })
        })
        .collect()
}

/// The native list associates field errors with a row's identity after a reorder.
fn value_errors(values: &[AdminOptionValue], mut error: Error) -> Error {
    if let ErrorData::ValidationFailed { problems } = &mut error.data {
        for problem in problems {
            if let Some((index, member)) = problem
                .path
                .as_str()
                .strip_prefix("values.")
                .and_then(|path| path.split_once('.'))
                && let Ok(index) = index.parse::<usize>()
                && let Some(value) = values.get(index)
            {
                problem.path = format!("values.{}.{member}", value.uid).into();
            }
        }
    }
    error
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateAdminOption {
    leaf: LeafId,
    handle: String,
    label: String,
    values: Vec<AdminOptionValue>,
}

catalog_action!(CreateAdminOption => CreateOption -> OptionView, "commerce_admin_option_create", errors: form_error);

impl CreateAdminOption {
    fn operation(&self) -> Result<CreateOption, Error> {
        Ok(CreateOption {
            leaf: self.leaf,
            handle: handle_of(&self.handle, "handle")?,
            label: self.label.clone(),
            values: values_input(&self.values)?,
        })
    }

    fn form_error(&self, error: Error) -> Error {
        value_errors(&self.values, error)
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct UpdateAdminOption {
    option: Uuid,
    base_version: Version,
    label: String,
    values: Vec<AdminOptionValue>,
}

catalog_action!(UpdateAdminOption => UpdateOption -> OptionView, "commerce_admin_option_update", errors: form_error);

impl UpdateAdminOption {
    fn operation(&self) -> Result<UpdateOption, Error> {
        Ok(UpdateOption {
            option: self.option,
            base_version: self.base_version,
            label: Some(self.label.clone()),
            values: Some(values_input(&self.values)?),
        })
    }

    fn form_error(&self, error: Error) -> Error {
        value_errors(&self.values, error)
    }
}
