//! The acceptance tests of customer groups and companies (spec `catalog.md` 6), on the `catalog`
//! fixture.

use std::time::Duration;

use laravel::str::Uuid;
use oxleaf::action::ErrorKind;
use oxleaf::query::Page;
use oxleaf::testing::TestApp;
use oxleaf_commerce_pricing::CustomerGroupId;
use serde_json::{Value, json};

use super::fixture::{self, dispatch};
use crate::customers::companies::{CreateCompany, DeleteCompany, UpdateCompany};
use crate::customers::groups::{CreateCustomerGroup, DeleteCustomerGroup, UpdateCustomerGroup};
use crate::customers::reads::{
    CompanyGet, CompanyList, CompanyView, CustomerGroupGet, CustomerGroupList, CustomerGroupView,
};
use crate::models::{PriceList, PriceListKind, PriceListStatus};
use crate::ops::decode::decode;

/// Stores the price list `handle` of `kind` for the group or the company. Price lists have no
/// operation yet, so the row is written directly.
async fn price_list(
    app: &TestApp,
    handle: &str,
    kind: PriceListKind,
    customer_group: Option<Uuid>,
    company: Option<Uuid>,
) -> Uuid {
    app.scope(async || {
        laravel::model::create!(PriceList {
            handle: handle,
            name: handle,
            kind: kind,
            customer_group_id: customer_group,
            company_id: company,
            base_currency: "EUR",
            prices_include_tax: false,
            status: PriceListStatus::Active,
            starts_at: None,
            ends_at: None,
            version: 1,
            updated_by_kind: "system",
            updated_by_id: None,
        })
        .await
    })
    .await
    .expect("the price list is stored")
    .id
}

fn json_of(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("serializes")
}

fn problems(error: &oxleaf::Error) -> Value {
    assert_eq!(error.kind, ErrorKind::ValidationFailed, "{error:?}");
    error.to_json()["error"]["problems"].clone()
}

fn one_problem(path: &str, key: &str) -> Value {
    json!([{ "path": path, "key": key, "args": {}, "tier": "save" }])
}

#[laravel::test]
async fn a_created_group_is_stored_at_version_1() {
    let app = fixture::catalog().await;

    let created = dispatch!(
        &app,
        CreateCustomerGroup,
        json!({ "handle": "dealers", "name": "Dealers" })
    )
    .expect("created");
    let read: CustomerGroupGet =
        decode(json!({ "customer_group": created.output.id })).expect("decodes");
    let got = app.scope(async || read.run().await).await.expect("found");

    assert!(created.changed);
    assert_eq!(got, created.output);
    let target = created.audit.target.expect("a target");
    assert_eq!(target.kind.as_str(), "commerce.customer_group");
    assert_eq!(target.label, "dealers");
    let got = json_of(&got);
    assert_eq!(got["handle"], "dealers");
    assert_eq!(got["name"], "Dealers");
    assert_eq!(got["version"], 1);
}

#[laravel::test]
async fn ac_cust_02_a_group_handle_that_exists_is_taken() {
    let app = fixture::catalog().await;
    fixture::dealers(&app).await;

    let error = dispatch!(
        &app,
        CreateCustomerGroup,
        json!({ "handle": "dealers", "name": "Other dealers" })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        one_problem("handle", "commerce.handle.taken")
    );
}

#[laravel::test]
async fn a_group_needs_a_name() {
    let app = fixture::catalog().await;

    let error = dispatch!(
        &app,
        CreateCustomerGroup,
        json!({ "handle": "dealers", "name": " " })
    )
    .expect_err("refused");

    assert_eq!(problems(&error), one_problem("name", "validation.required"));
}

