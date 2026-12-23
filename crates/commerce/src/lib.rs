//! Oxleaf Commerce: the extension that plugs commerce into Oxleaf.
//!
//! A site installs it with two lines: [`Commerce`] in Oxleaf's `configure`, and
//! [`CommerceServiceProvider`] after Oxleaf's provider, whose closure configures the purchasable
//! content types, the [`Market`]s with the countries they deliver to, and the tax categories.
//! Money lives in [`oxleaf_money`], the pure price, tax and shipping calculations in
//! [`oxleaf_commerce_pricing`].

#![allow(
    clippy::result_large_err,
    reason = "the operations return oxleaf::Error, the error the dispatcher returns"
)]

mod access;
mod actions;
mod admin;
pub mod capabilities;
mod cart;
mod catalog;
mod config;
mod console;
mod customers;
pub mod events;
mod extension;
pub mod fx;
mod http;
mod listeners;
mod markets;
mod messages;
mod migration;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        unused_imports,
        reason = "the operations read and write them"
    )
)]
mod models;
mod ops;
pub mod order_mail;
mod orders;
pub mod payments;
mod prices;
mod provider;
mod rates;
mod reads;
mod routes;
mod shipping;
pub mod storefront;
mod tax;
#[cfg(test)]
mod tests;

pub use admin::{CommerceAdmin, ProductTypes};
pub use config::CommerceConfig;
pub use extension::Commerce;
pub use markets::{CommerceBuilder, Market};
pub use oxleaf_commerce_pricing as pricing;
pub use oxleaf_money as money;
pub use provider::CommerceServiceProvider;
