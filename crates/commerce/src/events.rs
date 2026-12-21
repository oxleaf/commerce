//! The events of commerce's actions.
//!
//! Actions emit events after commit. Each public struct is named after what happened with
//! core's [`EventMeta`] as `meta` and only the identifiers of what changed as payload. An event
//! derives the framework's `Event` and `Queueable`, so a site listens to one by its type on the
//! framework's event bus, inline or on a queue worker:
//!
//! ```ignore
//! #[listener(queued)]
//! pub async fn reindex(
//!     event: Event<oxleaf_commerce::events::VariantUpdated>,
//! ) -> laravel::Result<()> {
//!     // reindex the variant's leaf, purge a cache, …
//! }
//! ```
//!
//! A queued listener's job stores the event's `serde` form, so that form is a compatibility
//! contract: a payload member added later, when a consumer needs it, carries `#[serde(default)]`.

use laravel::str::Uuid;
use oxleaf::action::EventMeta;
use oxleaf::id::LeafId;
use oxleaf_commerce_pricing::{CompanyId, CustomerGroupId, PriceListId, VariantId};
use oxleaf_money::Currency;

/// Declares an event: a public struct with `meta` and the payload fields, deriving `serde`'s
/// traits and the framework's `Event` and `Queueable`, and its [`ContentEvent`] implementation
/// whose JSON form is flat: `event`, the members of the meta, then the payload fields in
/// declaration order.
///
/// [`ContentEvent`]: oxleaf::action::ContentEvent
macro_rules! event {
    (
        $(#[$doc:meta])*
        $name:ident {
            $($(#[$field_doc:meta])* $field:ident: $type:ty,)*
        }
    ) => {
        $(#[$doc])*
        #[derive(
            Clone,
            Debug,
            PartialEq,
            ::serde::Serialize,
            ::serde::Deserialize,
            ::laravel::event::Event,
            ::laravel::queue::Queueable,
        )]
        pub struct $name {
            /// Who acted, through which source, in which action and when.
            pub meta: EventMeta,
            $($(#[$field_doc])* pub $field: $type,)*
        }

        impl ::oxleaf::action::ContentEvent for $name {
            fn name(&self) -> &'static str {
                stringify!($name)
            }

            fn meta(&self) -> &EventMeta {
                &self.meta
            }

            fn to_json(&self) -> ::serde_json::Value {
                let mut payload = ::serde_json::Map::new();
                $(
                    payload.insert(
                        stringify!($field).to_owned(),
                        ::serde_json::to_value(&self.$field).unwrap_or(::serde_json::Value::Null),
                    );
                )*
                self.meta.json(stringify!($name), ::serde_json::Value::Object(payload))
            }
        }
    };
}

event! {
    /// `CreateOption` created an option of a purchasable leaf.
    OptionCreated {
        /// The new option.
        option: Uuid,
        /// Its leaf.
        leaf: LeafId,
    }
}

event! {
    /// `UpdateOption` changed an option's label or values.
    OptionUpdated {
        /// The option.
        option: Uuid,
        /// Its leaf.
        leaf: LeafId,
    }
}

event! {
    /// `DeleteOption` deleted an option and its values.
    OptionDeleted {
        /// The deleted option.
        option: Uuid,
        /// Its leaf.
        leaf: LeafId,
    }
}

event! {
    /// `CreateVariant` created a variant of a purchasable leaf.
    VariantCreated {
        /// The new variant.
        variant: VariantId,
        /// Its leaf.
        leaf: LeafId,
    }
}

event! {
    /// `UpdateVariant` changed a variant.
    VariantUpdated {
        /// The variant.
        variant: VariantId,
        /// Its leaf.
        leaf: LeafId,
    }
}

event! {
    /// `ArchiveVariant` archived a variant.
    VariantArchived {
        /// The variant.
        variant: VariantId,
        /// Its leaf.
        leaf: LeafId,
    }
}

event! {
    /// `UnarchiveVariant` brought an archived variant back as `inactive`.
    VariantUnarchived {
        /// The variant.
        variant: VariantId,
        /// Its leaf.
        leaf: LeafId,
    }
}

event! {
    /// `ReorderVariants` gave a leaf's variants a new order.
    VariantsReordered {
        /// The leaf.
        leaf: LeafId,
    }
}

event! {
    /// `SyncLeafVariants` made variants follow their leaf into the trash, out of it or through its
    /// purge, or changed where the leaf is live and so where its variants are sellable.
    LeafVariantsSynced {
        /// The leaves whose variants or live sites changed, sorted.
        leaves: Vec<LeafId>,
        /// The changed variants, by SKU; empty when only the sites where a leaf is live changed.
        variants: Vec<VariantId>,
    }
}

event! {
    /// `CreateCustomerGroup` created a customer group.
    CustomerGroupCreated {
        /// The new group.
        customer_group: CustomerGroupId,
    }
}

event! {
    /// `UpdateCustomerGroup` changed a customer group.
    CustomerGroupUpdated {
        /// The group.
        customer_group: CustomerGroupId,
    }
}

event! {
    /// `DeleteCustomerGroup` deleted a customer group.
    CustomerGroupDeleted {
        /// The deleted group.
        customer_group: CustomerGroupId,
    }
}

event! {
    /// `CreateCompany` created a company.
    CompanyCreated {
        /// The new company.
        company: CompanyId,
    }
}

event! {
    /// `UpdateCompany` changed a company.
    CompanyUpdated {
        /// The company.
        company: CompanyId,
    }
}

event! {
    /// `DeleteCompany` deleted a company.
    CompanyDeleted {
        /// The deleted company.
        company: CompanyId,
    }
}

event! {
    /// `CreatePriceList` created a price list.
    PriceListCreated {
        /// The new list.
        price_list: PriceListId,
    }
}

event! {
    /// `UpdatePriceList` changed a price list.
    PriceListUpdated {
        /// The list.
        price_list: PriceListId,
    }
}

event! {
    /// `DeletePriceList` deleted a price list and its prices.
    PriceListDeleted {
        /// The deleted list.
        price_list: PriceListId,
    }
}

event! {
    /// `SetPrices` set or removed prices of a price list.
    PricesSet {
        /// The list.
        price_list: PriceListId,
        /// The variants whose prices changed, sorted.
        variants: Vec<VariantId>,
        /// The currencies of the changed prices, sorted.
        currencies: Vec<Currency>,
    }
}

event! {
    /// `SetExchangeRate` stored a manual rate of a pair.
    ExchangeRateSet {
        /// The pair's base currency.
        base: Currency,
        /// The pair's quote currency.
        quote: Currency,
    }
}

event! {
    /// `ClearExchangeRate` removed the manual rates of a pair.
    ExchangeRateCleared {
        /// The pair's base currency.
        base: Currency,
        /// The pair's quote currency.
        quote: Currency,
    }
}

event! {
    /// `ImportExchangeRates` stored the rates of the site's provider.
    ExchangeRatesImported {
        /// The provider's name, such as `ecb`.
        provider: String,
        /// How many rates were stored.
        count: usize,
    }
}

event! {
    /// `PruneMarkets` cleaned up the price lists of markets the configuration no longer has.
    MarketsPruned {
        /// The removed market handles, sorted.
        markets: Vec<String>,
        /// The lists deleted because all their markets were removed.
        deleted: Vec<PriceListId>,
        /// The lists that only lost a removed market.
        changed: Vec<PriceListId>,
    }
}

event! {
    /// `CreateTaxZone` created a tax zone with its members.
    TaxZoneCreated {
        /// The zone.
        tax_zone: Uuid,
    }
}

event! {
    /// `UpdateTaxZone` changed a tax zone's handle, name or members.
    TaxZoneUpdated {
        /// The zone.
        tax_zone: Uuid,
    }
}

event! {
    /// `DeleteTaxZone` deleted a tax zone with its members and rates.
    TaxZoneDeleted {
        /// The zone.
        tax_zone: Uuid,
    }
}

event! {
    /// `CreateTaxRate` created a rate of a tax zone.
    TaxRateCreated {
        /// The rate.
        tax_rate: Uuid,
        /// Its zone.
        tax_zone: Uuid,
    }
}

event! {
    /// `UpdateTaxRate` changed a tax rate's percentage or period.
    TaxRateUpdated {
        /// The rate.
        tax_rate: Uuid,
        /// Its zone.
        tax_zone: Uuid,
    }
}

event! {
    /// `DeleteTaxRate` deleted a tax rate.
    TaxRateDeleted {
        /// The rate.
        tax_rate: Uuid,
        /// Its zone.
        tax_zone: Uuid,
    }
}

event! {
    /// `CreateShippingMethod` created a shipping method with its countries, rates and free-from
    /// amounts.
    ShippingMethodCreated {
        /// The method.
        shipping_method: Uuid,
    }
}

event! {
    /// `UpdateShippingMethod` changed a shipping method.
    ShippingMethodUpdated {
        /// The method.
        shipping_method: Uuid,
    }
}

event! {
    /// `DeleteShippingMethod` deleted a shipping method with its countries, rates and free-from
    /// amounts.
    ShippingMethodDeleted {
        /// The method.
        shipping_method: Uuid,
    }
}

event! {
    /// A guest or manager changed a cart, including creating or clearing it.
    CartUpdated {
        /// The cart whose contents changed.
        cart: Uuid,
    }
}

event! {
    /// The scheduled cleanup removed one or more expired carts.
    CartsPruned {
        /// How many expired carts were deleted.
        count: u64,
    }
}

event! {
    /// A guest or staff member placed an order.
    OrderPlaced {
        /// The order id.
        order: Uuid,
    }
}

event! {
    /// An order manager requested another copy for the original buyer.
    OrderMailRequested {
        /// The order id.
        order: Uuid,
        /// The delivery id.
        delivery: Uuid,
    }
}

event! {
    /// Delivery progress changed. The actual message is private.
    OrderMailUpdated {
        /// The order id.
        order: Uuid,
        /// The delivery id.
        delivery: Uuid,
    }
}

event! {
    /// An attempt or a refund on it changed. Read the current details with order permission.
    PaymentUpdated {
        /// The order id.
        order: Uuid,
        /// The local payment id.
        payment: Uuid,
    }
}

event! {
    /// The first confirmed payment made the order paid.
    OrderPaid {
        /// The order id.
        order: Uuid,
    }
}

event! {
    /// The shop fulfilled the paid order.
    OrderFulfilled {
        /// The order id.
        order: Uuid,
    }
}

event! {
    /// The shop cancelled an unpaid order.
    OrderCancelled {
        /// The order id.
        order: Uuid,
    }
}

event! {
    /// The payment deadline passed for an unpaid order.
    OrderExpired {
        /// The order id.
        order: Uuid,
    }
}

event! {
    /// A reviewer assessed the VAT on an order.
    OrderVatReviewed {
        /// The order id.
        order: Uuid,
    }
}
