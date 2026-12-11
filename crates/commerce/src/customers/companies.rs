//! The company writes (spec `catalog.md` 6 and 11): `CreateCompany`, `UpdateCompany` and
//! `DeleteCompany`.

use laravel::db::{self, col, values};
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{CompanyId, CustomerGroupId};
use serde::Deserialize;
use serde_json::json;

use super::reads::{CompanyView, company_view};
use super::{check_name, find_company, group_exists, price_lists_of, refuse_when_used};
use crate::catalog::{db_failed, next_version};
use crate::messages;
use crate::models::Company;
use crate::ops::errors::Problems;
use crate::ops::input::{Change, check_base, lost_race};

/// The table of companies.
const COMPANIES: &str = "commerce_companies";
use crate::events::{CompanyCreated, CompanyDeleted, CompanyUpdated};
use crate::ops::{OpCx, Target, changed};

/// The input of `commerce_company_create`: a business customer, in at most one customer group.
/// `vat_number` is stored as given.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateCompany {
    pub(crate) name: String,
    pub(crate) vat_number: Option<String>,
    pub(crate) customer_group: Option<CustomerGroupId>,
}

impl CreateCompany {
    /// Checks the name and that the group exists.
    ///
    /// # Errors
    ///
    /// `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        let mut problems = Problems::default();
        check_name(&mut problems, "name", &self.name);
        check_group(&mut problems, self.customer_group).await?;
        problems.finish()
    }

    /// Stores the company at version 1.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<CompanyView>, Error> {
        self.validate(cx).await?;
        let company = laravel::model::create!(Company {
            name: self.name,
            vat_number: self.vat_number,
            customer_group_id: self.customer_group.map(|group| group.0),
            version: 1,
            created_at: cx.now,
            updated_at: cx.now,
            updated_by_kind: cx.updated_by_kind().to_owned(),
            updated_by_id: cx.updated_by_id(),
        })
        .await
        .map_err(db_failed)?;
        let id = company.id;
        let view = company_view(company)?;
        let label = view.name.clone();
        let event = CompanyCreated {
            meta: cx.event_meta(),
            company: view.id,
        };
        Ok(changed(
            view,
            Target::Company,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }
}

/// `commerce.customer_group.unknown` at `customer_group` for a group that does not exist.
async fn check_group(problems: &mut Problems, group: Option<CustomerGroupId>) -> Result<(), Error> {
    if let Some(group) = group
        && !group_exists(group.0).await?
    {
        problems.add("customer_group", messages::CUSTOMER_GROUP_UNKNOWN);
    }
    Ok(())
}

/// The input of `commerce_company_delete`. Refused while a price list is for the company.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteCompany {
    pub(crate) company: CompanyId,
    pub(crate) base_version: Version,
}

impl DeleteCompany {
    /// Checks the company, its version and that no price list is for it.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `InUse` with the price lists of the company, by handle.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Deletes the company.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<CompanyView>, Error> {
        let company = self.check().await?;
        let id = company.id;
        let deleted = db::table("commerce_companies")
            .filter(col("id").eq(id) & col("version").eq(company.version))
            .delete()
            .await
            .map_err(db_failed)?;
        if deleted == 0 {
            return Err(lost_race(COMPANIES, "company", id, self.base_version).await);
        }
        let view = company_view(company)?;
        let label = view.name.clone();
        let event = CompanyDeleted {
            meta: cx.event_meta(),
            company: view.id,
        };
        Ok(changed(
            view,
            Target::Company,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }

    async fn check(&self) -> Result<Company, Error> {
        let company = find_company(self.company.0).await?;
        check_base("company", self.base_version, &company)?;
        let usages = price_lists_of("company_id", company.id).await?;
        refuse_when_used("company", &company.name, usages)?;
        Ok(company)
    }
}

/// The input of `commerce_company_update`: a new name, VAT number and customer group. A field left
/// out keeps its value; `null` clears the VAT number or takes the company out of its group.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateCompany {
    pub(crate) company: CompanyId,
    pub(crate) base_version: Version,
    pub(crate) name: Option<String>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) vat_number: Change<String>,
    #[serde(default)]
    #[schemars(extend("x-oxleaf-nullable" = true))]
    pub(crate) customer_group: Change<CustomerGroupId>,
}

impl UpdateCompany {
    /// Checks the company, its version, the name and that the new group exists.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Writes the fields that differ from the stored ones, at the next version. Nothing changes
    /// when all are as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<CompanyView>, Error> {
        let company = self.check().await?;
        let id = company.id;
        let name = self.name.filter(|name| *name != company.name);
        let vat_number = match self.vat_number {
            Change::Set(vat_number) if vat_number != company.vat_number => Some(vat_number),
            _ => None,
        };
        let customer_group = match self.customer_group {
            Change::Set(group) if group.map(|group| group.0) != company.customer_group_id => {
                Some(group.map(|group| group.0))
            }
            _ => None,
        };
        let mut changes = Vec::new();
        let row = || {
            db::table("commerce_companies")
                .filter(col("id").eq(id) & col("version").eq(company.version))
        };
        if let Some(name) = &name {
            changes.push("name");
            row()
                .update(values! { name: name.as_str() })
                .await
                .map_err(db_failed)?;
        }
        if let Some(vat_number) = vat_number {
            changes.push("vat_number");
            row()
                .update(values! { vat_number: vat_number })
                .await
                .map_err(db_failed)?;
        }
        if let Some(customer_group) = customer_group {
            changes.push("customer_group");
            row()
                .update(values! { customer_group_id: customer_group })
                .await
                .map_err(db_failed)?;
        }
        if changes.is_empty() {
            return Ok(Outcome::unchanged(company_view(company)?));
        }
        let written = row()
            .update(values! { version: next_version(company.version)?, updated_at: cx.now, updated_by_kind: cx.updated_by_kind(), updated_by_id: cx.updated_by_id() })
            .await
            .map_err(db_failed)?;
        if written == 0 {
            return Err(lost_race(COMPANIES, "company", id, self.base_version).await);
        }
        let view = company_view(find_company(id).await?)?;
        let label = view.name.clone();
        let event = CompanyUpdated {
            meta: cx.event_meta(),
            company: view.id,
        };
        Ok(changed(
            view,
            Target::Company,
            Some(id),
            label,
            json!({ "changed": changes }),
            event,
        ))
    }

    async fn check(&self) -> Result<Company, Error> {
        let company = find_company(self.company.0).await?;
        check_base("company", self.base_version, &company)?;
        let mut problems = Problems::default();
        if let Some(name) = &self.name {
            check_name(&mut problems, "name", name);
        }
        check_group(&mut problems, self.customer_group.value()).await?;
        problems.finish()?;
        Ok(company)
    }
}
