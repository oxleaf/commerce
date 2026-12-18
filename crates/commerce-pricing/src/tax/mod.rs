//! The tax model and calculation: where tax is due, tax percentages, the rates of tax
//! zones, and the tax of lines and shipping for a destination.

mod calculate;
mod countries;
mod percent;
mod place;
mod result;
mod shipping;
mod table;

pub use calculate::{
    RateRole, STANDARD_CATEGORY, ShippingInput, TaxError, TaxInput, TaxLineInput, calculate_tax,
};
pub use countries::EU_MEMBER_STATES;
pub use percent::{InvalidTaxPercent, TaxPercent};
pub use place::{Buyer, Country, Destination, PlaceError, Region};
pub use result::{ShippingPart, ShippingResult, TaxLine, TaxResult, TaxSummary};
pub use table::{RatePeriod, TaxRate, TaxRates, TaxTable, TaxZone, ZoneRate, periods_overlap};
