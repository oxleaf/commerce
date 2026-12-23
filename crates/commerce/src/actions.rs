//! The writes of commerce as Oxleaf actions: each authorizes its principal and then hands
//! `validate` and `execute` to the operation of its module, which knows nothing of principals and
//! runs in the dispatch's transaction.
//!
//! The catalog, customer, exchange rate, tax and shipping actions need an install-wide capability,
//! so a denial carries the site `null`. The price list actions need `commerce.prices.manage` on
//! every site of the list's markets, so a denial names the first site where it is not held.
//! Managing active carts requires `commerce.carts.manage` on every site of the installation.
//!
//! Only commerce itself runs the leaf sync, guest changes and expired cart cleanup. These
//! actions have no command or MCP tool of their own.

use oxleaf::Error;
use oxleaf::action::{
    Action, ActionCx, ActionMeta, ErrorData, ErrorKind, ExtensionBuilder, Outcome, Permission,
    Principal,
};
use oxleaf::auth::{Capability, ExtensionCapability};

use crate::access::{all_sites, require, require_on_every_site};
use crate::capabilities::{
    CATALOG_MANAGE, CUSTOMERS_MANAGE, PRICES_MANAGE, RATES_MANAGE, SHIPPING_MANAGE, TAX_MANAGE,
};
use crate::cart::actions::{PruneCarts, UpdateCart, VisitCart, VisitedCart};
use crate::cart::reads::CartDetail;
use crate::catalog::lifecycle::{SyncLeafVariants, SyncedVariants};
use crate::catalog::lock::lock_product;
use crate::catalog::options::{CreateOption, DeleteOption, UpdateOption};
use crate::catalog::reads::{OptionView, VariantView};
use crate::catalog::variants::{
    ArchiveVariant, CreateVariant, ReorderVariants, ReorderedVariants, UnarchiveVariant,
    UpdateVariant,
};
use crate::customers::companies::{CreateCompany, DeleteCompany, UpdateCompany};
use crate::customers::groups::{CreateCustomerGroup, DeleteCustomerGroup, UpdateCustomerGroup};
use crate::customers::reads::{CompanyView, CustomerGroupView};
use crate::markets::CommerceSettings;
use crate::ops::OpCx;
use crate::ops::audit::{
    COMPANY_DELETED, CUSTOMER_GROUP_DELETED, EXCHANGE_RATE_CLEARED, EXCHANGE_RATE_SET,
    EXCHANGE_RATES_IMPORTED, LEAF_VARIANTS_SYNCED, MARKETS_PRUNED, OPTION_DELETED,
    PRICE_LIST_DELETED, PRICES_SET, SHIPPING_METHOD_DELETED, TAX_RATE_DELETED, TAX_ZONE_DELETED,
    VARIANT_ARCHIVED, VARIANT_UNARCHIVED,
};
use crate::ops::audit::{
    ORDER_CANCELLATION, ORDER_CANCELLED, ORDER_EXPIRED, ORDER_FULFILLED, ORDER_PAID, ORDER_PLACED,
    ORDER_VAT_REVIEWED, PAYMENT_REVIEWED, PAYMENT_STARTED, PAYMENT_UPDATED, REFUND_REQUESTED,
};
use crate::ops::audit::{ORDER_MAIL_REQUESTED, ORDER_MAIL_UPDATED};
use crate::order_mail::delivery::{ClaimOrderMail, FinishOrderMail};
use crate::order_mail::management::{MailSummary, ResendOrderMail};
use crate::orders::checkout::PlaceOrder;
use crate::orders::lifecycle::{
    CancelOrder, CompleteOrderCancellation, ConfirmOrderPayment, ExpireOrder, FulfillOrder,
    ReviewOrderVat,
};
use crate::orders::reads::OrderSummary;
use crate::payments::reads::{PaymentSummary, ReviewPayment};
use crate::payments::refunds::{ClaimRefund, RecordRefund, RefundPayment, RefundView};
use crate::payments::start::{ClaimPayment, RecordPaymentCreation, StartPayment};
use crate::payments::sync::RecordPayment;
use crate::prices::PriceListView;
use crate::prices::lists::{CreatePriceList, DeletePriceList, UpdatePriceList};
use crate::prices::prune::{PruneMarkets, PrunedMarkets};
use crate::prices::set_prices::{PricesSet, SetPrices};
use crate::rates::ExchangeRateView;
use crate::rates::actions::{ClearExchangeRate, ClearedRates, SetExchangeRate};
use crate::rates::import::{ImportExchangeRates, ImportedRates};
use crate::reads::settings;
use crate::shipping::methods::{CreateShippingMethod, DeleteShippingMethod, UpdateShippingMethod};
use crate::shipping::reads::ShippingMethodView;
use crate::tax::rates::{CreateTaxRate, DeleteTaxRate, UpdateTaxRate};
use crate::tax::reads::{TaxRateView, TaxZoneView};
use crate::tax::zones::{CreateTaxZone, DeleteTaxZone, UpdateTaxZone};

