//! The reads of customer groups and companies (spec `catalog.md` 12):
//! `commerce_customer_group_list`, `commerce_customer_group_get`, `commerce_company_list` and
//! `commerce_company_get`.

use laravel::db;
use laravel::time::Timestamp;
use oxleaf::Error;
use oxleaf::query::Page;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::{CompanyId, CustomerGroupId};
use serde::{Deserialize, Serialize};

use super::{find_company, find_group};
use crate::catalog::db_failed;
use crate::models::{Company, CustomerGroup};
use crate::ops::input::{Paging, WireTime, stored_version};

/// A customer group as the reads and the group actions return it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct CustomerGroupView {
    /// The record key.
    pub(crate) id: CustomerGroupId,
    pub(crate) handle: String,
    pub(crate) name: String,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) updated_at: Timestamp,
}

/// The view of a stored group.
///
/// # Errors
///
/// `Internal` when the stored row holds no version.
pub(crate) fn group_view(group: CustomerGroup) -> Result<CustomerGroupView, Error> {
    Ok(CustomerGroupView {
        id: CustomerGroupId(group.id),
        handle: group.handle,
        name: group.name,
        version: stored_version(group.version)?,
        created_at: group.created_at,
        updated_at: group.updated_at,
    })
}

/// The input of `commerce_customer_group_get`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CustomerGroupGet {
    pub(crate) customer_group: CustomerGroupId,
}

impl CustomerGroupGet {
    /// The group with its `version`.
    ///
    /// # Errors
    ///
    /// `NotFound` for a group that does not exist; `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<CustomerGroupView, Error> {
        group_view(find_group(self.customer_group.0).await?)
    }
}

/// A company as the reads and the company actions return it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, schemars::JsonSchema)]
pub(crate) struct CompanyView {
    /// The record key.
    pub(crate) id: CompanyId,
    pub(crate) name: String,
    /// As it was given.
    pub(crate) vat_number: Option<String>,
    pub(crate) customer_group: Option<CustomerGroupId>,
    pub(crate) version: Version,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) created_at: Timestamp,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    pub(crate) updated_at: Timestamp,
}

/// The view of a stored company.
///
/// # Errors
///
/// `Internal` when the stored row holds no version.
pub(crate) fn company_view(company: Company) -> Result<CompanyView, Error> {
    Ok(CompanyView {
        id: CompanyId(company.id),
        name: company.name,
        vat_number: company.vat_number,
        customer_group: company.customer_group_id.map(CustomerGroupId),
        version: stored_version(company.version)?,
        created_at: company.created_at,
        updated_at: company.updated_at,
    })
}

/// The input of `commerce_company_get`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompanyGet {
    pub(crate) company: CompanyId,
}

impl CompanyGet {
    /// The company with its `version`.
    ///
    /// # Errors
    ///
    /// `NotFound` for a company that does not exist; `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<CompanyView, Error> {
        company_view(find_company(self.company.0).await?)
    }
}

/// The order of `commerce_customer_group_list`: by handle (the default), by name, or the most
/// recently changed first. The handle breaks every tie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
pub(crate) enum CustomerGroupSort {
    #[default]
    #[serde(rename = "handle")]
    Handle,
    #[serde(rename = "name")]
    Name,
    #[serde(rename = "-updated_at")]
    UpdatedAtDesc,
}

/// The input of `commerce_customer_group_list`: a page of groups, found by `q`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CustomerGroupList {
    /// The start of the handle or of the name, case sensitive.
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) sort: CustomerGroupSort,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl CustomerGroupList {
    /// The page of groups.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a page or page size out of range; `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<Page<CustomerGroupView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let total = self.matching().count().await.map_err(db_failed)?;
        let ordered = match self.sort {
            CustomerGroupSort::Handle => self.matching(),
            CustomerGroupSort::Name => self.matching().order_by(CustomerGroup::name.asc()),
            CustomerGroupSort::UpdatedAtDesc => {
                self.matching().order_by(CustomerGroup::updated_at.desc())
            }
        };
        let groups = ordered
            .order_by(CustomerGroup::handle.asc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        let items = groups
            .into_iter()
            .map(group_view)
            .collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }

    /// The groups that match `q`.
    fn matching(&self) -> db::Builder<CustomerGroup> {
        let mut query = CustomerGroup::query().use_write_connection();
        if let Some(prefix) = self.q.as_deref().filter(|prefix| !prefix.is_empty()) {
            // Compared by code point on both databases, as `commerce_variant_list`'s `q` is:
            // `like` ignores case on Postgres, and `glob` on SQLite reads `*`, `?` and `[` as
            // patterns. Integers bind as `bigint`, and Postgres has no
            // `substr(text, integer, bigint)`.
            let length = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
            query = query.filter(
                db::raw!("substr(handle, 1, cast({length} as integer)) = {prefix}")
                    | db::raw!("substr(name, 1, cast({length} as integer)) = {prefix}"),
            );
        }
        query
    }
}

/// The order of `commerce_company_list`: by name (the default) or the most recently changed
/// first. The name, then the id, breaks every tie.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
pub(crate) enum CompanySort {
    #[default]
    #[serde(rename = "name")]
    Name,
    #[serde(rename = "-updated_at")]
    UpdatedAtDesc,
}

/// The input of `commerce_company_list`: a page of companies, filtered by `customer_group`.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CompanyList {
    pub(crate) customer_group: Option<CustomerGroupId>,
    /// The start of the name, case sensitive.
    pub(crate) q: Option<String>,
    #[serde(default)]
    pub(crate) sort: CompanySort,
    pub(crate) page: Option<u32>,
    pub(crate) per_page: Option<u32>,
}

impl CompanyList {
    /// The page of matching companies.
    ///
    /// # Errors
    ///
    /// `InvalidInput` for a page or page size out of range; `Internal` when the database fails.
    pub(crate) async fn run(self) -> Result<Page<CompanyView>, Error> {
        let paging = Paging::checked(self.page, self.per_page)?;
        let total = self.matching().count().await.map_err(db_failed)?;
        let ordered = match self.sort {
            CompanySort::Name => self.matching(),
            CompanySort::UpdatedAtDesc => self.matching().order_by(Company::updated_at.desc()),
        };
        let companies = ordered
            .order_by(Company::name.asc())
            .order_by(Company::id.asc())
            .offset(paging.offset())
            .limit(paging.limit())
            .get()
            .await
            .map_err(db_failed)?;
        let items = companies
            .into_iter()
            .map(company_view)
            .collect::<Result<_, _>>()?;
        Ok(paging.page(items, total))
    }

    /// The companies that match the filters.
    fn matching(&self) -> db::Builder<Company> {
        let mut query = Company::query().use_write_connection();
        if let Some(group) = self.customer_group {
            query = query.filter(Company::customer_group_id.eq(group.0));
        }
        if let Some(prefix) = self.q.as_deref().filter(|prefix| !prefix.is_empty()) {
            // As in `CustomerGroupList::matching`.
            let length = i64::try_from(prefix.chars().count()).unwrap_or(i64::MAX);
            query = query.filter(db::raw!(
                "substr(name, 1, cast({length} as integer)) = {prefix}"
            ));
        }
        query
    }
}
