//! The registration of commerce in Oxleaf: what `extension_list` shows of it, and its actions and
//! reads run through core's generated transports.

use oxleaf::ErrorKind;
use oxleaf::action::Principal;
use oxleaf::auth::CreateToken;
use oxleaf::testing::TestApp;
use oxleaf::testing::seed::By;
use serde_json::{Value, json};

use super::{ac_rates, fixture};
use crate::Commerce;

/// The actions by wire name: struct name, the capability they need (`commerce.<needs>.manage`, or
/// `-` for none and no transport, as for commerce's own `SyncLeafVariants`), audit code and whether
/// they are destructive.
const ACTIONS: [&str; 53] = [
    "commerce_cart_update UpdateCart carts updated no",
    "commerce_cart_visit VisitCart - updated no",
    "commerce_carts_prune PruneCarts - commerce.carts_pruned yes",
    "commerce_company_create CreateCompany customers created no",
    "commerce_company_delete DeleteCompany customers commerce.company_deleted yes",
    "commerce_company_update UpdateCompany customers updated no",
    "commerce_customer_group_create CreateCustomerGroup customers created no",
    "commerce_customer_group_delete DeleteCustomerGroup customers commerce.customer_group_deleted yes",
    "commerce_customer_group_update UpdateCustomerGroup customers updated no",
    "commerce_exchange_rate_clear ClearExchangeRate rates commerce.exchange_rate_cleared no",
    "commerce_exchange_rate_set SetExchangeRate rates commerce.exchange_rate_set no",
    "commerce_exchange_rates_import ImportExchangeRates rates commerce.exchange_rates_imported no",
    "commerce_leaf_variants_sync SyncLeafVariants - commerce.leaf_variants_synced no",
    "commerce_markets_prune PruneMarkets prices commerce.markets_pruned yes",
    "commerce_option_create CreateOption catalog created no",
    "commerce_option_delete DeleteOption catalog commerce.option_deleted yes",
    "commerce_option_update UpdateOption catalog updated no",
    "commerce_order_cancel CancelOrder orders commerce.order_cancellation yes",
    "commerce_order_cancellation_complete CompleteOrderCancellation - commerce.order_cancelled yes",
    "commerce_order_expire ExpireOrder - commerce.order_expired yes",
    "commerce_order_fulfill FulfillOrder orders commerce.order_fulfilled no",
    "commerce_order_mail_claim ClaimOrderMail - commerce.order_mail_updated no",
    "commerce_order_mail_finish FinishOrderMail - commerce.order_mail_updated no",
    "commerce_order_mail_resend ResendOrderMail orders commerce.order_mail_requested yes",
    "commerce_order_payment_confirm ConfirmOrderPayment - commerce.order_paid no",
    "commerce_order_place PlaceOrder orders commerce.order_placed no",
    "commerce_order_vat_review ReviewOrderVat orders commerce.order_vat_reviewed no",
    "commerce_payment_claim ClaimPayment - commerce.payment_updated no",
    "commerce_payment_creation_record RecordPaymentCreation - commerce.payment_updated no",
    "commerce_payment_record RecordPayment - commerce.payment_updated no",
    "commerce_payment_refund RefundPayment orders commerce.refund_requested yes",
    "commerce_payment_review ReviewPayment orders commerce.payment_reviewed no",
    "commerce_payment_start StartPayment orders commerce.payment_started no",
    "commerce_price_list_create CreatePriceList prices created no",
    "commerce_price_list_delete DeletePriceList prices commerce.price_list_deleted yes",
    "commerce_price_list_update UpdatePriceList prices updated no",
    "commerce_prices_set SetPrices prices commerce.prices_set no",
    "commerce_refund_claim ClaimRefund - commerce.payment_updated no",
    "commerce_refund_record RecordRefund - commerce.payment_updated no",
    "commerce_shipping_method_create CreateShippingMethod shipping created no",
    "commerce_shipping_method_delete DeleteShippingMethod shipping commerce.shipping_method_deleted yes",
    "commerce_shipping_method_update UpdateShippingMethod shipping updated no",
    "commerce_tax_rate_create CreateTaxRate tax created no",
    "commerce_tax_rate_delete DeleteTaxRate tax commerce.tax_rate_deleted yes",
    "commerce_tax_rate_update UpdateTaxRate tax updated no",
    "commerce_tax_zone_create CreateTaxZone tax created no",
    "commerce_tax_zone_delete DeleteTaxZone tax commerce.tax_zone_deleted yes",
    "commerce_tax_zone_update UpdateTaxZone tax updated no",
    "commerce_variant_archive ArchiveVariant catalog commerce.variant_archived no",
    "commerce_variant_create CreateVariant catalog created no",
    "commerce_variant_unarchive UnarchiveVariant catalog commerce.variant_unarchived no",
    "commerce_variant_update UpdateVariant catalog updated no",
    "commerce_variants_reorder ReorderVariants catalog reordered no",
];

