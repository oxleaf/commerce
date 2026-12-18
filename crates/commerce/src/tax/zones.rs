//! The tax zone writes: `CreateTaxZone`, `UpdateTaxZone` and `DeleteTaxZone`.

use std::collections::BTreeSet;

use laravel::db::{self, col, values};
use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::Outcome;
use oxleaf::schema::Problem;
use oxleaf::storage::Version;
use oxleaf_commerce_pricing::Destination;
use serde::Deserialize;
use serde_json::json;

use super::reads::{TaxZoneView, stored_zone_view, zone_view};
use super::{MEMBERS, RATES, ZONES, handle_taken, lock_zone, members_of, stored_member};
use crate::catalog::{UniqueIndex, db_failed, next_version, taken_or_failed};
use crate::customers::check_name;
use crate::events::{TaxZoneCreated, TaxZoneDeleted, TaxZoneUpdated};
use crate::messages;
use crate::models::TaxZone;
use crate::ops::errors::{self, Problems, problem};
use crate::ops::input::{Handle, check_base, lost_race};
use crate::ops::{OpCx, Target, changed};

/// The handles of tax zones.
const HANDLE_INDEX: UniqueIndex = UniqueIndex {
    postgres: "commerce_tax_zones_handle_unique",
    sqlite: "commerce_tax_zones.handle",
};

/// The input of `commerce_tax_zone_create`: a zone such as `de`, with a handle no other zone has,
/// and the places it covers, none of which another zone holds.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateTaxZone {
    pub(crate) handle: Handle,
    pub(crate) name: String,
    /// The places the zone covers: `[{ "country": "ES", "region": "ES-CN" }]`, an assigned country
    /// code and, optionally, a region of that country.
    pub(crate) members: Vec<Destination>,
}

impl CreateTaxZone {
    /// Checks the name, that the handle is free and the members.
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
        check_members(&mut problems, &self.members, None).await?;
        problems.finish()
    }

    /// Stores the zone at version 1, with its members.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<TaxZoneView>, Error> {
        self.validate(cx).await?;
        let zone = laravel::model::create!(TaxZone {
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
        let id = zone.id;
        write_members(id, &self.members).await?;
        let view = zone_view(zone, sorted(self.members))?;
        let label = view.handle.clone();
        let event = TaxZoneCreated {
            meta: cx.event_meta(),
            tax_zone: id,
        };
        Ok(changed(
            view,
            Target::TaxZone,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }
}

/// The input of `commerce_tax_zone_update`: a new handle, which no other zone may have, a new
/// name, and the members as they should be, which replace the stored ones as a whole.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct UpdateTaxZone {
    pub(crate) tax_zone: Uuid,
    pub(crate) base_version: Version,
    pub(crate) handle: Option<Handle>,
    pub(crate) name: Option<String>,
    /// The places the zone covers, as they should be.
    pub(crate) members: Option<Vec<Destination>>,
}

impl UpdateTaxZone {
    /// Checks the zone, its version, the name, that the new handle is free and the members.
    ///
    /// # Errors
    ///
    /// `NotFound`, `StaleVersion`, then `ValidationFailed` with the problems.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Writes the handle, name and members that differ from the stored ones, at the next version.
    /// Nothing changes when all are as stored.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<TaxZoneView>, Error> {
        let zone = self.check().await?;
        let id = zone.id;
        let stored = members_of(&[id]).await?.remove(&id).unwrap_or_default();
        let handle = self
            .handle
            .map(|handle| handle.to_string())
            .filter(|handle| *handle != zone.handle);
        let name = self.name.filter(|name| *name != zone.name);
        let members = self
            .members
            .filter(|members| keys(&sorted(members.clone())) != keys(&stored));
        let mut changes = Vec::new();
        let row = || db::table(ZONES).filter(col("id").eq(id) & col("version").eq(zone.version));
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
        if let Some(members) = &members {
            changes.push("members");
            db::table(MEMBERS)
                .filter(col("zone_id").eq(id))
                .delete()
                .await
                .map_err(db_failed)?;
            write_members(id, members).await?;
        }
        if changes.is_empty() {
            return Ok(Outcome::unchanged(zone_view(zone, stored)?));
        }
        let written = row()
            .update(values! { version: next_version(zone.version)?, updated_at: cx.now, updated_by_kind: cx.updated_by_kind(), updated_by_id: cx.updated_by_id() })
            .await
            .map_err(db_failed)?;
        if written == 0 {
            return Err(lost_race(ZONES, "tax_zone", id, self.base_version).await);
        }
        let view = stored_zone_view(id).await?;
        let label = view.handle.clone();
        let event = TaxZoneUpdated {
            meta: cx.event_meta(),
            tax_zone: id,
        };
        Ok(changed(
            view,
            Target::TaxZone,
            Some(id),
            label,
            json!({ "changed": changes }),
            event,
        ))
    }

    async fn check(&self) -> Result<TaxZone, Error> {
        let zone = lock_zone(self.tax_zone).await?;
        check_base("tax_zone", self.base_version, &zone)?;
        let mut problems = Problems::default();
        if let Some(name) = &self.name {
            check_name(&mut problems, "name", name);
        }
        if let Some(handle) = &self.handle
            && handle_taken(handle, Some(zone.id)).await?
        {
            problems.add("handle", messages::HANDLE_TAKEN);
        }
        if let Some(members) = &self.members {
            check_members(&mut problems, members, Some(zone.id)).await?;
        }
        problems.finish()?;
        Ok(zone)
    }
}

