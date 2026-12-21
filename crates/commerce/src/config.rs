//! Commerce's environment settings.

use std::fmt;

use laravel::config::Section;

/// Commerce's settings from `COMMERCE_` environment variables. What shapes the shop is
/// configured in code through [`crate::CommerceBuilder`].
#[derive(Clone, Section)]
pub struct CommerceConfig {
    /// The installation's server credential for sites that enable Mollie.
    #[env("COMMERCE_MOLLIE_KEY")]
    pub mollie_key: Option<String>,
}

impl fmt::Debug for CommerceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CommerceConfig")
            .field(
                "mollie_key",
                &self.mollie_key.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}