#[laravel::test]
async fn a_created_company_is_stored_in_its_group_at_version_1() {
    let app = fixture::catalog().await;
    let dealers = fixture::dealers(&app).await;

    let created = dispatch!(
        &app,
        CreateCompany,
        json!({ "name": "Acme", "vat_number": "nl 123", "customer_group": dealers.id })
    )
    .expect("created");
    let read: CompanyGet = decode(json!({ "company": created.output.id })).expect("decodes");
    let got = app.scope(async || read.run().await).await.expect("found");

    assert!(created.changed);
    assert_eq!(got, created.output);
    let target = created.audit.target.expect("a target");
    assert_eq!(target.kind.as_str(), "commerce.company");
    assert_eq!(target.label, "Acme");
    let got = json_of(&got);
    assert_eq!(got["name"], "Acme");
    assert_eq!(got["vat_number"], "nl 123");
    assert_eq!(got["customer_group"], json!(dealers.id));
    assert_eq!(got["version"], 1);
}

#[laravel::test]
async fn a_company_needs_a_name_and_a_group_that_exists() {
    let app = fixture::catalog().await;

    let error = dispatch!(
        &app,
        CreateCompany,
        json!({ "name": "", "customer_group": "0b7c0000-0000-4000-8000-000000000001" })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        json!([
            { "path": "name", "key": "validation.required", "args": {}, "tier": "save" },
            {
                "path": "customer_group",
                "key": "commerce.customer_group.unknown",
                "args": {},
                "tier": "save",
            },
        ])
    );
}

#[laravel::test]
async fn ac_cust_01_a_group_a_company_is_in_cannot_be_deleted() {
    let app = fixture::catalog().await;
    let (dealers, acme) = fixture::dealers_with_acme(&app).await;

    let error = dispatch!(
        &app,
        DeleteCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1 })
    )
    .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::InUse);
    assert_eq!(
        error.to_json()["error"]["usages"],
        json!([{ "company": acme.id, "name": "Acme" }])
    );
    assert_eq!(error.to_json()["error"]["total"], 1);
}

#[laravel::test]
async fn a_group_nothing_uses_is_deleted() {
    let app = fixture::catalog().await;
    let dealers = fixture::dealers(&app).await;

    let deleted = dispatch!(
        &app,
        DeleteCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1 })
    )
    .expect("deleted");
    let read: CustomerGroupGet = decode(json!({ "customer_group": dealers.id })).expect("decodes");
    let error = app
        .scope(async || read.run().await)
        .await
        .expect_err("gone");

    assert!(deleted.changed);
    assert_eq!(deleted.output, dealers);
    assert_eq!(error.kind, ErrorKind::NotFound);
}

#[laravel::test]
async fn a_group_a_price_list_is_for_cannot_be_deleted() {
    let app = fixture::catalog().await;
    let (dealers, acme) = fixture::dealers_with_acme(&app).await;
    dispatch!(&app, CreateCompany, json!({ "name": "Beta" })).expect("a company in no group");
    let list = price_list(
        &app,
        "dealer-prices",
        PriceListKind::Group,
        Some(dealers.id.0),
        None,
    )
    .await;

    let error = dispatch!(
        &app,
        DeleteCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1 })
    )
    .expect_err("refused");

    let error = error.to_json();
    assert_eq!(error["error"]["kind"], "in_use");
    assert_eq!(
        error["error"]["usages"],
        json!([
            { "company": acme.id, "name": "Acme" },
            { "price_list": list, "handle": "dealer-prices" },
        ])
    );
    assert_eq!(error["error"]["total"], 2);
}

#[laravel::test]
async fn a_group_update_writes_its_handle_and_name_at_the_next_version() {
    let app = fixture::catalog().await;
    let dealers = fixture::dealers(&app).await;

    let updated = dispatch!(
        &app,
        UpdateCustomerGroup,
        json!({
            "customer_group": dealers.id,
            "base_version": 1,
            "handle": "resellers",
            "name": "Resellers",
        })
    )
    .expect("updated");
    let read: CustomerGroupGet = decode(json!({ "customer_group": dealers.id })).expect("decodes");
    let got = app.scope(async || read.run().await).await.expect("found");

    assert!(updated.changed);
    assert_eq!(updated.output, got);
    assert_eq!(
        json_of(&updated.audit.details),
        json!({ "changed": ["handle", "name"] })
    );
    let got = json_of(&got);
    assert_eq!(got["handle"], "resellers");
    assert_eq!(got["name"], "Resellers");
    assert_eq!(got["version"], 2);
}

