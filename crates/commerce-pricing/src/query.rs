//! What a price is asked for.

use jiff::Timestamp;
use oxleaf_money::Currency;

use crate::ids::{CompanyId, CustomerGroupId, MarketHandle, VariantId};

/// A request for the unit price of one variant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PriceQuery {
    /// The variant priced.
    pub variant: VariantId,
    /// How many are bought; picks the quantity tier.
    pub quantity: Quantity,
    /// The currency the price is wanted in.
    pub currency: Currency,
    /// The market the price is for.
    pub market: MarketHandle,
    /// Who buys, which decides the group and company lists that apply.
    pub customer: CustomerContext,
    /// The moment the price is resolved for. Passed in: this crate has no clock.
    pub at: Timestamp,
    /// Whether the variant is sellable where the price is asked. Passed in: this crate reads no
    /// catalogue. Resolution never refuses on it and copies it into [`ResolvedPrice`], because a
    /// price is also previewed for a variant that is not on sale.
    ///
    /// [`ResolvedPrice`]: crate::ResolvedPrice
    pub sellable: bool,
}

/// Who a price is resolved for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CustomerContext {
    /// No known customer: only `default` lists apply.
    Anonymous,
    /// A customer in a customer group: its `group` lists and `default` lists apply.
    Group(CustomerGroupId),
    /// A company: its own `company` lists, the `group` lists of its group, if any, and
    /// `default` lists apply.
    Company {
        /// The company.
        id: CompanyId,
        /// The company's customer group.
        group: Option<CustomerGroupId>,
    },
}

/// A number of units of one variant: on a cart or order line, or the lower bound of a
/// quantity tier. Always at least 1, so an empty or negative quantity cannot reach a
/// calculation.
///
/// Its wire form is the integer; reading a value below 1 fails as an integer out of range
/// (`invalid value: integer `0`, expected an integer of at least 1`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(into = "i64")]
pub struct Quantity(i64);

impl Quantity {
    /// One unit.
    pub const ONE: Quantity = Quantity(1);

    /// A quantity of `value` units, at least 1.
    ///
    /// # Errors
    ///
    /// [`InvalidQuantity`] when `value` is 0 or below.
    pub fn new(value: i64) -> Result<Quantity, InvalidQuantity> {
        if value >= 1 {
            Ok(Quantity(value))
        } else {
            Err(InvalidQuantity(value))
        }
    }

    /// The number of units.
    #[must_use]
    pub fn get(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for Quantity {
    type Error = InvalidQuantity;

    fn try_from(value: i64) -> Result<Quantity, InvalidQuantity> {
        Quantity::new(value)
    }
}

impl From<Quantity> for i64 {
    fn from(quantity: Quantity) -> i64 {
        quantity.0
    }
}

impl<'de> serde::Deserialize<'de> for Quantity {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Quantity, D::Error> {
        let value = i64::deserialize(deserializer)?;
        Quantity::new(value).map_err(|_| {
            serde::de::Error::invalid_value(
                serde::de::Unexpected::Signed(value),
                &"an integer of at least 1",
            )
        })
    }
}

impl schemars::JsonSchema for Quantity {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Quantity".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "type": "integer",
            "format": "int64",
            "minimum": 1
        })
    }
}

/// A quantity below 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a quantity must be at least 1, got {0}")]
pub struct InvalidQuantity(pub i64);
