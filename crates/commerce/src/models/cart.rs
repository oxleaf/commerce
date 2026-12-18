//! A market cart. Its separate cookie is never persisted in the clear.

use laravel::model::model;
use laravel::str::Uuid;
use laravel::time::Timestamp;

#[model(table = "commerce_carts")]
pub(crate) struct Cart {
    pub(crate) id: Uuid,
    pub(crate) token_digest: String,
    pub(crate) market: String,
    pub(crate) site: String,
    pub(crate) currency: String,
    pub(crate) country: Option<String>,
    pub(crate) region: Option<String>,
    pub(crate) shipping_method: Option<String>,
    pub(crate) version: i64,
    pub(crate) updated_by_kind: String,
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
    /// Only a visitor change can renew the browser cookie and the cart's matching lifetime.
    pub(crate) visitor_changed_at: Timestamp,
}