#[laravel::test]
async fn a_group_update_on_an_older_version_is_stale() {
    let app = fixture::catalog().await;
    let dealers = fixture::dealers(&app).await;
    dispatch!(
        &app,
        UpdateCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1, "name": "Resellers" })
    )
    .expect("updated");

    let error = dispatch!(
        &app,
        UpdateCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1, "name": "Partners" })
    )
    .expect_err("stale");
    let read: CustomerGroupGet = decode(json!({ "customer_group": dealers.id })).expect("decodes");
    let got = app.scope(async || read.run().await).await.expect("found");

    assert_eq!(error.kind, ErrorKind::StaleVersion);
    assert_eq!(error.to_json()["error"]["current_version"], 2);
    assert_eq!(got.name, "Resellers");
}

#[laravel::test]
async fn a_group_update_needs_a_free_handle_and_a_name() {
    let app = fixture::catalog().await;
    let dealers = fixture::dealers(&app).await;
    dispatch!(
        &app,
        CreateCustomerGroup,
        json!({ "handle": "resellers", "name": "Resellers" })
    )
    .expect("created");

    let error = dispatch!(
        &app,
        UpdateCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1, "handle": "resellers", "name": "" })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        json!([
            { "path": "handle", "key": "commerce.handle.taken", "args": {}, "tier": "save" },
            { "path": "name", "key": "validation.required", "args": {}, "tier": "save" },
        ])
    );
}

#[laravel::test]
async fn a_group_update_to_what_is_stored_changes_nothing() {
    let app = fixture::catalog().await;
    let dealers = fixture::dealers(&app).await;

    let updated = dispatch!(
        &app,
        UpdateCustomerGroup,
        json!({
            "customer_group": dealers.id,
            "base_version": 1,
            "handle": "dealers",
            "name": "Dealers",
        })
    )
    .expect("unchanged");

    assert!(!updated.changed);
    assert_eq!(updated.output, dealers);
}

#[laravel::test]
async fn a_company_a_price_list_is_for_cannot_be_deleted() {
    let app = fixture::catalog().await;
    let (_, acme) = fixture::dealers_with_acme(&app).await;
    let list = price_list(
        &app,
        "acme-prices",
        PriceListKind::Company,
        None,
        Some(acme.id.0),
    )
    .await;

    let error = dispatch!(
        &app,
        DeleteCompany,
        json!({ "company": acme.id, "base_version": 1 })
    )
    .expect_err("refused");

    assert_eq!(error.kind, ErrorKind::InUse);
    assert_eq!(
        error.to_json()["error"]["usages"],
        json!([{ "price_list": list, "handle": "acme-prices" }])
    );
    assert_eq!(error.to_json()["error"]["total"], 1);
}

#[laravel::test]
async fn a_company_nothing_uses_is_deleted() {
    let app = fixture::catalog().await;
    let (_, acme) = fixture::dealers_with_acme(&app).await;

    let deleted = dispatch!(
        &app,
        DeleteCompany,
        json!({ "company": acme.id, "base_version": 1 })
    )
    .expect("deleted");
    let read: CompanyGet = decode(json!({ "company": acme.id })).expect("decodes");
    let error = app
        .scope(async || read.run().await)
        .await
        .expect_err("gone");

    assert!(deleted.changed);
    assert_eq!(deleted.output, acme);
    assert_eq!(deleted.audit.target.expect("a target").label, "Acme");
    assert_eq!(error.kind, ErrorKind::NotFound);
}

