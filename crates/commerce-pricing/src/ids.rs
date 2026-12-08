//! Identifiers and handles that a price query and a price list refer to.

use uuid::Uuid;

macro_rules! id {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        ///
        /// Its wire form is the UUID string.
        #[derive(
            Clone,
            Copy,
            Debug,
            PartialEq,
            Eq,
            Hash,
            PartialOrd,
            Ord,
            serde::Serialize,
            serde::Deserialize,
            schemars::JsonSchema,
        )]
        #[serde(transparent)]
        #[schemars(transparent)]
        pub struct $name(pub Uuid);

        impl From<Uuid> for $name {
            fn from(id: Uuid) -> $name {
                $name(id)
            }
        }
    };
}

id!(
    /// The id of a variant (`commerce_variants.id`).
    VariantId
);
id!(
    /// The id of a price list (`commerce_price_lists.id`).
    PriceListId
);
id!(
    /// The id of a customer group (`commerce_customer_groups.id`).
    CustomerGroupId
);
id!(
    /// The id of a company (`commerce_companies.id`).
    CompanyId
);

/// The handle of a market of the site's commerce configuration, such as `eu`.
///
/// Its wire form is the handle string. The configuration checks the handle's shape at
/// boot; this type only carries it.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
    schemars::JsonSchema,
)]
#[serde(transparent)]
#[schemars(transparent)]
pub struct MarketHandle(String);

impl MarketHandle {
    /// Wraps a handle.
    pub fn new(handle: impl Into<String>) -> MarketHandle {
        MarketHandle(handle.into())
    }

    /// The handle.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