/// Registers every action of commerce with the extension.
pub(crate) fn register(ext: &mut ExtensionBuilder) {
    ext.action::<CreateOption>()
        .action::<UpdateOption>()
        .action::<DeleteOption>()
        .action::<CreateVariant>()
        .action::<UpdateVariant>()
        .action::<ReorderVariants>()
        .action::<ArchiveVariant>()
        .action::<UnarchiveVariant>()
        .action::<CreateCustomerGroup>()
        .action::<UpdateCustomerGroup>()
        .action::<DeleteCustomerGroup>()
        .action::<CreateCompany>()
        .action::<UpdateCompany>()
        .action::<DeleteCompany>()
        .action::<CreatePriceList>()
        .action::<UpdatePriceList>()
        .action::<DeletePriceList>()
        .action::<SetPrices>()
        .action::<SetExchangeRate>()
        .action::<ClearExchangeRate>()
        .action::<ImportExchangeRates>()
        .action::<PruneMarkets>()
        .action::<CreateTaxZone>()
        .action::<UpdateTaxZone>()
        .action::<DeleteTaxZone>()
        .action::<CreateTaxRate>()
        .action::<UpdateTaxRate>()
        .action::<DeleteTaxRate>()
        .action::<CreateShippingMethod>()
        .action::<UpdateShippingMethod>()
        .action::<DeleteShippingMethod>()
        .action::<PlaceOrder>()
        .action::<ResendOrderMail>()
        .action::<ClaimOrderMail>()
        .action::<FinishOrderMail>()
        .action::<CancelOrder>()
        .action::<FulfillOrder>()
        .action::<ReviewOrderVat>()
        .action::<ConfirmOrderPayment>()
        .action::<ExpireOrder>()
        .action::<CompleteOrderCancellation>()
        .action::<ClaimPayment>()
        .action::<RecordPaymentCreation>()
        .action::<RecordPayment>()
        .action::<RefundPayment>()
        .action::<ClaimRefund>()
        .action::<RecordRefund>()
        .action::<ReviewPayment>()
        .action::<StartPayment>()
        .action::<VisitCart>()
        .action::<UpdateCart>()
        .action::<PruneCarts>()
        .action::<SyncLeafVariants>();
}

/// The permission of `capability`, for an action's `needs`.
const fn needs(capability: ExtensionCapability) -> Permission {
    Permission::Capability(Capability::Extension(capability))
}