#[laravel::test]
async fn a_company_update_writes_what_it_names_at_the_next_version() {
    let app = fixture::catalog().await;
    let (_, acme) = fixture::dealers_with_acme(&app).await;
    let resellers = dispatch!(
        &app,
        CreateCustomerGroup,
        json!({ "handle": "resellers", "name": "Resellers" })
    )
    .expect("created")
    .output;

    let updated = dispatch!(
        &app,
        UpdateCompany,
        json!({
            "company": acme.id,
            "base_version": 1,
            "name": "Acme Inc.",
            "vat_number": null,
            "customer_group": resellers.id,
        })
    )
    .expect("updated");
    let read: CompanyGet = decode(json!({ "company": acme.id })).expect("decodes");
    let got = app.scope(async || read.run().await).await.expect("found");

    assert!(updated.changed);
    assert_eq!(updated.output, got);
    assert_eq!(
        json_of(&updated.audit.details),
        json!({ "changed": ["name", "vat_number", "customer_group"] })
    );
    assert_eq!(updated.audit.target.expect("a target").label, "Acme Inc.");
    let got = json_of(&got);
    assert_eq!(got["name"], "Acme Inc.");
    assert_eq!(got["vat_number"], Value::Null);
    assert_eq!(got["customer_group"], json!(resellers.id));
    assert_eq!(got["version"], 2);
}

#[laravel::test]
async fn a_company_update_on_an_older_version_is_stale() {
    let app = fixture::catalog().await;
    let (_, acme) = fixture::dealers_with_acme(&app).await;
    dispatch!(
        &app,
        UpdateCompany,
        json!({ "company": acme.id, "base_version": 1, "name": "Acme Inc." })
    )
    .expect("updated");

    let error = dispatch!(
        &app,
        UpdateCompany,
        json!({ "company": acme.id, "base_version": 1, "name": "Acme Ltd." })
    )
    .expect_err("stale");
    let read: CompanyGet = decode(json!({ "company": acme.id })).expect("decodes");
    let got = app.scope(async || read.run().await).await.expect("found");

    assert_eq!(error.kind, ErrorKind::StaleVersion);
    assert_eq!(error.to_json()["error"]["current_version"], 2);
    assert_eq!(got.name, "Acme Inc.");
}

#[laravel::test]
async fn a_company_update_needs_a_name_and_a_group_that_exists() {
    let app = fixture::catalog().await;
    let (_, acme) = fixture::dealers_with_acme(&app).await;

    let error = dispatch!(
        &app,
        UpdateCompany,
        json!({
            "company": acme.id,
            "base_version": 1,
            "name": " ",
            "customer_group": "0b7c0000-0000-4000-8000-000000000001",
        })
    )
    .expect_err("refused");

    assert_eq!(
        problems(&error),
        json!([
            { "path": "name", "key": "validation.required", "args": {}, "tier": "save" },
            {
                "path": "customer_group",
                "key": "commerce.customer_group.unknown",
                "args": {},
                "tier": "save",
            },
        ])
    );
}

#[laravel::test]
async fn a_company_update_to_what_is_stored_changes_nothing() {
    let app = fixture::catalog().await;
    let (dealers, acme) = fixture::dealers_with_acme(&app).await;

    let updated = dispatch!(
        &app,
        UpdateCompany,
        json!({
            "company": acme.id,
            "base_version": 1,
            "name": "Acme",
            "vat_number": "NL123456789B01",
            "customer_group": dealers.id,
        })
    )
    .expect("unchanged");

    assert!(!updated.changed);
    assert_eq!(updated.output, acme);
}