/// The input of `commerce_tax_zone_delete`. The zone's members and rates go with it; orders keep
/// the tax they were placed with, so nothing else refers to them.
#[derive(Clone, Debug, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct DeleteTaxZone {
    pub(crate) tax_zone: Uuid,
    pub(crate) base_version: Version,
}

impl DeleteTaxZone {
    /// Checks the zone and its version.
    ///
    /// # Errors
    ///
    /// `NotFound`, then `StaleVersion`.
    pub(crate) async fn validate(&self, _cx: &OpCx<'_>) -> Result<(), Error> {
        self.check().await.map(drop)
    }

    /// Deletes the zone with its members and rates.
    ///
    /// # Errors
    ///
    /// The errors of [`Self::validate`], checked again; `Internal` when the database fails.
    pub(crate) async fn execute(self, cx: &OpCx<'_>) -> Result<Outcome<TaxZoneView>, Error> {
        let zone = self.check().await?;
        let id = zone.id;
        let members = members_of(&[id]).await?.remove(&id).unwrap_or_default();
        for table in [RATES, MEMBERS] {
            db::table(table)
                .filter(col("zone_id").eq(id))
                .delete()
                .await
                .map_err(db_failed)?;
        }
        let deleted = db::table(ZONES)
            .filter(col("id").eq(id) & col("version").eq(zone.version))
            .delete()
            .await
            .map_err(db_failed)?;
        if deleted == 0 {
            return Err(lost_race(ZONES, "tax_zone", id, self.base_version).await);
        }
        let view = zone_view(zone, members)?;
        let label = view.handle.clone();
        let event = TaxZoneDeleted {
            meta: cx.event_meta(),
            tax_zone: id,
        };
        Ok(changed(
            view,
            Target::TaxZone,
            Some(id),
            label,
            json!({}),
            event,
        ))
    }

    async fn check(&self) -> Result<TaxZone, Error> {
        let zone = lock_zone(self.tax_zone).await?;
        check_base("tax_zone", self.base_version, &zone)?;
        Ok(zone)
    }
}

/// Checks the members of the zone `zone` (`None` for a new zone): each at most once
/// (`members.<i>` / `validation.duplicate`) and none held by another zone (`members.<i>` /
/// `commerce.taxZone.member.taken`, with that zone's handle as the argument `zone`).
async fn check_members(
    problems: &mut Problems,
    members: &[Destination],
    zone: Option<Uuid>,
) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    for (index, member) in members.iter().enumerate() {
        let path = format!("members.{index}");
        let (country, region) = stored_member(member);
        if !seen.insert((country.clone(), region.clone())) {
            problems.add(path, "validation.duplicate");
            continue;
        }
        if let Some(holder) = holder_of(&country, &region, zone).await? {
            problems.push(member_taken(path, &holder));
        }
    }
    Ok(())
}