/// Implements [`Action`] for the input `$input` that needs `$needs`: the `META` of the wire name,
/// audit code, event, title, description and `destructive`, with `user_only: false` and both
/// transports; `authorize` as the check of the install-wide `$needs`, or as the `authorize` body
/// given, which checks the input's own target; `validate` and `execute` as the operation's own,
/// with the [`OpCx`] of the dispatch. `lock`, when given, takes the write's lock before validation.
macro_rules! action {
    (
        $input:ident -> $output:ty,
        $wire_name:literal,
        audit_code: $audit_code:expr,
        event: $event:literal,
        $title:literal,
        $description:literal,
        needs: $needs:expr,
        destructive: $destructive:literal $(, lock: $lock:path)?
    ) => {
        action!(
            $input -> $output,
            $wire_name,
            audit_code: $audit_code,
            event: $event,
            $title,
            $description,
            needs: $needs,
            destructive: $destructive,
            authorize: |_input, cx| require(&*cx, $needs).await
            $(, lock: $lock)?
        );
    };
    (
        $input:ident -> $output:ty,
        $wire_name:literal,
        audit_code: $audit_code:expr,
        event: $event:literal,
        $title:literal,
        $description:literal,
        needs: $needs:expr,
        destructive: $destructive:literal,
        authorize: |$this:ident, $cx:ident| $authorize:expr
        $(, lock: $lock:path)?
    ) => {
        impl Action for $input {
            type Output = $output;
            const META: ActionMeta = ActionMeta {
                name: stringify!($input),
                wire_name: $wire_name,
                audit_code: $audit_code,
                event: $event,
                title: $title,
                description: $description,
                needs: &[needs($needs)],
                user_only: false,
                cli: true,
                mcp: true,
                destructive: $destructive,
            };

            async fn authorize(&self, $cx: &mut ActionCx<'_>) -> Result<(), Error> {
                let $this = self;
                $authorize
            }

            async fn validate(&self, cx: &mut ActionCx<'_>) -> Result<(), Error> {
                $($lock(self, cx).await?;)?
                let settings = settings().await?;
                $input::validate(self, &op_cx(cx, &settings, Self::META.name)).await
            }

            async fn execute(self, cx: &mut ActionCx<'_>) -> Result<Outcome<$output>, Error> {
                let settings = settings().await?;
                $input::execute(self, &op_cx(cx, &settings, Self::META.name)).await
            }
        }
    };
}

action!(
    CreateOption -> OptionView,
    "commerce_option_create",
    audit_code: "created",
    event: "OptionCreated",
    "Create an option",
    "Adds an option such as size to a purchasable leaf, with its values in order. Every variant \
     the leaf already has gets the option's first value.",
    needs: CATALOG_MANAGE,
    destructive: false,
    lock: lock_product
);

action!(
    UpdateOption -> OptionView,
    "commerce_option_update",
    audit_code: "updated",
    event: "OptionUpdated",
    "Update an option",
    "Changes an option's label and its values, in order. A value left out is removed, which no \
     variant may still have.",
    needs: CATALOG_MANAGE,
    destructive: false,
    lock: lock_product
);

action!(
    DeleteOption -> OptionView,
    "commerce_option_delete",
    audit_code: OPTION_DELETED,
    event: "OptionDeleted",
    "Delete an option",
    "Deletes an option and its values while its leaf has at most one variant that is not \
     archived; the variants lose their value of it.",
    needs: CATALOG_MANAGE,
    destructive: true,
    lock: lock_product
);

action!(
    CreateVariant -> VariantView,
    "commerce_variant_create",
    audit_code: "created",
    event: "VariantCreated",
    "Create a variant",
    "Adds a variant with its own SKU to a purchasable leaf, with one value of each of the leaf's \
     options.",
    needs: CATALOG_MANAGE,
    destructive: false,
    lock: lock_product
);

action!(
    UpdateVariant -> VariantView,
    "commerce_variant_update",
    audit_code: "updated",
    event: "VariantUpdated",
    "Update a variant",
    "Changes a variant's SKU, status, option values or measures.",
    needs: CATALOG_MANAGE,
    destructive: false,
    lock: lock_product
);

action!(
    ReorderVariants -> ReorderedVariants,
    "commerce_variants_reorder",
    audit_code: "reordered",
    event: "VariantsReordered",
    "Reorder variants",
    "Puts every variant of a leaf, archived ones included, in a new order.",
    needs: CATALOG_MANAGE,
    destructive: false,
    lock: lock_product
);

