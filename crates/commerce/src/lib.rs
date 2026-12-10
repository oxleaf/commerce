//! Oxleaf Commerce: the extension that plugs commerce into Oxleaf.
//!
//! A site installs it with two lines: [`Commerce`] in Oxleaf's `configure`, and
//! [`CommerceServiceProvider`] after Oxleaf's provider, whose closure configures the purchasable
//! content types and the [`Market`]s. Money lives in [`oxleaf_money`], the pure price calculations
//! in [`oxleaf_commerce_pricing`].

#![allow(
    clippy::result_large_err,
    reason = "the operations return oxleaf::Error, the error the dispatcher returns (spec 2.1)"
)]

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "C-05's actions and reads delegate to the operations"
    )
)]
mod catalog;
mod config;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "C-05's actions and reads delegate to the operations"
    )
)]
mod customers;
mod extension;
pub mod fx;
mod markets;
mod messages;
mod migration;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        unused_imports,
        reason = "the operations of C-03 read and write them"
    )
)]
mod models;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "the scheduled rate import runs through it; C-05's actions delegate to the rest"
    )
)]
mod ops;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "C-05's actions and reads delegate to the operations"
    )
)]
mod prices;
mod provider;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "only the scheduled import is live; C-05's actions and reads delegate to the rest"
    )
)]
mod rates;
#[cfg(test)]
mod tests;

pub use config::CommerceConfig;
pub use extension::Commerce;
pub use markets::{CommerceBuilder, Market};
pub use oxleaf_commerce_pricing as pricing;
pub use oxleaf_money as money;
pub use provider::CommerceServiceProvider;