/// The rows of [`ACTIONS`] as `extension_list` shows them.
fn actions() -> Value {
    ACTIONS
        .iter()
        .map(|row| {
            let [wire_name, name, needs, audit_code, destructive] = row
                .split(' ')
                .collect::<Vec<_>>()
                .try_into()
                .expect("five columns");
            let own = needs == "-";
            let needs = if own {
                json!([])
            } else {
                json!([format!("commerce.{needs}.manage")])
            };
            json!({
                "wire_name": wire_name,
                "name": name,
                "needs": needs,
                "user_only": false,
                "cli": !own,
                "mcp": !own,
                "destructive": destructive == "yes",
                "audit_code": audit_code,
            })
        })
        .collect()
}

/// The reads as `extension_list` shows them, sorted by name.
fn reads() -> Value {
    let read = |name: &str, needs: Value| json!({ "name": name, "needs": needs, "cli": true, "mcp": true });
    let catalog = json!(["commerce.catalog.view"]);
    let customers = json!(["commerce.customers.view"]);
    let prices = json!(["commerce.prices.view"]);
    let tax = json!(["commerce.tax.view"]);
    let shipping = json!(["commerce.shipping.view"]);
    json!([
        read("commerce_cart_get", json!(["commerce.carts.view"])),
        read("commerce_cart_list", json!(["commerce.carts.view"])),
        read(
            "commerce_checkout_review",
            json!(["commerce.orders.manage", "commerce.carts.manage"])
        ),
        read("commerce_company_get", customers.clone()),
        read("commerce_company_list", customers.clone()),
        read("commerce_customer_group_get", customers.clone()),
        read("commerce_customer_group_list", customers),
        read(
            "commerce_exchange_rate_list",
            json!(["commerce.prices.view", "commerce.rates.manage"])
        ),
        read("commerce_market_list", json!([])),
        read("commerce_option_list", catalog.clone()),
        read("commerce_order_get", json!(["commerce.orders.view"])),
        read("commerce_order_list", json!(["commerce.orders.view"])),
        read("commerce_order_mail_list", json!(["commerce.orders.view"])),
        read("commerce_payment_get", json!(["commerce.orders.view"])),
        read("commerce_payment_list", json!(["commerce.orders.view"])),
        read("commerce_price_list_get", prices.clone()),
        read("commerce_price_list_list", prices.clone()),
        read("commerce_price_list_prices", prices.clone()),
        read("commerce_price_resolve", prices),
        read("commerce_shipping_method_get", shipping.clone()),
        read("commerce_shipping_method_list", shipping),
        read(
            "commerce_shipping_quote",
            json!(["commerce.shipping.view", "commerce.prices.view"])
        ),
        read(
            "commerce_tax_calculate",
            json!(["commerce.tax.view", "commerce.prices.view"])
        ),
        read("commerce_tax_category_list", tax.clone()),
        read("commerce_tax_rate_list", tax.clone()),
        read("commerce_tax_zone_get", tax.clone()),
        read("commerce_tax_zone_list", tax),
        read("commerce_variant_get", catalog.clone()),
        read("commerce_variant_list", catalog),
    ])
}

