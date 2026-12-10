//! Customer groups and companies (spec `catalog.md` 6): the writes `CreateCustomerGroup`,
//! `UpdateCustomerGroup`, `DeleteCustomerGroup` ([`groups`]), `CreateCompany`, `UpdateCompany`,
//! `DeleteCompany` ([`companies`]) and the reads `commerce_customer_group_list`,
//! `commerce_customer_group_get`, `commerce_company_list` and `commerce_company_get` ([`reads`]).
//!
//! Each write checks its input in `validate` and checks it again in `execute`, inside the same
//! transaction, before it writes. An update or delete writes only when the stored `version` still
//! is the input's `base_version`, so of two concurrent writers the second gets `StaleVersion`. A
//! group that a company or a price list uses, and a company that a price list uses, cannot be
//! deleted: that is `InUse`, with the users as usages.

pub(crate) mod companies;
pub(crate) mod groups;
pub(crate) mod reads;

use laravel::db::{self, col};
use laravel::str::Uuid;
use oxleaf::Error;
use serde_json::{Value, json};

use crate::catalog::db_failed;
use crate::models::{Company, CustomerGroup};
use crate::ops::errors::{self, Problems};

/// The customer group `id`.
///
/// # Errors
///
/// `NotFound` for a group that does not exist.
pub(crate) async fn find_group(id: Uuid) -> Result<CustomerGroup, Error> {
    CustomerGroup::query()
        .use_write_connection()
        .filter(CustomerGroup::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("customer_group", id))
}

/// The company `id`.
///
/// # Errors
///
/// `NotFound` for a company that does not exist.
pub(crate) async fn find_company(id: Uuid) -> Result<Company, Error> {
    Company::query()
        .use_write_connection()
        .filter(Company::id.eq(id))
        .first()
        .await
        .map_err(db_failed)?
        .ok_or_else(|| errors::not_found("company", id))
}

/// Whether a group other than `except` has the handle `handle`.
pub(crate) async fn handle_taken(handle: &str, except: Option<Uuid>) -> Result<bool, Error> {
    let holder: Option<CustomerGroup> = CustomerGroup::query()
        .use_write_connection()
        .filter(CustomerGroup::handle.eq(handle))
        .first()
        .await
        .map_err(db_failed)?;
    Ok(holder.is_some_and(|holder| Some(holder.id) != except))
}

/// Whether the customer group `id` exists.
pub(crate) async fn group_exists(id: Uuid) -> Result<bool, Error> {
    let count = CustomerGroup::query()
        .use_write_connection()
        .filter(CustomerGroup::id.eq(id))
        .count()
        .await
        .map_err(db_failed)?;
    Ok(count > 0)
}

/// `validation.required` at `path` for a name that is empty or only white space.
pub(crate) fn check_name(problems: &mut Problems, path: &str, name: &str) {
    if name.trim().is_empty() {
        problems.add(path, "validation.required");
    }
}

/// The companies in the group `group`, by name, as `InUse` usages.
pub(crate) async fn companies_in(group: Uuid) -> Result<Vec<Value>, Error> {
    let rows: Vec<(Uuid, String)> = db::table("commerce_companies")
        .use_write_connection()
        .select(["id", "name"])
        .filter(col("customer_group_id").eq(group))
        .order_by(col("name"))
        .order_by(col("id"))
        .get()
        .await
        .map_err(db_failed)?;
    Ok(rows
        .into_iter()
        .map(|(company, name)| json!({ "company": company, "name": name }))
        .collect())
}

/// The price lists whose `column` (`customer_group_id` or `company_id`) is `id`, by handle, as
/// `InUse` usages.
pub(crate) async fn price_lists_of(column: &str, id: Uuid) -> Result<Vec<Value>, Error> {
    let rows: Vec<(Uuid, String)> = db::table("commerce_price_lists")
        .use_write_connection()
        .select(["id", "handle"])
        .filter(col(column).eq(id))
        .order_by(col("handle"))
        .get()
        .await
        .map_err(db_failed)?;
    Ok(rows
        .into_iter()
        .map(|(list, handle)| json!({ "price_list": list, "handle": handle }))
        .collect())
}

/// `Err(InUse)` for the record of `resource` named `label` when `usages` is not empty.
pub(crate) fn refuse_when_used(
    resource: &str,
    label: &str,
    usages: Vec<Value>,
) -> Result<(), Error> {
    if usages.is_empty() {
        return Ok(());
    }
    let total = u32::try_from(usages.len()).unwrap_or(u32::MAX);
    Err(errors::in_use(resource, label, usages, total))
}
