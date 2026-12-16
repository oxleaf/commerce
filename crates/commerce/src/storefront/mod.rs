//! Prices on a site's pages, for a visitor who is not signed in: [`ProductData`], the page data of
//! a purchasable leaf, and [`offers`], what an overview shows of some leaves.
//!
//! Both read the leaves' `active` variants, whether each is sellable on the request's site, and
//! its price of one unit in every currency of the site's market at the app's now, from the
//! `default` price lists. What they return depends on the site and the leaves only, never on the
//! visitor, so a page can be shared between visitors; and it names no price list, rate, margin or
//! reason. A price that cannot be given is `null`.

mod offers;
mod page;
mod quote;

pub use offers::{Offer, offers};
pub use page::ProductData;
pub use quote::ShopPrice;
