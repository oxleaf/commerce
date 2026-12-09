//! Commerce's environment settings.

use laravel::config::Section;

/// Commerce's settings from `COMMERCE_` environment variables: what differs per environment, such
/// as API keys and endpoint URLs. What shapes the shop is configured in code instead, through
/// [`crate::CommerceBuilder`].
///
/// It has no fields yet. `CommerceServiceProvider` loads it, and every later field, from the
/// environment; a handler reads it as `Section<CommerceConfig>`, other code with
/// `laravel::config().section::<CommerceConfig>()`.
#[derive(Clone, Debug, Section)]
pub struct CommerceConfig {}