action!(
    ArchiveVariant -> VariantView,
    "commerce_variant_archive",
    audit_code: VARIANT_ARCHIVED,
    event: "VariantArchived",
    "Archive a variant",
    "Stops selling a variant and keeps it for the orders that refer to it.",
    needs: CATALOG_MANAGE,
    destructive: false,
    lock: lock_product
);

action!(
    UnarchiveVariant -> VariantView,
    "commerce_variant_unarchive",
    audit_code: VARIANT_UNARCHIVED,
    event: "VariantUnarchived",
    "Unarchive a variant",
    "Brings an archived variant back as inactive, when no other variant of its leaf has its \
     option values.",
    needs: CATALOG_MANAGE,
    destructive: false,
    lock: lock_product
);

action!(
    CreateCustomerGroup -> CustomerGroupView,
    "commerce_customer_group_create",
    audit_code: "created",
    event: "CustomerGroupCreated",
    "Create a customer group",
    "Adds a customer group such as dealers, with a handle no other group has.",
    needs: CUSTOMERS_MANAGE,
    destructive: false
);

action!(
    UpdateCustomerGroup -> CustomerGroupView,
    "commerce_customer_group_update",
    audit_code: "updated",
    event: "CustomerGroupUpdated",
    "Update a customer group",
    "Changes a customer group's handle or name.",
    needs: CUSTOMERS_MANAGE,
    destructive: false
);

action!(
    DeleteCustomerGroup -> CustomerGroupView,
    "commerce_customer_group_delete",
    audit_code: CUSTOMER_GROUP_DELETED,
    event: "CustomerGroupDeleted",
    "Delete a customer group",
    "Deletes a customer group that no company is in and no price list is for.",
    needs: CUSTOMERS_MANAGE,
    destructive: true
);

action!(
    CreateCompany -> CompanyView,
    "commerce_company_create",
    audit_code: "created",
    event: "CompanyCreated",
    "Create a company",
    "Adds a business customer, in at most one customer group.",
    needs: CUSTOMERS_MANAGE,
    destructive: false
);

action!(
    UpdateCompany -> CompanyView,
    "commerce_company_update",
    audit_code: "updated",
    event: "CompanyUpdated",
    "Update a company",
    "Changes a company's name, VAT number or customer group.",
    needs: CUSTOMERS_MANAGE,
    destructive: false
);

action!(
    DeleteCompany -> CompanyView,
    "commerce_company_delete",
    audit_code: COMPANY_DELETED,
    event: "CompanyDeleted",
    "Delete a company",
    "Deletes a company that no price list is for.",
    needs: CUSTOMERS_MANAGE,
    destructive: true
);

action!(
    CreatePriceList -> PriceListView,
    "commerce_price_list_create",
    audit_code: "created",
    event: "PriceListCreated",
    "Create a price list",
    "Adds a price list for everyone, a customer group or a company, with prices in a base \
     currency for one or more markets and the other currencies it offers.",
    needs: PRICES_MANAGE,
    destructive: false,
    authorize: |input, cx| {
        let settings = settings().await?;
        input.authorize(cx.access(), cx.principal(), &settings).await
    }
);

action!(
    UpdatePriceList -> PriceListView,
    "commerce_price_list_update",
    audit_code: "updated",
    event: "PriceListUpdated",
    "Update a price list",
    "Changes a price list's handle, name, tax basis, priority, status, validity, markets or \
     offered currencies.",
    needs: PRICES_MANAGE,
    destructive: false,
    authorize: |input, cx| {
        let settings = settings().await?;
        input.authorize(cx.access(), cx.principal(), &settings).await
    }
);

action!(
    DeletePriceList -> PriceListView,
    "commerce_price_list_delete",
    audit_code: PRICE_LIST_DELETED,
    event: "PriceListDeleted",
    "Delete a price list",
    "Deletes a price list with its markets, currencies and prices.",
    needs: PRICES_MANAGE,
    destructive: true,
    authorize: |input, cx| {
        let settings = settings().await?;
        input.authorize(cx.access(), cx.principal(), &settings).await
    }
);

