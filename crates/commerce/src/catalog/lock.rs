//! Serialize catalogue changes for one product in the action's transaction.

use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf::action::ActionCx;
use oxleaf::id::LeafId;
use oxleaf::storage::StorageError;
use oxleaf_commerce_pricing::VariantId;

use super::options::{CreateOption, DeleteOption, UpdateOption};
use super::variants::{
    ArchiveVariant, CreateVariant, ReorderVariants, UnarchiveVariant, UpdateVariant,
};
use super::{find_option, find_variant, leaf_id};

pub(crate) enum ProductRef {
    Leaf(LeafId),
    Option(Uuid),
    Variant(VariantId),
}

pub(crate) trait ProductWrite {
    fn product(&self) -> ProductRef;
}

macro_rules! product_of {
    ($reference:ident, $field:ident, $($action:ty),+ $(,)?) => {
        $(
            impl ProductWrite for $action {
                fn product(&self) -> ProductRef {
                    ProductRef::$reference(self.$field)
                }
            }
        )+
    };
}

product_of!(Leaf, leaf, CreateOption, CreateVariant, ReorderVariants);
product_of!(Option, option, UpdateOption, DeleteOption);
product_of!(
    Variant,
    variant,
    UpdateVariant,
    ArchiveVariant,
    UnarchiveVariant
);

/// Take the product's lock before validating an authorized catalogue write.
/// The lock is held through the commit so the next action checks the rows
/// written by this one, even for a product with no variants yet.
pub(crate) async fn lock_product(
    action: &impl ProductWrite,
    cx: &mut ActionCx<'_>,
) -> Result<(), Error> {
    let leaf = match action.product() {
        ProductRef::Leaf(leaf) => leaf,
        ProductRef::Option(option) => leaf_id(find_option(option).await?.option.leaf_id)?,
        ProductRef::Variant(variant) => leaf_id(find_variant(variant.0).await?.leaf_id)?,
    };
    match cx.tx().lock_drafts(leaf).await {
        // Catalogue rows can outlive a purged product. The domain action
        // decides which operations are allowed when the leaf is gone.
        Ok(()) | Err(StorageError::NotFound { .. }) => Ok(()),
        Err(error) => Err(error.into()),
    }
}
