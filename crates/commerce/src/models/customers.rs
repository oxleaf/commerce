//! Customer groups and companies (spec catalog.md 6).

use laravel::model::model;
use laravel::str::Uuid;
use laravel::time::Timestamp;

/// A row of `commerce_customer_groups`, such as `dealers`.
#[model(table = "commerce_customer_groups")]
pub(crate) struct CustomerGroup {
    pub(crate) id: Uuid,
    pub(crate) handle: String,
    pub(crate) name: String,
    pub(crate) version: i64,
    /// The kind of actor that last changed the row: `user`, `token`, `system` or `extension`.
    pub(crate) updated_by_kind: String,
    /// The user or token that last changed the row; `None` for the system and an extension.
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}

/// A row of `commerce_companies`: a business customer, in at most one customer group.
#[model(table = "commerce_companies")]
pub(crate) struct Company {
    pub(crate) id: Uuid,
    pub(crate) name: String,
    /// Stored as given; validating it is a later block's.
    pub(crate) vat_number: Option<String>,
    pub(crate) customer_group_id: Option<Uuid>,
    pub(crate) version: i64,
    /// The kind of actor that last changed the row: `user`, `token`, `system` or `extension`.
    pub(crate) updated_by_kind: String,
    /// The user or token that last changed the row; `None` for the system and an extension.
    pub(crate) updated_by_id: Option<Uuid>,
    pub(crate) created_at: Timestamp,
    pub(crate) updated_at: Timestamp,
}