#[laravel::test]
async fn ac_creg_01_extension_list_shows_what_commerce_registers() {
    let app = fixture::catalog().await;

    let list = app
        .as_user("ada")
        .read_json("extension_list", json!({}))
        .await
        .expect("the extensions");

    let items = list["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "{list:#}");
    let commerce = &items[0];
    let fields = [
        "namespace",
        "label",
        "version",
        "actions",
        "reads",
        "capabilities",
        "target_kinds",
        "tables",
        "resources",
        "slots",
    ];
    let shown: Value = fields
        .iter()
        .map(|field| ((*field).to_owned(), commerce[*field].clone()))
        .collect::<serde_json::Map<_, _>>()
        .into();
    assert_eq!(
        shown,
        json!({
            "namespace": "commerce",
            "label": { "en": "Commerce", "nl": "Commerce" },
            "version": env!("CARGO_PKG_VERSION"),
            "actions": actions(),
            "reads": reads(),
            "capabilities": [
                { "key": "commerce.carts.manage", "scope": "site", "token_with": "edit" },
                { "key": "commerce.carts.view", "scope": "site", "token_with": "view" },
                { "key": "commerce.catalog.manage", "scope": "install", "token_with": "edit" },
                { "key": "commerce.catalog.view", "scope": "install", "token_with": "view" },
                { "key": "commerce.customers.manage", "scope": "install", "token_with": "edit" },
                { "key": "commerce.customers.view", "scope": "install", "token_with": "view" },
                { "key": "commerce.orders.manage", "scope": "site", "token_with": "edit" },
                { "key": "commerce.orders.view", "scope": "site", "token_with": "view" },
                { "key": "commerce.prices.manage", "scope": "site", "token_with": "edit" },
                { "key": "commerce.prices.view", "scope": "site", "token_with": "view" },
                { "key": "commerce.rates.manage", "scope": "install", "token_with": "edit" },
                { "key": "commerce.shipping.manage", "scope": "install", "token_with": "edit" },
                { "key": "commerce.shipping.view", "scope": "install", "token_with": "view" },
                { "key": "commerce.tax.manage", "scope": "install", "token_with": "edit" },
                { "key": "commerce.tax.view", "scope": "install", "token_with": "view" },
            ],
            "target_kinds": [
                "commerce.cart",
                "commerce.company",
                "commerce.customer_group",
                "commerce.exchange_rate",
                "commerce.option",
                "commerce.order",
                "commerce.price_list",
                "commerce.shipping_method",
                "commerce.tax_rate",
                "commerce.tax_zone",
                "commerce.variant",
            ],
            "tables": [
                "commerce_cart_lines",
                "commerce_carts",
                "commerce_companies",
                "commerce_customer_groups",
                "commerce_exchange_rates",
                "commerce_leaf_sites",
                "commerce_option_values",
                "commerce_options",
                "commerce_order_lines",
                "commerce_order_mails",
                "commerce_order_sequences",
                "commerce_orders",
                "commerce_payments",
                "commerce_price_list_currencies",
                "commerce_price_list_markets",
                "commerce_price_lists",
                "commerce_prices",
                "commerce_refunds",
                "commerce_shipping_free_from",
                "commerce_shipping_method_countries",
                "commerce_shipping_methods",
                "commerce_shipping_rates",
                "commerce_tax_rates",
                "commerce_tax_zone_members",
                "commerce_tax_zones",
                "commerce_variant_option_values",
                "commerce_variants",
            ],
            "resources": [],
            "slots": [],
        })
    );
}

/// The `catalog` fixture with the hoodie's colour holding the values `green` and `yellow` as well,
/// so `HO-GREEN` and `HO-YELLOW` each have a combination of their own (a variant has a value for
/// every option of its leaf).
async fn catalog_with_green_and_yellow() -> TestApp {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    let options = app
        .as_user("ada")
        .read_json(
            "commerce_option_list",
            json!({ "leaf": app.id("product.hoodie") }),
        )
        .await
        .expect("the hoodie's options");
    let colour = &options["items"][0];
    app.as_user("ada")
        .dispatch_json(
            "commerce_option_update",
            json!({
                "option": colour["id"],
                "base_version": colour["version"],
                "values": [
                    { "handle": "red", "label": "Red" },
                    { "handle": "blue", "label": "Blue" },
                    { "handle": "green", "label": "Green" },
                    { "handle": "yellow", "label": "Yellow" },
                ],
            }),
        )
        .await
        .expect("the values green and yellow");
    app
}

/// The commerce tools of `tools/list` for `secret`, in the order listed, each with whether it
/// carries `annotations.destructiveHint` true.
async fn commerce_tools(app: &TestApp, secret: &str) -> Vec<(String, bool)> {
    let response = app.mcp().token(secret).call("tools/list", json!({})).await;
    let tools = response.message["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("a tools array: {:#}", response.message))
        .clone();
    tools
        .iter()
        .filter_map(|tool| {
            let name = tool["name"].as_str()?;
            name.starts_with("commerce_").then(|| {
                (
                    name.to_owned(),
                    tool["annotations"]["destructiveHint"] == true,
                )
            })
        })
        .collect()
}

#[laravel::test]
async fn ac_creg_02_the_generated_command_and_mcp_tool_create_variants() {
    let app = catalog_with_green_and_yellow().await;
    let writer = app
        .as_user("ada")
        .dispatch(CreateToken {
            name: "Shop writer".to_owned(),
            expires_in_days: None,
            scopes: serde_json::from_value(json!({ "demo-en": ["view", "edit"] })).expect("scopes"),
        })
        .await
        .expect("ada creates the token");
    let secret = writer.secret;
    let hoodie = app.id("product.hoodie").to_string();

    let command = app
        .command(&[
            "oxleaf:commerce-variant:create",
            "--as",
            "ada@oxleaf.test",
            "--leaf",
            &hoodie,
            "--sku",
            "HO-GREEN",
            "--option-values",
            r#"{"colour":"green"}"#,
            "--weight-g",
            "450",
        ])
        .await;
    let tool = app
        .mcp()
        .token(&secret)
        .call(
            "tools/call",
            json!({
                "name": "commerce_variant_create",
                "arguments": {
                    "leaf": hoodie,
                    "sku": "HO-YELLOW",
                    "option_values": { "colour": "yellow" },
                },
            }),
        )
        .await;

    assert_eq!(command.exit_code, 0, "{command:?}");
    assert_eq!(
        tool.message["result"]["isError"], false,
        "{:#}",
        tool.message
    );
    let variants = app
        .as_user("ada")
        .read_json("commerce_variant_list", json!({ "sort": "sku" }))
        .await
        .expect("the variants");
    let skus: Vec<&Value> = variants["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|variant| &variant["sku"])
        .collect();
    assert_eq!(
        skus,
        [
            &json!("HO-BLUE"),
            &json!("HO-GREEN"),
            &json!("HO-RED"),
            &json!("HO-YELLOW")
        ]
    );
    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");
    let newest: Vec<Value> = audit["items"].as_array().expect("items")[..2]
        .iter()
        .map(|entry| json!([entry["code"], entry["target"]["kind"], entry["source"]]))
        .collect();
    assert_eq!(
        newest,
        [
            json!(["created", "commerce.variant", "mcp"]),
            json!(["created", "commerce.variant", "cli"]),
        ]
    );
    assert_commerce_transports(&app, &secret).await;
}

/// Asserts the commerce tools of `tools/list` for `secret` that are destructive, and that commerce's
/// own `SyncLeafVariants` has neither an MCP tool nor a generated command, while `CreateVariant`
/// has its command.
async fn assert_commerce_transports(app: &TestApp, secret: &str) {
    let tools = commerce_tools(app, secret).await;
    let destructive: Vec<&str> = tools
        .iter()
        .filter(|(_, destructive)| *destructive)
        .map(|(name, _)| name.as_str())
        .collect();
    assert_eq!(
        destructive,
        [
            "commerce_company_delete",
            "commerce_customer_group_delete",
            "commerce_markets_prune",
            "commerce_option_delete",
            "commerce_order_cancel",
            "commerce_order_mail_resend",
            "commerce_payment_refund",
            "commerce_price_list_delete",
            "commerce_shipping_method_delete",
            "commerce_tax_rate_delete",
            "commerce_tax_zone_delete",
        ]
    );
    assert!(
        tools.iter().all(|(name, _)| !matches!(
            name.as_str(),
            "commerce_leaf_variants_sync"
                | "commerce_cart_visit"
                | "commerce_carts_prune"
                | "commerce_order_expire"
                | "commerce_order_mail_claim"
                | "commerce_order_mail_finish"
                | "commerce_order_payment_confirm"
                | "commerce_order_cancellation_complete"
                | "commerce_payment_claim"
                | "commerce_payment_creation_record"
                | "commerce_payment_record"
                | "commerce_refund_claim"
                | "commerce_refund_record"
        )),
        "{tools:?}"
    );
    let commands = app.command_names();
    assert!(
        commands
            .iter()
            .any(|name| name == "oxleaf:commerce-variant:create")
            && !commands
                .iter()
                .any(|name| name == "oxleaf:commerce-leaf-variants:sync"),
        "{commands:?}"
    );
}

/// `SyncLeafVariants` follows core's events and runs as commerce's own principal only: a user who
/// holds every capability is refused with no permission and the reason `extension_only`, since no
/// grant lets anyone else run it.
#[laravel::test]
async fn only_commerce_may_sync_variants_with_their_leaf() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;

    let error = app
        .as_user("ada")
        .dispatch_json(
            "commerce_leaf_variants_sync",
            json!({ "change": { "kind": "restored", "leaf": app.id("product.hoodie"), "child_count": 0 } }),
        )
        .await
        .expect_err("only commerce itself syncs variants with their leaf");

    assert_eq!(error.kind, ErrorKind::PermissionDenied, "{error:?}");
    let json = error.to_json();
    assert_eq!(
        json!([
            json["error"]["permission"],
            json["error"]["site"],
            json["error"]["reason"]
        ]),
        json!([null, null, "extension_only"])
    );
}

/// Commerce's own principal runs `SyncLeafVariants` through core's dispatcher, which audits it
/// with commerce as the actor and the code `commerce.leaf_variants_synced` (AC-CLIFE-01).
#[laravel::test]
async fn commerce_itself_syncs_variants_with_their_leaf() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    app.seed()
        .trash_leaf("product.hoodie", By::User("user.ada"))
        .await;

    app.as_principal(Principal::extension::<Commerce>())
        .dispatch_json(
            "commerce_leaf_variants_sync",
            json!({
                "change": { "kind": "trashed", "leaf": app.id("product.hoodie"), "child_count": 0 },
            }),
        )
        .await
        .expect("commerce syncs the hoodie's variants");

    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");
    let newest = &audit["items"][0];
    assert_eq!(
        json!([newest["actor"], newest["source"], newest["code"]]),
        json!([
            { "kind": "extension", "namespace": "commerce" },
            "extension",
            "commerce.leaf_variants_synced",
        ])
    );
}

#[laravel::test]
async fn ac_price_15_the_resolve_read_refuses_quantity_0() {
    let app = fixture::catalog().await;
    fixture::complete(&app).await;
    let red = fixture::variant_id(&app, "HO-RED").await;

    let error = app
        .as_user("ada")
        .read_json(
            "commerce_price_resolve",
            json!({ "variant": red, "currency": "EUR", "market": "eu", "quantity": 0 }),
        )
        .await
        .expect_err("quantity 0 is out of range");

    let json = error.to_json();
    assert_eq!(json["error"]["kind"], "invalid_input");
    assert_eq!(
        json!([
            json["error"]["issues"][0]["pointer"],
            json["error"]["issues"][0]["code"]
        ]),
        json!(["/quantity", "range"])
    );
}

#[laravel::test]
async fn ac_creg_03_the_rate_import_writes_only_through_actions() {
    let app = fixture::catalog().await;
    fixture::hoodie_with_variants(&app).await;
    fixture::green(&app).await;
    let _http = fixture::fake_ecb(&app, fixture::ECB_DAILY).await;
    let hoodie = app.id("product.hoodie");

    let command = app
        .assert_writes_in_actions::<Commerce, _>(app.command(&["commerce:exchange-rates-import"]))
        .await;
    app.assert_writes_in_actions::<Commerce, _>(ac_rates::run_schedule_at_ecb_time(&app))
        .await;
    let created = app
        .assert_writes_in_actions::<Commerce, _>(Box::pin(app.as_user("ada").dispatch_json(
            "commerce_variant_create",
            json!({ "leaf": hoodie, "sku": "HO-GREEN", "option_values": { "colour": "green" } }),
        )))
        .await;

    assert_eq!(command.exit_code, 0, "{command:?}");
    created.expect("ada creates HO-GREEN");
    let newest: Vec<Value> = ac_rates::import_entries(&app).await[..2]
        .iter()
        .map(|entry| json!([entry["actor"], entry["source"]]))
        .collect();
    let commerce = json!([{ "kind": "extension", "namespace": "commerce" }, "extension"]);
    assert_eq!(newest, [commerce.clone(), commerce]);
}

#[laravel::test]
async fn ac_creg_04_a_503_from_the_ecb_fails_the_command_and_stores_nothing() {
    let (app, reports) = fixture::catalog_with_reports().await;
    fixture::ecb_rates(&app).await;
    let before = rate_rows(&app).await;
    let _http = fixture::fake_ecb(&app, 503).await;

    let command = app.command(&["commerce:exchange-rates-import"]).await;

    assert_eq!(command.exit_code, 1, "{command:?}");
    assert_eq!(before.len(), 2, "{before:?}");
    assert_eq!(rate_rows(&app).await, before);
    assert_eq!(reports.provider_errors(), 1);
    assert_eq!(reports.total(), 1);
    assert_eq!(ac_rates::import_entries(&app).await, Vec::<Value>::new());
}

/// The stored rates as `(id, seq, quote, rate, source, observed_at)`, in the order stored.
async fn rate_rows(app: &TestApp) -> Vec<(String, i64, String, String, String, String)> {
    ac_rates::stored_rates(app)
        .await
        .into_iter()
        .map(|row| {
            (
                row.id.to_string(),
                row.seq,
                row.quote,
                row.rate,
                row.source,
                row.observed_at.to_string(),
            )
        })
        .collect()
}

/// The scheduler reports a failed task itself as well (`the process exited with status 1`), so on
/// this path only the provider's error is reported once.
#[laravel::test]
async fn a_failed_scheduled_import_reports_the_provider_error_once_and_stores_nothing() {
    let (app, reports) = fixture::catalog_with_reports().await;
    let _http = fixture::fake_ecb(&app, 503).await;
    app.clock()
        .set("2026-12-08T16:00:00Z".parse().expect("a time"));

    let run = app.command(&["schedule:run"]).await;

    assert_eq!(run.exit_code, 1, "{run:?}");
    assert!(ac_rates::stored_rates(&app).await.is_empty());
    assert_eq!(reports.provider_errors(), 1);
    assert_eq!(ac_rates::import_entries(&app).await, Vec::<Value>::new());
}

/// The newest audit entry.
async fn newest_entry(app: &TestApp) -> Value {
    let audit = app
        .as_user("ada")
        .read_json("audit_list", json!({}))
        .await
        .expect("the audit log");
    audit["items"][0].clone()
}

#[laravel::test]
async fn ac_creg_05_removed_markets_are_cleaned_up_only_by_the_prune_command() {
    let (app, [retail, .., uk_retail]) = fixture::commerce_access().await;
    let (retail, uk_retail) = (json!(retail), json!(uk_retail));
    super::ac_access::on_a_removed_market(&app, &retail, &uk_retail).await;

    let sam = app
        .as_user("sam")
        .dispatch_json("commerce_markets_prune", json!({}))
        .await
        .expect_err("sam does not manage prices on every site");
    let plan = app.command(&["commerce:markets-prune", "--dry-run"]).await;
    let pruned = app
        .assert_writes_in_actions::<Commerce, _>(app.command(&["commerce:markets-prune"]))
        .await;
    let entry = newest_entry(&app).await;
    let again = app.command(&["commerce:markets-prune"]).await;

    assert_eq!(
        sam.to_json()["error"]["permission"],
        "commerce.prices.manage"
    );
    assert_eq!(plan.exit_code, 0, "{plan:?}");
    assert!(plan.stderr.contains("Would delete: uk-retail."), "{plan:?}");
    assert!(
        plan.stderr
            .contains("Would remove the markets from: retail."),
        "{plan:?}"
    );
    assert_eq!(pruned.exit_code, 0, "{pruned:?}");
    assert_eq!(entry["code"], "commerce.markets_pruned");
    assert_eq!(
        entry["actor"],
        json!({ "kind": "extension", "namespace": "commerce" })
    );
    assert_eq!(
        entry["details"],
        json!({ "markets": ["gone"], "deleted": ["uk-retail"], "changed": ["retail"] })
    );
    let ada = app.as_user("ada");
    ada.read_json(
        "commerce_price_list_get",
        json!({ "price_list": uk_retail["id"] }),
    )
    .await
    .expect_err("uk-retail is deleted");
    let kept = ada
        .read_json(
            "commerce_price_list_get",
            json!({ "price_list": retail["id"] }),
        )
        .await
        .expect("retail stays");
    assert_eq!(kept["markets"], json!(["eu"]));
    assert_eq!(again.exit_code, 0, "{again:?}");
    assert!(
        again
            .stderr
            .contains("No price list is on a removed market."),
        "{again:?}"
    );
    assert_eq!(newest_entry(&app).await, entry);
}