#[laravel::test]
async fn the_group_list_pages_groups_by_handle() {
    let app = fixture::catalog().await;
    fixture::dealers(&app).await;
    for (handle, name) in [("resellers", "Resellers"), ("agents", "Agents")] {
        dispatch!(
            &app,
            CreateCustomerGroup,
            json!({ "handle": handle, "name": name })
        )
        .expect("created");
    }

    let read: CustomerGroupList = decode(json!({ "per_page": 2 })).expect("decodes");
    let first = app.scope(async || read.run().await).await.expect("listed");
    let read: CustomerGroupList = decode(json!({ "page": 2, "per_page": 2 })).expect("decodes");
    let second = app.scope(async || read.run().await).await.expect("listed");

    let handles = |page: &Page<CustomerGroupView>| -> Vec<String> {
        page.items
            .iter()
            .map(|group| group.handle.clone())
            .collect()
    };
    assert_eq!(handles(&first), ["agents", "dealers"]);
    assert_eq!(handles(&second), ["resellers"]);
    assert_eq!((first.total, first.page, first.per_page), (3, 1, 2));
}

#[laravel::test]
async fn the_group_list_finds_groups_by_the_start_of_their_handle_or_name() {
    let app = fixture::catalog().await;
    fixture::dealers(&app).await;
    for (handle, name) in [("resellers", "Resellers"), ("agents", "Dealer agents")] {
        dispatch!(
            &app,
            CreateCustomerGroup,
            json!({ "handle": handle, "name": name })
        )
        .expect("created");
    }

    let read: CustomerGroupList = decode(json!({ "q": "Deal" })).expect("decodes");
    let by_name = app.scope(async || read.run().await).await.expect("listed");
    let read: CustomerGroupList = decode(json!({ "q": "res" })).expect("decodes");
    let by_handle = app.scope(async || read.run().await).await.expect("listed");

    let handles = |page: &Page<CustomerGroupView>| -> Vec<String> {
        page.items
            .iter()
            .map(|group| group.handle.clone())
            .collect()
    };
    assert_eq!(handles(&by_name), ["agents", "dealers"]);
    assert_eq!(by_name.total, 2);
    assert_eq!(handles(&by_handle), ["resellers"]);
}

#[laravel::test]
async fn the_group_list_sorts_by_name_or_the_latest_change() {
    let app = fixture::catalog().await;
    let dealers = fixture::dealers(&app).await;
    for (handle, name) in [("resellers", "Resellers"), ("agents", "Zeta agents")] {
        dispatch!(
            &app,
            CreateCustomerGroup,
            json!({ "handle": handle, "name": name })
        )
        .expect("created");
    }
    app.clock().advance(Duration::from_secs(60));
    dispatch!(
        &app,
        UpdateCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1, "name": "Dealers EU" })
    )
    .expect("updated");

    let read: CustomerGroupList = decode(json!({ "sort": "name" })).expect("decodes");
    let by_name = app.scope(async || read.run().await).await.expect("listed");
    let read: CustomerGroupList = decode(json!({ "sort": "-updated_at" })).expect("decodes");
    let latest = app.scope(async || read.run().await).await.expect("listed");

    let handles = |page: &Page<CustomerGroupView>| -> Vec<String> {
        page.items
            .iter()
            .map(|group| group.handle.clone())
            .collect()
    };
    assert_eq!(handles(&by_name), ["dealers", "resellers", "agents"]);
    assert_eq!(handles(&latest), ["dealers", "agents", "resellers"]);
}

/// Creates the companies Beta in `group` and Gamma in none, beside the fixture's Acme.
async fn more_companies(app: &TestApp, group: CustomerGroupId) -> Vec<CompanyView> {
    let mut companies = Vec::new();
    for input in [
        json!({ "name": "Beta", "customer_group": group }),
        json!({ "name": "Gamma" }),
    ] {
        companies.push(
            dispatch!(app, CreateCompany, input)
                .expect("created")
                .output,
        );
    }
    companies
}

fn names(page: &Page<CompanyView>) -> Vec<String> {
    page.items
        .iter()
        .map(|company| company.name.clone())
        .collect()
}