action!(
    SetPrices -> PricesSet,
    "commerce_prices_set",
    audit_code: PRICES_SET,
    event: "PricesSet",
    "Set prices",
    "Stores or removes up to 500 prices of a price list, each for a variant, a currency and a \
     minimum quantity; a row without an amount removes its price.",
    needs: PRICES_MANAGE,
    destructive: false,
    authorize: |input, cx| {
        let settings = settings().await?;
        input.authorize(cx.access(), cx.principal(), &settings).await
    }
);

action!(
    SetExchangeRate -> ExchangeRateView,
    "commerce_exchange_rate_set",
    audit_code: EXCHANGE_RATE_SET,
    event: "ExchangeRateSet",
    "Set an exchange rate",
    "Stores a manual rate for one currency pair, pinned or competing with the provider's rate by \
     when it was observed.",
    needs: RATES_MANAGE,
    destructive: false
);

action!(
    ClearExchangeRate -> ClearedRates,
    "commerce_exchange_rate_clear",
    audit_code: EXCHANGE_RATE_CLEARED,
    event: "ExchangeRateCleared",
    "Clear an exchange rate",
    "Removes every manual rate of one currency pair, so the pair returns to the provider's rate.",
    needs: RATES_MANAGE,
    destructive: false
);

action!(
    ImportExchangeRates -> ImportedRates,
    "commerce_exchange_rates_import",
    audit_code: EXCHANGE_RATES_IMPORTED,
    event: "ExchangeRatesImported",
    "Import exchange rates",
    "Stores rates of the site's rate provider, each from the provider's base currency.",
    needs: RATES_MANAGE,
    destructive: false
);

action!(
    CreateTaxZone -> TaxZoneView,
    "commerce_tax_zone_create",
    audit_code: "created",
    event: "TaxZoneCreated",
    "Create a tax zone",
    "Adds a tax zone such as de, with the countries and regions it covers; a country or region \
     belongs to at most one zone.",
    needs: TAX_MANAGE,
    destructive: false
);

action!(
    UpdateTaxZone -> TaxZoneView,
    "commerce_tax_zone_update",
    audit_code: "updated",
    event: "TaxZoneUpdated",
    "Update a tax zone",
    "Changes a tax zone's handle or name, or replaces its countries and regions as a whole.",
    needs: TAX_MANAGE,
    destructive: false
);

action!(
    DeleteTaxZone -> TaxZoneView,
    "commerce_tax_zone_delete",
    audit_code: TAX_ZONE_DELETED,
    event: "TaxZoneDeleted",
    "Delete a tax zone",
    "Deletes a tax zone with its countries, regions and rates.",
    needs: TAX_MANAGE,
    destructive: true
);

action!(
    CreateTaxRate -> TaxRateView,
    "commerce_tax_rate_create",
    audit_code: "created",
    event: "TaxRateCreated",
    "Create a tax rate",
    "Adds the percentage a tax zone charges on a tax category, from an optional start until an \
     optional end that no other rate of the zone and category overlaps.",
    needs: TAX_MANAGE,
    destructive: false
);

action!(
    UpdateTaxRate -> TaxRateView,
    "commerce_tax_rate_update",
    audit_code: "updated",
    event: "TaxRateUpdated",
    "Update a tax rate",
    "Changes a tax rate's percentage, start or end.",
    needs: TAX_MANAGE,
    destructive: false
);

action!(
    DeleteTaxRate -> TaxRateView,
    "commerce_tax_rate_delete",
    audit_code: TAX_RATE_DELETED,
    event: "TaxRateDeleted",
    "Delete a tax rate",
    "Deletes a tax rate.",
    needs: TAX_MANAGE,
    destructive: true
);

