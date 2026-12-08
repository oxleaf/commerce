//! Oxleaf Commerce: the extension that plugs commerce into Oxleaf.
//!
//! Empty until slice C-03 adds the configuration, tables and operations
//! (`docs/commerce/slices.md` in the workbench). Money lives in [`oxleaf_money`], the
//! pure price calculations in [`oxleaf_commerce_pricing`].

pub use oxleaf_commerce_pricing as pricing;
pub use oxleaf_money as money;