#[laravel::test]
async fn the_company_list_filters_by_customer_group() {
    let app = fixture::catalog().await;
    let (dealers, _) = fixture::dealers_with_acme(&app).await;
    let resellers = dispatch!(
        &app,
        CreateCustomerGroup,
        json!({ "handle": "resellers", "name": "Resellers" })
    )
    .expect("created")
    .output;
    more_companies(&app, resellers.id).await;

    let read: CompanyList = decode(json!({ "customer_group": dealers.id })).expect("decodes");
    let in_dealers = app.scope(async || read.run().await).await.expect("listed");
    let read: CompanyList = decode(json!({})).expect("decodes");
    let all = app.scope(async || read.run().await).await.expect("listed");

    assert_eq!(names(&in_dealers), ["Acme"]);
    assert_eq!(in_dealers.total, 1);
    assert_eq!(names(&all), ["Acme", "Beta", "Gamma"]);
    assert_eq!((all.total, all.page, all.per_page), (3, 1, 50));
}

#[laravel::test]
async fn the_company_list_finds_companies_by_the_start_of_their_name() {
    let app = fixture::catalog().await;
    let (dealers, _) = fixture::dealers_with_acme(&app).await;
    more_companies(&app, dealers.id).await;
    dispatch!(&app, CreateCompany, json!({ "name": "Abacus" })).expect("created");

    let read: CompanyList = decode(json!({ "q": "A" })).expect("decodes");
    let found = app.scope(async || read.run().await).await.expect("listed");

    assert_eq!(names(&found), ["Abacus", "Acme"]);
    assert_eq!(found.total, 2);
}

#[laravel::test]
async fn the_company_list_sorts_by_the_latest_change() {
    let app = fixture::catalog().await;
    let (dealers, _) = fixture::dealers_with_acme(&app).await;
    let gamma = more_companies(&app, dealers.id).await.remove(1);
    app.clock().advance(Duration::from_secs(60));
    dispatch!(
        &app,
        UpdateCompany,
        json!({ "company": gamma.id, "base_version": 1, "vat_number": "DE123" })
    )
    .expect("updated");

    let read: CompanyList = decode(json!({ "sort": "-updated_at" })).expect("decodes");
    let latest = app.scope(async || read.run().await).await.expect("listed");

    assert_eq!(names(&latest), ["Gamma", "Acme", "Beta"]);
}

#[laravel::test]
async fn a_delete_on_an_older_version_is_stale() {
    let app = fixture::catalog().await;
    let (dealers, acme) = fixture::dealers_with_acme(&app).await;
    dispatch!(
        &app,
        UpdateCompany,
        json!({ "company": acme.id, "base_version": 1, "customer_group": null })
    )
    .expect("updated");
    dispatch!(
        &app,
        UpdateCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1, "name": "Dealers EU" })
    )
    .expect("updated");

    let company = dispatch!(
        &app,
        DeleteCompany,
        json!({ "company": acme.id, "base_version": 1 })
    )
    .expect_err("stale");
    let group = dispatch!(
        &app,
        DeleteCustomerGroup,
        json!({ "customer_group": dealers.id, "base_version": 1 })
    )
    .expect_err("stale");

    assert_eq!(company.kind, ErrorKind::StaleVersion);
    assert_eq!(group.kind, ErrorKind::StaleVersion);
}

#[laravel::test]
async fn a_company_update_replaces_its_vat_number() {
    let app = fixture::catalog().await;
    let (_, acme) = fixture::dealers_with_acme(&app).await;

    let updated = dispatch!(
        &app,
        UpdateCompany,
        json!({ "company": acme.id, "base_version": 1, "vat_number": "NL000000000B02" })
    )
    .expect("updated");

    assert_eq!(updated.output.vat_number.as_deref(), Some("NL000000000B02"));
    assert_eq!(
        json_of(&updated.audit.details),
        json!({ "changed": ["vat_number"] })
    );
}
