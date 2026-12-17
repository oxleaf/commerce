//! The models and row structs against the tables the migrations create, on the database the kit
//! picks (`OXLEAF_TEST_DB`): every column a model has exists with a type it reads back.

use laravel::db::{self, col, values};
use laravel::model::create;
use laravel::str::{Uuid, uuid};
use laravel::time::Timestamp;
use oxleaf_money::RoundingRule;
use serde_json::{Value, json};

use super::fixture;
use crate::models::{
    Company, CurrencyMode, CustomerGroup, ExchangeRate, LeafSite, LeafState, OptionValue, Price,
    PriceList, PriceListCurrency, PriceListKind, PriceListMarket, PriceListStatus, ProductOption,
    TaxRate, TaxZone, TaxZoneMember, Variant, VariantOptionValue, VariantStatus,
};

/// A model's JSON form without the columns the database assigns.
fn written(model: &impl serde::Serialize) -> Value {
    let mut value = serde_json::to_value(model).expect("a model serializes");
    let object = value.as_object_mut().expect("a model is an object");
    for assigned in ["id", "created_at", "updated_at"] {
        object.remove(assigned);
    }
    value
}

fn at(text: &str) -> Timestamp {
    text.parse().expect("a valid instant")
}

#[laravel::test]
async fn the_catalog_models_read_back_what_was_written() {
    let app = fixture::catalog().await;
    let leaf_id = uuid();

    let (option, value, variant, link) = app
        .scope(async || -> laravel::Result<_> {
            let option = create!(ProductOption {
                leaf_id,
                handle: "size",
                label: "Size",
                position: 0,
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;
            let value = create!(OptionValue {
                option_id: option.id,
                handle: "m",
                label: "Medium",
                position: 1,
            })
            .await?;
            let variant = create!(Variant {
                leaf_id,
                sku: "HO-RED",
                status: VariantStatus::Active,
                leaf_state: LeafState::Present,
                weight_g: 450,
                length_mm: None,
                width_mm: None,
                height_mm: None,
                position: 0,
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;
            db::table("commerce_variant_option_values")
                .insert(values! { variant_id: variant.id, option_value_id: value.id })
                .await?;

            let option = ProductOption::query()
                .use_write_connection()
                .filter(ProductOption::id.eq(option.id))
                .first_or_fail()
                .await?;
            let value = OptionValue::query()
                .use_write_connection()
                .filter(OptionValue::option_id.eq(option.id))
                .first_or_fail()
                .await?;
            let variant = Variant::query()
                .use_write_connection()
                .filter(Variant::sku.eq("HO-RED"))
                .first_or_fail()
                .await?;
            let link: Vec<VariantOptionValue> = db::table("commerce_variant_option_values")
                .use_write_connection()
                .get()
                .await?;
            Ok((option, value, variant, link))
        })
        .await
        .expect("the catalog rows are written and read");

    assert_eq!(
        written(&option),
        json!({
            "leaf_id": leaf_id, "handle": "size", "label": "Size", "position": 0, "version": 1,
            "updated_by_kind": "system", "updated_by_id": null,
        })
    );
    assert_eq!(
        written(&value),
        json!({ "option_id": option.id, "handle": "m", "label": "Medium", "position": 1 })
    );
    assert_eq!(
        written(&variant),
        json!({
            "leaf_id": leaf_id,
            "sku": "HO-RED",
            "status": "active",
            "leaf_state": "present",
            "tax_category": "standard",
            "weight_g": 450,
            "length_mm": null,
            "width_mm": null,
            "height_mm": null,
            "position": 0,
            "version": 1,
            "updated_by_kind": "system",
            "updated_by_id": null,
        })
    );
    assert_eq!(
        link,
        [VariantOptionValue {
            variant_id: variant.id,
            option_value_id: value.id,
        }]
    );
}

#[laravel::test]
async fn the_leaf_site_rows_read_back_what_was_written() {
    let app = fixture::catalog().await;
    let leaf_id = uuid();
    let updated_at = at("2026-12-15T10:00:00Z");

    let rows: Vec<LeafSite> = app
        .scope(async || -> laravel::Result<_> {
            db::table("commerce_leaf_sites")
                .insert(values! { leaf_id: leaf_id, site: "demo-nl", live: false, updated_at: updated_at })
                .await?;
            db::table("commerce_leaf_sites")
                .insert(values! { leaf_id: leaf_id, site: "demo-en", live: true, updated_at: updated_at })
                .await?;
            db::table("commerce_leaf_sites")
                .use_write_connection()
                .order_by("site")
                .get()
                .await
        })
        .await
        .expect("the leaf's rows are written and read");

    assert_eq!(
        rows,
        [
            LeafSite {
                leaf_id,
                site: "demo-en".to_owned(),
                live: true,
                updated_at,
            },
            LeafSite {
                leaf_id,
                site: "demo-nl".to_owned(),
                live: false,
                updated_at,
            },
        ]
    );
}

#[laravel::test]
async fn skus_sort_by_code_point() {
    let app = fixture::catalog().await;
    let leaf_id = uuid();

    let skus = app
        .scope(async || -> laravel::Result<Vec<String>> {
            for (position, sku) in (0..).zip(["b", "B", "a"]) {
                variant(leaf_id, sku, position).await?;
            }
            let variants = Variant::query()
                .use_write_connection()
                .order_by(Variant::sku.asc())
                .get()
                .await?;
            Ok(variants.into_iter().map(|variant| variant.sku).collect())
        })
        .await
        .expect("the variants are written and read");

    assert_eq!(skus, ["B", "a", "b"]);
}

#[laravel::test]
async fn the_customer_models_read_back_what_was_written() {
    let app = fixture::catalog().await;

    let (group, company) = app
        .scope(async || -> laravel::Result<_> {
            let group = create!(CustomerGroup {
                handle: "dealers",
                name: "Dealers",
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;
            create!(Company {
                name: "Acme",
                vat_number: "NL123456789B01",
                customer_group_id: group.id,
                version: 2,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;

            let group = CustomerGroup::query()
                .use_write_connection()
                .filter(CustomerGroup::handle.eq("dealers"))
                .first_or_fail()
                .await?;
            let company = Company::query()
                .use_write_connection()
                .filter(Company::name.eq("Acme"))
                .first_or_fail()
                .await?;
            Ok((group, company))
        })
        .await
        .expect("the customer rows are written and read");

    assert_eq!(
        written(&group),
        json!({
            "handle": "dealers",
            "name": "Dealers",
            "version": 1,
            "updated_by_kind": "system",
            "updated_by_id": null,
        })
    );
    assert_eq!(
        written(&company),
        json!({
            "name": "Acme",
            "vat_number": "NL123456789B01",
            "customer_group_id": group.id,
            "version": 2,
            "updated_by_kind": "system",
            "updated_by_id": null,
        })
    );
}

/// The active variant `sku` of `leaf_id`, without measures.
async fn variant(leaf_id: Uuid, sku: &str, position: i32) -> laravel::Result<Variant> {
    create!(Variant {
        leaf_id,
        sku,
        status: VariantStatus::Active,
        leaf_state: LeafState::Present,
        weight_g: None,
        length_mm: None,
        width_mm: None,
        height_mm: None,
        position,
        version: 1,
        updated_by_kind: "system",
        updated_by_id: None,
    })
    .await
}

/// The default list `retail` in EUR, in effect in December 2026.
async fn retail() -> laravel::Result<PriceList> {
    create!(PriceList {
        handle: "retail",
        name: "Retail",
        kind: PriceListKind::Default,
        customer_group_id: None,
        company_id: None,
        base_currency: "EUR",
        prices_include_tax: true,
        status: PriceListStatus::Active,
        starts_at: at("2026-12-01T00:00:00Z"),
        ends_at: at("2027-01-01T00:00:00Z"),
        version: 1,
        updated_by_kind: "system",
        updated_by_id: None,
    })
    .await
}

#[laravel::test]
async fn the_price_list_model_reads_back_what_was_written() {
    let app = fixture::catalog().await;

    let list = app
        .scope(async || -> laravel::Result<_> {
            retail().await?;
            PriceList::query()
                .use_write_connection()
                .filter(PriceList::handle.eq("retail"))
                .first_or_fail()
                .await
        })
        .await
        .expect("the list is written and read");

    assert_eq!(
        written(&list),
        json!({
            "handle": "retail",
            "name": "Retail",
            "kind": "default",
            "customer_group_id": null,
            "company_id": null,
            "base_currency": "EUR",
            "prices_include_tax": true,
            "priority": 0,
            "status": "active",
            "starts_at": "2026-12-01T00:00:00Z",
            "ends_at": "2027-01-01T00:00:00Z",
            "version": 1,
            "updated_by_kind": "system",
            "updated_by_id": null,
        })
    );
}

#[laravel::test]
async fn the_rows_of_a_price_list_read_back_what_was_written() {
    let app = fixture::catalog().await;

    let (list_id, variant_id, markets, currencies, prices) = app
        .scope(async || -> laravel::Result<_> {
            let variant = variant(uuid(), "HO-RED", 0).await?;
            let list = retail().await?;
            db::table("commerce_price_list_markets")
                .insert(values! { price_list_id: list.id, market: "eu" })
                .await?;
            let rounding = json!({ "kind": "ending", "modulus": 100, "remainder": 99 });
            db::table("commerce_price_list_currencies")
                .insert(values! {
                    price_list_id: list.id,
                    currency: "USD",
                    mode: "derived_margin",
                    margin: "0.05",
                    rounding: db::Value::json(rounding),
                })
                .await?;
            db::table("commerce_prices")
                .insert(values! {
                    price_list_id: list.id,
                    variant_id: variant.id,
                    currency: "EUR",
                    min_quantity: 1,
                    amount: 1995,
                })
                .await?;

            let markets: Vec<PriceListMarket> = db::table("commerce_price_list_markets")
                .use_write_connection()
                .get()
                .await?;
            let currencies: Vec<PriceListCurrency> = db::table("commerce_price_list_currencies")
                .use_write_connection()
                .get()
                .await?;
            let prices: Vec<Price> = db::table("commerce_prices")
                .use_write_connection()
                .filter(col("price_list_id").eq(list.id))
                .get()
                .await?;
            Ok((list.id, variant.id, markets, currencies, prices))
        })
        .await
        .expect("the rows are written and read");

    assert_eq!(
        markets,
        [PriceListMarket {
            price_list_id: list_id,
            market: "eu".to_owned(),
        }]
    );
    assert_eq!(
        currencies,
        [PriceListCurrency {
            price_list_id: list_id,
            currency: "USD".to_owned(),
            mode: CurrencyMode::DerivedMargin,
            margin: Some("0.05".to_owned()),
            rounding: RoundingRule::Ending {
                modulus: 100,
                remainder: 99,
            },
        }]
    );
    assert_eq!(
        prices,
        [Price {
            price_list_id: list_id,
            variant_id,
            currency: "EUR".to_owned(),
            min_quantity: 1,
            amount: 1995,
        }]
    );
}

#[laravel::test]
async fn the_exchange_rate_model_reads_back_what_was_written() {
    let app = fixture::catalog().await;
    let observed_at = at("2026-12-08T15:00:00Z");
    let created_at = at("2026-12-08T16:30:00Z");

    let rate: ExchangeRate = app
        .scope(async || -> laravel::Result<_> {
            create!(ExchangeRate {
                base: "EUR",
                quote: "USD",
                rate: "1.0832",
                source: "provider:ecb",
                pinned: false,
                observed_at,
                created_at,
            })
            .await?;
            ExchangeRate::query()
                .use_write_connection()
                .filter(ExchangeRate::quote.eq("USD"))
                .first_or_fail()
                .await
        })
        .await
        .expect("the rate is written and read");

    assert_eq!(
        written(&rate),
        json!({
            "seq": 1,
            "base": "EUR",
            "quote": "USD",
            "rate": "1.0832",
            "source": "provider:ecb",
            "pinned": false,
            "observed_at": "2026-12-08T15:00:00Z",
        })
    );
    assert_eq!(rate.created_at, created_at);
}

#[laravel::test]
async fn a_second_row_with_a_unique_key_is_refused() {
    let app = fixture::catalog().await;
    let leaf_id = uuid();

    let refused = app
        .scope(async || -> laravel::Result<Vec<&str>> {
            let mut refused = Vec::new();

            variant(leaf_id, "HO-RED", 0).await?;
            if variant(uuid(), "HO-RED", 0).await.is_err() {
                refused.push("sku");
            }

            let option = create!(ProductOption {
                leaf_id,
                handle: "size",
                label: "Size",
                position: 0,
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;
            let again = create!(ProductOption {
                leaf_id,
                handle: "size",
                label: "Size",
                position: 1,
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await;
            if again.is_err() {
                refused.push("option handle");
            }

            for position in 0..2 {
                let value = create!(OptionValue {
                    option_id: option.id,
                    handle: "m",
                    label: "Medium",
                    position,
                })
                .await;
                if value.is_err() {
                    refused.push("option value handle");
                }
            }

            for _ in 0..2 {
                let group = create!(CustomerGroup {
                    handle: "dealers",
                    name: "Dealers",
                    version: 1,
                    updated_by_kind: "system",
                    updated_by_id: None,
                })
                .await;
                if group.is_err() {
                    refused.push("customer group handle");
                }
            }

            retail().await?;
            if retail().await.is_err() {
                refused.push("price list handle");
            }

            for site in ["demo-en", "demo-en", "demo-nl"] {
                let row = db::table("commerce_leaf_sites")
                    .insert(values! {
                        leaf_id: leaf_id,
                        site: site,
                        live: true,
                        updated_at: at("2026-12-15T10:00:00Z"),
                    })
                    .await;
                if row.is_err() {
                    refused.push("leaf site");
                }
            }
            Ok(refused)
        })
        .await
        .expect("the first rows are written");

    assert_eq!(
        refused,
        [
            "sku",
            "option handle",
            "option value handle",
            "customer group handle",
            "price list handle",
            "leaf site",
        ]
    );
}

#[laravel::test]
async fn a_price_list_has_a_group_or_company_exactly_for_its_kind() {
    let app = fixture::catalog().await;

    let refused = app
        .scope(async || -> laravel::Result<Vec<&str>> {
            let group = create!(CustomerGroup {
                handle: "dealers",
                name: "Dealers",
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;
            let list = async |handle: &str, kind, group: Option<Uuid>| {
                create!(PriceList {
                    handle: handle,
                    name: handle,
                    kind: kind,
                    customer_group_id: group,
                    company_id: None,
                    base_currency: "EUR",
                    prices_include_tax: false,
                    status: PriceListStatus::Active,
                    version: 1,
                    updated_by_kind: "system",
                    updated_by_id: None,
                })
                .await
            };
            list("dealers", PriceListKind::Group, Some(group.id)).await?;

            let mut refused = Vec::new();
            for (handle, kind, group) in [
                ("acme", PriceListKind::Company, None),
                ("no-group", PriceListKind::Group, None),
                ("default-group", PriceListKind::Default, Some(group.id)),
                ("company-group", PriceListKind::Company, Some(group.id)),
            ] {
                match list(handle, kind, group).await {
                    Err(error) if db::is_check_violation(&error) => refused.push(handle),
                    Err(error) => return Err(error),
                    Ok(_) => {}
                }
            }
            Ok(refused)
        })
        .await
        .expect("the valid list is written");

    assert_eq!(
        refused,
        ["acme", "no-group", "default-group", "company-group"]
    );
}

/// The zone `es` with the members ES and ES-CN, as the tax actions store them: no region is `''`.
async fn spain() -> laravel::Result<TaxZone> {
    let zone = create!(TaxZone {
        handle: "es",
        name: "Spain",
        version: 1,
        updated_by_kind: "system",
        updated_by_id: None,
    })
    .await?;
    for region in ["", "ES-CN"] {
        db::table("commerce_tax_zone_members")
            .insert(values! { zone_id: zone.id, country: "ES", region: region })
            .await?;
    }
    Ok(zone)
}

#[laravel::test]
async fn the_tax_models_read_back_what_was_written() {
    let app = fixture::catalog().await;

    let (zone, members, rates) = app
        .scope(async || -> laravel::Result<_> {
            let zone = spain().await?;
            create!(TaxRate {
                zone_id: zone.id,
                category: "standard",
                rate: "21",
                starts_at: None,
                ends_at: at("2027-01-01T00:00:00Z"),
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;
            create!(TaxRate {
                zone_id: zone.id,
                category: "reduced",
                rate: "5.5",
                starts_at: at("2026-12-01T00:00:00Z"),
                ends_at: None,
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;

            let zone = TaxZone::query()
                .use_write_connection()
                .filter(TaxZone::handle.eq("es"))
                .first_or_fail()
                .await?;
            let members: Vec<TaxZoneMember> = db::table("commerce_tax_zone_members")
                .use_write_connection()
                .order_by("region")
                .get()
                .await?;
            let rates = TaxRate::query()
                .use_write_connection()
                .filter(TaxRate::zone_id.eq(zone.id))
                .order_by(TaxRate::category.asc())
                .get()
                .await?;
            Ok((zone, members, rates))
        })
        .await
        .expect("the tax rows are written and read");

    assert_eq!(
        written(&zone),
        json!({
            "handle": "es", "name": "Spain", "version": 1,
            "updated_by_kind": "system", "updated_by_id": null,
        })
    );
    assert_eq!(
        members,
        [
            TaxZoneMember {
                zone_id: zone.id,
                country: "ES".to_owned(),
                region: String::new(),
            },
            TaxZoneMember {
                zone_id: zone.id,
                country: "ES".to_owned(),
                region: "ES-CN".to_owned(),
            },
        ]
    );
    let rates: Vec<Value> = rates.iter().map(written).collect();
    assert_eq!(
        rates,
        [
            json!({
                "zone_id": zone.id, "category": "reduced", "rate": "5.5",
                "starts_at": "2026-12-01T00:00:00Z", "ends_at": null, "version": 1,
                "updated_by_kind": "system", "updated_by_id": null,
            }),
            json!({
                "zone_id": zone.id, "category": "standard", "rate": "21",
                "starts_at": null, "ends_at": "2027-01-01T00:00:00Z", "version": 1,
                "updated_by_kind": "system", "updated_by_id": null,
            }),
        ]
    );
}

#[laravel::test]
async fn a_variant_written_without_a_tax_category_is_standard() {
    let app = fixture::catalog().await;

    let variant = app
        .scope(async || variant(uuid(), "HO-RED", 0).await)
        .await
        .expect("the variant is written");

    assert_eq!(variant.tax_category, "standard");
}

#[laravel::test]
async fn a_zone_handle_and_a_zone_member_are_unique() {
    let app = fixture::catalog().await;

    let refused = app
        .scope(async || -> laravel::Result<Vec<&str>> {
            let mut refused = Vec::new();
            spain().await?;
            let again = create!(TaxZone {
                handle: "es",
                name: "Spain again",
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await;
            match again {
                Err(error) if db::is_unique_violation(&error) => refused.push("zone handle"),
                Err(error) => return Err(error),
                Ok(_) => {}
            }
            let other = create!(TaxZone {
                handle: "es-too",
                name: "Spain too",
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;
            for (label, country, region) in [
                ("member without a region", "ES", ""),
                ("member with a region", "ES", "ES-CN"),
                ("new member", "PT", ""),
            ] {
                let row = db::table("commerce_tax_zone_members")
                    .insert(values! { zone_id: other.id, country: country, region: region })
                    .await;
                match row {
                    Err(error) if db::is_unique_violation(&error) => refused.push(label),
                    Err(error) => return Err(error),
                    Ok(_) => {}
                }
            }
            Ok(refused)
        })
        .await
        .expect("the first rows are written");

    assert_eq!(
        refused,
        [
            "zone handle",
            "member without a region",
            "member with a region"
        ]
    );
}

#[laravel::test]
async fn deleting_a_zone_deletes_its_members_and_rates() {
    let app = fixture::catalog().await;

    let (members, rates) = app
        .scope(async || -> laravel::Result<_> {
            let zone = spain().await?;
            create!(TaxRate {
                zone_id: zone.id,
                category: "standard",
                rate: "21",
                version: 1,
                updated_by_kind: "system",
                updated_by_id: None,
            })
            .await?;
            db::table("commerce_tax_zones")
                .filter(col("id").eq(zone.id))
                .delete()
                .await?;
            let members = db::table("commerce_tax_zone_members")
                .use_write_connection()
                .count()
                .await?;
            let rates = db::table("commerce_tax_rates")
                .use_write_connection()
                .count()
                .await?;
            Ok((members, rates))
        })
        .await
        .expect("the zone is written and deleted");

    assert_eq!((members, rates), (0, 0));
}