action!(
    CreateShippingMethod -> ShippingMethodView,
    "commerce_shipping_method_create",
    audit_code: "created",
    event: "ShippingMethodCreated",
    "Create a shipping method",
    "Adds a shipping method such as postnl to a market, with its name per locale, the countries of \
     the market it serves, its weight tiers per currency and the goods total from which it is \
     free.",
    needs: SHIPPING_MANAGE,
    destructive: false
);

action!(
    UpdateShippingMethod -> ShippingMethodView,
    "commerce_shipping_method_update",
    audit_code: "updated",
    event: "ShippingMethodUpdated",
    "Update a shipping method",
    "Changes a shipping method's fields; its countries, rates and free-from amounts are each \
     replaced as a whole.",
    needs: SHIPPING_MANAGE,
    destructive: false
);

action!(
    DeleteShippingMethod -> ShippingMethodView,
    "commerce_shipping_method_delete",
    audit_code: SHIPPING_METHOD_DELETED,
    event: "ShippingMethodDeleted",
    "Delete a shipping method",
    "Deletes a shipping method with its countries, rates and free-from amounts.",
    needs: SHIPPING_MANAGE,
    destructive: true
);

/// The context of an operation that an action runs, for the action `action`: the dispatch's now,
/// its principal's actor and source, and the dispatch's transaction, which sees its own writes.
pub(crate) fn op_cx<'a>(
    cx: &'a mut ActionCx<'_>,
    settings: &'a CommerceSettings,
    action: &'static str,
) -> OpCx<'a> {
    let now = cx.now();
    let actor = *cx.principal().actor();
    let source = cx.principal().source();
    OpCx {
        now,
        actor,
        source,
        action,
        storage: &*cx.tx(),
        settings,
    }
}

action!(
    PruneMarkets -> PrunedMarkets,
    "commerce_markets_prune",
    audit_code: MARKETS_PRUNED,
    event: "MarketsPruned",
    "Clean up removed markets",
    "Deletes the price lists whose markets are all no longer configured, with their prices, and \
     removes those markets from the other lists.",
    needs: PRICES_MANAGE,
    destructive: true,
    authorize: |_input, cx| {
        // Pruning touches lists on every site, so it needs prices.manage on all of them; with
        // no configured site at all, only commerce itself.
        let settings = settings().await?;
        let sites = all_sites(&settings);
        if sites.is_empty() && !is_commerce(cx.principal()) {
            return cx
                .access()
                .capability(cx.principal(), PRICES_MANAGE.into(), None)
                .await;
        }
        require_on_every_site(cx.access(), cx.principal(), PRICES_MANAGE, &sites).await
    }
);

action!(
    UpdateCart -> CartDetail,
    "commerce_cart_update",
    audit_code: "updated",
    event: "CartUpdated",
    "Update a cart",
    "Edit the lines or choices of an active cart. Requires cart management on every site.",
    needs: crate::capabilities::CARTS_MANAGE,
    destructive: false,
    authorize: |_input, cx| {
        crate::access::require_for_carts(cx, cx.sites(), crate::capabilities::CARTS_MANAGE).await
    }
);

action!(
    ResendOrderMail -> MailSummary, "commerce_order_mail_resend",
    audit_code: ORDER_MAIL_REQUESTED,
    event: "OrderMailRequested",
    "Resend an order email",
    "Send an eligible order email again to the original recipient.",
    needs: crate::capabilities::ORDERS_MANAGE,
    destructive: true,
    authorize: |input, cx| crate::orders::manage(cx, input.order).await
);

action!(
    PlaceOrder -> OrderSummary, "commerce_order_place",
    audit_code: ORDER_PLACED,
    event: "OrderPlaced",
    "Place an order",
    "Place the exact cart and customer details approved in a checkout review.",
    needs: crate::capabilities::ORDERS_MANAGE,
    destructive: false,
    authorize: |input, cx| {
        if input.visitor.is_some() && is_commerce(cx.principal()) {
            Ok(())
        } else {
            crate::orders::staff_checkout(cx,cx.sites(),&input.site).await
        }
    }
);