/// The handle of the zone other than `zone` that holds the member (`country`, `region`), if any.
async fn holder_of(
    country: &str,
    region: &str,
    zone: Option<Uuid>,
) -> Result<Option<String>, Error> {
    let mut holder = db::table(format!("{MEMBERS} as m"))
        .use_write_connection()
        .join(format!("{ZONES} as z"), col("z.id").eq(col("m.zone_id")))
        .select(["z.handle"])
        .filter(col("m.country").eq(country) & col("m.region").eq(region));
    if let Some(zone) = zone {
        holder = holder.filter(col("m.zone_id").ne(zone));
    }
    holder.first().await.map_err(db_failed)
}

/// The problem at `path` for a member the zone `holder` holds.
fn member_taken(path: String, holder: &str) -> Problem {
    problem(path, messages::TAX_ZONE_MEMBER_TAKEN).with("zone", holder)
}

/// Stores `members`, in the order of the input, as members of the zone `id`.
///
/// A member another zone took since it was checked is skipped by the insert, so the transaction
/// stays usable to read which zone holds it.
///
/// # Errors
///
/// `ValidationFailed` with `members.<i>` / `commerce.taxZone.member.taken`, with the holding
/// zone's handle as the argument `zone`, when another zone took a member since it was checked;
/// `Internal` when the database fails otherwise.
async fn write_members(id: Uuid, members: &[Destination]) -> Result<(), Error> {
    for (index, member) in members.iter().enumerate() {
        let (country, region) = stored_member(member);
        let row = || values! { zone_id: id, country: country.as_str(), region: region.as_str() };
        let inserted = db::table(MEMBERS)
            .insert_or_ignore([row()])
            .await
            .map_err(db_failed)?;
        if inserted > 0 {
            continue;
        }
        match holder_of(&country, &region, Some(id)).await? {
            Some(holder) => {
                return Err(errors::validation_failed(vec![member_taken(
                    format!("members.{index}"),
                    &holder,
                )]));
            }
            // The holder let the member go in between: insert it once more.
            None => db::table(MEMBERS)
                .insert(row())
                .await
                .map(drop)
                .map_err(db_failed)?,
        }
    }
    Ok(())
}

/// `members` in the order the views list them: by country, then region, the whole country first.
fn sorted(mut members: Vec<Destination>) -> Vec<Destination> {
    members.sort_by_key(stored_member);
    members
}

/// The stored form of `members`, to compare them.
fn keys(members: &[Destination]) -> Vec<(String, String)> {
    members.iter().map(stored_member).collect()
}

#[cfg(test)]
mod tests {
    use laravel::db::{self, col};
    use oxleaf::ErrorKind;
    use oxleaf_commerce_pricing::Destination;
    use serde_json::json;

    use super::{ZONES, write_members};
    use crate::tests::fixture;

    #[laravel::test]
    async fn a_member_another_zone_took_after_the_check_is_refused_naming_that_zone() {
        let app = fixture::taxes().await;

        // The check passed before `nl` took NL: the write itself finds the member taken.
        let error = app
            .scope(async || {
                let de: laravel::str::Uuid = db::table(ZONES)
                    .select(["id"])
                    .filter(col("handle").eq("de"))
                    .first()
                    .await
                    .expect("the zone is read")
                    .expect("the zone de");
                let members = [
                    Destination::in_country("PT".parse().expect("a country")),
                    Destination::in_country("NL".parse().expect("a country")),
                ];
                write_members(de, &members).await
            })
            .await
            .expect_err("NL belongs to the zone nl");

        assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
        assert_eq!(
            error.to_json()["error"]["problems"],
            json!([{
                "path": "members.1",
                "key": "commerce.taxZone.member.taken",
                "args": { "zone": "nl" },
                "tier": "save",
            }])
        );
    }
}
