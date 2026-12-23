//! Prices on a product in the Oxleaf editor.

mod read;
mod write;

use oxleaf::action::{ExtensionBuilder, Permission};
use oxleaf::admin::resource::{
    Column, Cond, Confirm, Control, Form, FormField, LeafSlot, Ref, Resource, Success, Table, Then,
    Tone,
};
use oxleaf::schema::{FieldType, Label};
use serde_json::json;

use self::read::AdminPriceList;
use self::write::{DeleteAdminPrice, SetAdminPrice};
use crate::capabilities::PRICES_VIEW;

const READ: &str = "commerce_admin_price_list";
const SET: &str = "commerce_admin_price_set";
const DELETE: &str = "commerce_admin_price_delete";
const LABEL: (&str, &str) = ("Prices", "Prijzen");

pub(super) fn register(ext: &mut ExtensionBuilder, types: &[&'static str]) {
    ext.message(
        write::AMOUNT_INVALID,
        Label::new("Enter a non-negative amount within this currency's precision and range.").with(
            "nl",
            "Voer een bedrag vanaf nul in binnen de precisie en het bereik van deze valuta.",
        ),
    )
    .read::<AdminPriceList>()
    .action::<SetAdminPrice>()
    .action::<DeleteAdminPrice>()
    .resource(resource())
    .leaf_slot(
        LeafSlot::tab("prices", LABEL)
            .content_types(types)
            .resource("prices"),
    );
}

fn resource() -> Resource {
    Resource::new("prices", LABEL)
        .singular(("Price", "Prijs"))
        .title("title")
        .nav(false)
        .needs([Permission::Capability(PRICES_VIEW.into())])
        .index(
            Table::read(READ)
                .intro((
                    "Changes take effect immediately, independently of the product draft. Derived prices follow their price list's currency rules.",
                    "Wijzigingen gaan direct in en staan los van het productconcept. Afgeleide prijzen volgen de valutaregels van hun prijslijst.",
                ))
                .search(("Search by SKU", "Zoek op SKU"))
                .column(Column::text("sku", ("SKU", "SKU")))
                .column(Column::template(
                    "{list_name} ({list_handle})",
                    ("Price list", "Prijslijst"),
                ))
                .column(Column::text("currency", ("Currency", "Valuta")))
                .column(Column::text("min_quantity", ("From quantity", "Vanaf aantal")))
                .column(
                    Column::text("amount", ("Unit price", "Prijs per stuk"))
                        .null_text(("No price", "Geen prijs")),
                )
                .column(
                    Column::badge("prices_include_tax", ("Tax", "Btw"))
                        .tone("true", Tone::Neutral, ("Included", "Inclusief"))
                        .tone("false", Tone::Neutral, ("Excluded", "Exclusief")),
                )
                .row_control(set_price())
                .row_control(add_tier())
                .row_control(delete_price(true))
                .row_control(delete_price(false))
                .empty((
                    "No price lists or variants are available on this product.",
                    "Er zijn geen prijslijsten of varianten beschikbaar voor dit product.",
                ))
                .filtered_empty((
                    "No prices match this search.",
                    "Geen prijzen komen overeen met deze zoekopdracht.",
                )),
        )
}

fn price_control(action: &'static str, label: (&'static str, &'static str)) -> Control {
    Control::dispatch(action, label)
        .input("leaf", Ref::Row("leaf"))
        .input("variant", Ref::Row("variant"))
        .input("price_list", Ref::Row("price_list"))
        .input("currency", Ref::Row("currency"))
}

fn can_manage() -> Cond {
    Cond::Eq(Ref::Row("can_manage"), json!(true))
}

fn has_price() -> Cond {
    Cond::NotNull(Ref::Row("amount"))
}

fn amount_field() -> FormField {
    FormField::of(
        FieldType::Text,
        "amount",
        ("Amount ({currency})", "Bedrag ({currency})"),
    )
    .required()
    .help((
        "Enter a decimal amount with a comma or period, without a thousands separator.",
        "Voer een bedrag met een komma of punt in, zonder scheidingsteken voor duizendtallen.",
    ))
}

fn set_price() -> Control {
    price_control(SET, ("Set price", "Prijs instellen"))
        .input("min_quantity", Ref::Row("min_quantity"))
        .visible_when(can_manage())
        .form(
            Form::update(SET)
                .dialog((
                    "Set price for {sku} in {list_name} ({list_handle}) from {min_quantity}",
                    "Prijs instellen voor {sku} in {list_name} ({list_handle}) vanaf {min_quantity}",
                ))
                .field(amount_field())
                .submit(("Save", "Opslaan")),
        )
        .success(Success::toast(("Price saved.", "Prijs opgeslagen.")))
}

fn add_tier() -> Control {
    price_control(SET, ("Add quantity tier", "Staffel toevoegen"))
        .visible_when(Cond::All(vec![
            can_manage(),
            has_price(),
            Cond::Eq(Ref::Row("min_quantity"), json!("1")),
        ]))
        .form(
            Form::create(SET)
                .dialog((
                    "Add quantity tier for {sku} in {list_name} ({list_handle})",
                    "Staffel toevoegen voor {sku} in {list_name} ({list_handle})",
                ))
                .field(
                    FormField::of(
                        FieldType::Text,
                        "min_quantity",
                        ("From quantity", "Vanaf aantal"),
                    )
                    .required(),
                )
                .field(amount_field())
                .submit(("Save", "Opslaan")),
        )
        .success(Success::toast((
            "Quantity tier saved.",
            "Staffel opgeslagen.",
        )))
}

fn delete_price(base: bool) -> Control {
    let quantity = Ref::Row("min_quantity");
    let (tier, after) = if base {
        // Removing the base price leaves an empty row where a new price can be entered.
        (Cond::Eq(quantity, json!("1")), Then::Reload)
    } else {
        (Cond::Ne(quantity, json!("1")), Then::RemoveRow)
    };
    price_control(DELETE, ("Remove price", "Prijs verwijderen"))
        .input("min_quantity", Ref::Row("min_quantity"))
        .visible_when(Cond::All(vec![can_manage(), has_price(), tier]))
        .confirm(
            Confirm::new((
                "Remove the {currency} price for {sku} in {list_name} ({list_handle}) from {min_quantity}?",
                "De prijs in {currency} voor {sku} in {list_name} ({list_handle}) vanaf {min_quantity} verwijderen?",
            ))
            .confirm_label(("Remove price", "Prijs verwijderen"))
            .danger(),
        )
        .error("validation_failed", (
            "The price could not be removed. Keep the price from one unit while higher tiers remain.",
            "De prijs kon niet worden verwijderd. Behoud de prijs vanaf één stuk zolang er hogere staffels zijn.",
        ))
        .success(Success::toast(("Price removed.", "Prijs verwijderd.")).then(after))
}
