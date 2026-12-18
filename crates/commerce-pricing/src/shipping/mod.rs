//! Shipping: the methods of a market that price a shipment, and the quote that says what
//! each method costs for a shipment, or why it does not apply.

mod method;
mod quote;

pub use method::{ShippingMethodSnapshot, ShippingMethodStatus, WeightTier};
pub use quote::{
    ShipmentWeight, ShippingOption, ShippingQuoteInput, UnavailableReason, quote_shipping,
};