action!(
    CancelOrder -> OrderSummary, "commerce_order_cancel",
    audit_code: ORDER_CANCELLATION,
    event: "OrderCancelled",
    "Cancel an order",
    "Cancel an unpaid order once its provider payment is safely closed.",
    needs: crate::capabilities::ORDERS_MANAGE,
    destructive: true,
    authorize: |input,cx| crate::orders::manage(cx,input.order).await
);

action!(
    FulfillOrder -> OrderSummary, "commerce_order_fulfill",
    audit_code: ORDER_FULFILLED,
    event: "OrderFulfilled",
    "Fulfill an order",
    "Mark a paid order as fulfilled.",
    needs: crate::capabilities::ORDERS_MANAGE,
    destructive: false,
    authorize: |input,cx| crate::orders::manage(cx,input.order).await
);

action!(
    ReviewOrderVat -> OrderSummary, "commerce_order_vat_review",
    audit_code: ORDER_VAT_REVIEWED,
    event: "OrderVatReviewed",
    "Review order VAT",
    "Record whether VAT is due or a correction is needed. Leave amounts and payments intact.",
    needs: crate::capabilities::ORDERS_MANAGE,
    destructive: false,
    authorize: |input,cx| crate::orders::manage(cx,input.order).await
);

/// Internal writes have neither transport. Only this extension may dispatch them.
macro_rules! internal_action {
    ($input:ident -> $output:ty, $wire:literal, $code:expr, $event:literal,
        $title:literal, $description:literal, destructive: $destructive:literal) => {
        impl Action for $input {
            type Output = $output;
            const META: ActionMeta = ActionMeta {
                name: stringify!($input),
                wire_name: $wire,
                audit_code: $code,
                event: $event,
                title: $title,
                description: $description,
                needs: &[],
                user_only: false,
                cli: false,
                mcp: false,
                destructive: $destructive,
            };

            fn authorize(
                &self,
                cx: &mut ActionCx<'_>,
            ) -> impl Future<Output = Result<(), Error>> + Send {
                std::future::ready(if is_commerce(cx.principal()) {
                    Ok(())
                } else {
                    Err(only_commerce(Self::META.wire_name))
                })
            }

            async fn validate(&self, cx: &mut ActionCx<'_>) -> Result<(), Error> {
                let settings = settings().await?;
                $input::validate(self, &op_cx(cx, &settings, Self::META.name)).await
            }

            async fn execute(self, cx: &mut ActionCx<'_>) -> Result<Outcome<$output>, Error> {
                let settings = settings().await?;
                $input::execute(self, &op_cx(cx, &settings, Self::META.name)).await
            }
        }
    };
}

internal_action!(
    ClaimOrderMail -> Option<i64>, "commerce_order_mail_claim", ORDER_MAIL_UPDATED,
    "OrderMailUpdated", "Claim an order email", "Claim one delivery for a bounded attempt.",
    destructive: false
);

internal_action!(
    FinishOrderMail -> (), "commerce_order_mail_finish", ORDER_MAIL_UPDATED,
    "OrderMailUpdated", "Record an order email outcome", "Record the outcome of a mail hand-off.",
    destructive: false
);

internal_action!(
    CompleteOrderCancellation -> OrderSummary, "commerce_order_cancellation_complete", ORDER_CANCELLED,
    "OrderCancelled", "Complete order cancellation",
    "Close an order once the provider has confirmed it was not paid.",
    destructive: true
);

internal_action!(
    ClaimPayment -> Option<i64>, "commerce_payment_claim", PAYMENT_UPDATED,
    "PaymentUpdated", "Claim a payment request",
    "Claim a committed request for submission to its provider.",
    destructive: false
);

internal_action!(
    RecordPaymentCreation -> (), "commerce_payment_creation_record", PAYMENT_UPDATED,
    "PaymentUpdated", "Record payment creation",
    "Record the provider's response to a single attempt.",
    destructive: false
);

internal_action!(
    RecordPayment -> bool, "commerce_payment_record", PAYMENT_UPDATED,
    "PaymentUpdated", "Update a payment",
    "Record a verified provider observation and its refund history.",
    destructive: false
);

