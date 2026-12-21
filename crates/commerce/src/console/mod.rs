//! Commerce's own console commands, for work that is not one action. `app.discover` in
//! [`crate::CommerceServiceProvider`] registers every `#[command]` of this module.

mod carts_prune;
mod exchange_rates_import;
mod markets_prune;
mod order_mails;
mod payments_sync;
mod variants_sync;
