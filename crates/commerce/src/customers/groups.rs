//! The customer group writes (spec `catalog.md` 6 and 11): `CreateCustomerGroup`,
//! `UpdateCustomerGroup` and `DeleteCustomerGroup`.

use laravel::db::{self, col, values};
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::CustomerGroupId;
use serde::Deserialize;
use serde_json::json;

use super::reads::{CustomerGroupView, group_view};
use super::{check_name, companies_in, find_group, handle_taken, price_lists_of, refuse_when_used};
use crate::catalog::{UniqueIndex, db_failed, next_version, taken_or_failed};
use crate::messages;
use crate::models::CustomerGroup;
use crate::ops::errors::Problems;
use crate::ops::input::{Handle, check_base, lost_race};

/// The table of customer groups.
const GROUPS: &str = "commerce_customer_groups";

/// The handles of customer groups.
const HANDLE_INDEX: UniqueIndex = UniqueIndex {
    postgres: "commerce_customer_groups_handle_unique",
    sqlite: "commerce_customer_groups.handle",
};
use crate::events::{CustomerGroupCreated, CustomerGroupDeleted, CustomerGroupUpdated};
use crate::ops::{OpCx, Target, changed};

/// The input of `commerce_customer_group_create`: a group such as `dealers`, with a handle no
/// other group has.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateCustomerGroup {
    pub(crate) handle: Handle,
    pub(crate) name: String,
}

impl CreateCustomerGroup {
    /// Checks the name and that the handle is free.
    ///
    /// # Errors
    ///
    /// `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        let mut problems = Problems::default();
        check_name(&mut problems, "name", &self.name);
        if handle_taken(&self.handle, None).await? {
            problems.add("handle", messages::HANDLE_TAKEN);
        }
        problems.finish()
    }

    /// Stores the group at version 1.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<CustomerGroupView>, Error> {
        self.validate(cx).await?;
        let group = laravel::model::create!(CustomerGroup {
            handle: self.handle.to_string(),
            name: self.name,
            version: 1,
            created_at: cx.now,
            updated_at: cx.now,
            updated_by_kind: cx.updated_by_kind().to_owned(),
            updated_by_id: cx.updated_by_id(),
        })
        .await
        .map_err(taken_or_failed(
            HANDLE_INDEX,
            "handle",
            messages::HANDLE_TAKEN,
        ))?;
        let id = group.id;
        let view = group_view(group)?;
        let label = view.handle.clone();
        let event = CustomerGroupCreated {
            meta: cx.event_meta(),
            customer_group: view.id,
        };
        Ok(changed(
            view,
            Target::CustomerGroup,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }
}

/// The input of `commerce_customer_group_delete`. Refused while a company or a price list uses the
/// group.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteCustomerGroup {
    pub(crate) customer_group: CustomerGroupId,
    pub(crate) base_version: Version,
}

impl DeleteCustomerGroup {
    /// Checks the group, its version and that nothing uses it.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `InUse` with the companies in the group, by name, and the
    /// price lists of the group, by handle.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Deletes the group.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<CustomerGroupView>, Error> {
        let group = self.check().await?;
        let id = group.id;
        let deleted = db::table("commerce_customer_groups")
            .filter(col("id").eq(id) & col("version").eq(group.version))
            .delete()
            .await
            .map_err(db_failed)?;
        if deleted == 0 {
            return Err(lost_race(GROUPS, "customer_group", id, self.base_version).await);
        }
        let view = group_view(group)?;
        let label = view.handle.clone();
        let event = CustomerGroupDeleted {
            meta: cx.event_meta(),
            customer_group: view.id,
        };
        Ok(changed(
            view,
            Target::CustomerGroup,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }

    async fn check(&self) -> Result<CustomerGroup, Error> {
        let group = find_group(self.customer_group.0).await?;
        check_base("customer_group", self.base_version, &group)?;
        let mut usages = companies_in(group.id).await?;
        usages.extend(price_lists_of("customer_group_id", group.id).await?);
        refuse_when_used("customer_group", &group.handle, usages)?;
        Ok(group)
    }
}

/// The input of `commerce_customer_group_update`: a new handle, which no other group may have,
/// and a new name.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateCustomerGroup {
    pub(crate) customer_group: CustomerGroupId,
    pub(crate) base_version: Version,
    pub(crate) handle: Option<Handle>,
    pub(crate) name: Option<String>,
}

impl UpdateCustomerGroup {
    /// Checks the group, its version, the name and that the new handle is free.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Writes the handle and the name that differ from the stored ones, at the next version.
    /// Nothing changes when both are as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<CustomerGroupView>, Error> {
        let group = self.check().await?;
        let id = group.id;
        let handle = self
            .handle
            .map(|handle| handle.to_string())
            .filter(|handle| *handle != group.handle);
        let name = self.name.filter(|name| *name != group.name);
        let mut changes = Vec::new();
        let row = || {
            db::table("commerce_customer_groups")
                .filter(col("id").eq(id) & col("version").eq(group.version))
        };
        if let Some(handle) = &handle {
            changes.push("handle");
            row()
                .update(values! { handle: handle.as_str() })
                .await
                .map_err(taken_or_failed(
                    HANDLE_INDEX,
                    "handle",
                    messages::HANDLE_TAKEN,
                ))?;
        }
        if let Some(name) = &name {
            changes.push("name");
            row()
                .update(values! { name: name.as_str() })
                .await
                .map_err(db_failed)?;
        }
        if changes.is_empty() {
            return Ok(Outcome::unchanged(group_view(group)?));
        }
        let written = row()
            .update(values! { version: next_version(group.version)?, updated_at: cx.now, updated_by_kind: cx.updated_by_kind(), updated_by_id: cx.updated_by_id() })
            .await
            .map_err(db_failed)?;
        if written == 0 {
            return Err(lost_race(GROUPS, "customer_group", id, self.base_version).await);
        }
        let view = group_view(find_group(id).await?)?;
        let label = view.handle.clone();
        let event = CustomerGroupUpdated {
            meta: cx.event_meta(),
            customer_group: view.id,
        };
        Ok(changed(
            view,
            Target::CustomerGroup,
            Some(id),
            label,
            json!({ "changed": changes }),
            event,
        ))
    }

    async fn check(&self) -> Result<CustomerGroup, Error> {
        let group = find_group(self.customer_group.0).await?;
        check_base("customer_group", self.base_version, &group)?;
        let mut problems = Problems::default();
        if let Some(handle) = &self.handle
            && handle_taken(handle, Some(group.id)).await?
        {
            problems.add("handle", messages::HANDLE_TAKEN);
        }
        if let Some(name) = &self.name {
            check_name(&mut problems, "name", name);
        }
        problems.finish()?;
        Ok(group)
    }
}