action!(
    RefundPayment -> RefundView, "commerce_payment_refund",
    audit_code: REFUND_REQUESTED,
    event: "PaymentUpdated",
    "Request a refund",
    "Reserve all or part of the refundable balance for return to the customer.",
    needs: crate::capabilities::ORDERS_MANAGE,
    destructive: true,
    authorize: |input, cx| crate::payments::manage(cx, input.payment).await
);

internal_action!(
    ClaimRefund -> bool, "commerce_refund_claim", PAYMENT_UPDATED,
    "PaymentUpdated", "Claim a refund request",
    "Recheck and claim a reserved refund before submission.",
    destructive: false
);

internal_action!(
    RecordRefund -> (), "commerce_refund_record", PAYMENT_UPDATED,
    "PaymentUpdated", "Record a refund",
    "Record a refund result without changing order totals or inventory.",
    destructive: false
);

action!(
    ReviewPayment -> PaymentSummary, "commerce_payment_review",
    audit_code: PAYMENT_REVIEWED,
    event: "PaymentUpdated",
    "Review a payment",
    "Record a review of a financial exception without moving money.",
    needs: crate::capabilities::ORDERS_MANAGE,
    destructive: false,
    authorize: |input, cx| crate::payments::manage(cx, input.payment).await
);

action!(
    StartPayment -> PaymentSummary, "commerce_payment_start",
    audit_code: PAYMENT_STARTED,
    event: "PaymentUpdated",
    "Start a payment",
    "Start or resume payment of the original order total.",
    needs: crate::capabilities::ORDERS_MANAGE,
    destructive: false,
    authorize: |input, cx| {
        if input.guest && is_commerce(cx.principal()) {
            Ok(())
        } else {
            crate::orders::manage(cx, input.order).await
        }
    }
);

internal_action!(
    ConfirmOrderPayment -> OrderSummary, "commerce_order_payment_confirm", ORDER_PAID,
    "OrderPaid", "Confirm payment",
    "Apply a provider-confirmed payment and take stock exactly once.",
    destructive: false
);

internal_action!(
    ExpireOrder -> OrderSummary, "commerce_order_expire", ORDER_EXPIRED,
    "OrderExpired", "Expire an order",
    "Expire an unpaid order at its payment deadline and discard its cart.",
    destructive: true
);

internal_action!(
    SyncLeafVariants -> SyncedVariants, "commerce_leaf_variants_sync", LEAF_VARIANTS_SYNCED,
    "LeafVariantsSynced", "Sync variants with their leaf",
    "Brings the variants of a trashed, restored or purged leaf and its descendants \
     in step with the leaf. Only commerce itself runs it, on core's leaf events.",
    destructive: false
);

internal_action!(
    VisitCart -> VisitedCart, "commerce_cart_visit", "updated",
    "CartUpdated", "Change a guest cart",
    "Apply a visitor's changes or reconcile a cart on the current site.",
    destructive: false
);

internal_action!(
    PruneCarts -> u64, "commerce_carts_prune", crate::ops::audit::CARTS_PRUNED,
    "CartsPruned", "Remove expired carts",
    "Delete expired carts and their lines.",
    destructive: true
);

/// The refusal of `action`, which only commerce itself may run, to any other principal: a
/// `PermissionDenied` with no permission, since no grant lets another principal run it, and the
/// reason `extension_only`.
fn only_commerce(action: &str) -> Error {
    Error::new(
        ErrorKind::PermissionDenied,
        format!("Only commerce itself runs {action}."),
        ErrorData::PermissionDenied {
            permission: None,
            site: None,
            reason: Some("extension_only".to_owned()),
        },
    )
}

/// Whether `principal` is commerce's own (`Principal::extension::<Commerce>()`).
fn is_commerce(principal: &Principal) -> bool {
    matches!(
        principal.actor(),
        oxleaf::action::Actor::Extension { namespace } if *namespace == "commerce"
    )
}
