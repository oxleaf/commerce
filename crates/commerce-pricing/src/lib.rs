//! The pure calculations of Oxleaf Commerce: price resolution and exchange-rate
//! selection, later tax and discounts.
//!
//! Nothing in this crate does IO. Every input, including the moment a calculation is
//! made for, is passed in, so the same input always gives the same output. Slice C-02
//! fills it (`docs/commerce/slices.md` in the workbench).
