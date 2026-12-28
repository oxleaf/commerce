//! Order administration and native product tabs. Oxleaf builds the descriptions before
//! the site's Commerce service provider boots, so both use the same type list.

use std::marker::PhantomData;

use oxleaf::action::{ActionCx, ErrorData, ExtensionBuilder, Outcome};
use oxleaf::schema::{ContentType, Label};
use oxleaf::{Error, Extension};

use crate::{Commerce, CommerceBuilder, CommerceServiceProvider};

// The admin projections are private to the editor. The existing reads remain
// the interface for the CLI and MCP.
macro_rules! read {
    ($input:ident -> $output:ty, $wire:expr, $view:expr) => {
        impl oxleaf::action::Read for $input {
            type Output = $output;
            const META: oxleaf::action::ReadMeta = oxleaf::action::ReadMeta {
                name: $wire,
                struct_name: stringify!($input),
                title: "Read Commerce admin data",
                description: "Load Commerce data for the Oxleaf admin.",
                needs: &[oxleaf::action::Permission::Capability(
                    oxleaf::auth::Capability::Extension($view),
                )],
                user_only: true,
                cli: false,
                mcp: false,
            };

            async fn run(
                self,
                cx: &oxleaf::action::ReadCx<'_>,
            ) -> Result<Self::Output, oxleaf::Error> {
                $input::run(self, cx).await
            }
        }
    };
}

// The CMS list fields carry row keys and decimal text. Translate the form
// into the existing operation while preserving one transaction and one event.
macro_rules! catalog_action {
    ($input:ident($operation:ident) -> $output:ty, $wire:expr) => {
        #[derive(serde::Deserialize, schemars::JsonSchema)]
        #[serde(transparent)]
        pub(super) struct $input($operation);

        catalog_action!(@impl $input, $operation, $output, $wire, |form| form.0.clone());
    };
    ($input:ident => $operation:ident -> $output:ty, $wire:expr $(, errors: $map:ident)?) => {
        catalog_action!(@impl $input, $operation, $output, $wire, |form| form.operation()? $(, $map)?);
    };
    (@impl $input:ident, $operation:ident, $output:ty, $wire:expr, |$form:ident| $convert:expr $(, $map:ident)?) => {
        impl oxleaf::action::Action for $input {
            type Output = $output;
            const META: oxleaf::action::ActionMeta = oxleaf::action::ActionMeta {
                name: stringify!($input),
                wire_name: $wire,
                user_only: true,
                cli: false,
                mcp: false,
                ..<$operation as oxleaf::action::Action>::META
            };

            async fn authorize(&self, cx: &mut oxleaf::action::ActionCx<'_>) -> Result<(), oxleaf::Error> {
                crate::access::require(&*cx, crate::capabilities::CATALOG_MANAGE).await
            }

            async fn validate(&self, cx: &mut oxleaf::action::ActionCx<'_>) -> Result<(), oxleaf::Error> {
                let settings = crate::reads::settings().await?;
                let $form = self;
                let operation = $convert;
                crate::catalog::lock::lock_product(&operation, cx).await?;
                let result = operation.validate(&crate::actions::op_cx(cx, &settings, Self::META.name))
                    .await $(.map_err(|error| self.$map(error)))?;
                crate::admin::with_writer(cx, result).await
            }

            async fn execute(self, cx: &mut oxleaf::action::ActionCx<'_>) -> Result<oxleaf::action::Outcome<Self::Output>, oxleaf::Error> {
                let settings = crate::reads::settings().await?;
                let $form = &self;
                let operation = $convert;
                let result = operation.execute(&crate::actions::op_cx(cx, &settings, Self::META.name))
                    .await $(.map_err(|error| self.$map(error)))?;
                crate::admin::with_writer(cx, result).await.map(crate::admin::form_output)
            }
        }
    };
}

mod amount;
mod options;
mod orders;
mod prices;
mod variants;

/// Only look up the last writer on conflict, in the same transaction as the edit.
async fn with_writer<T>(cx: &mut ActionCx<'_>, result: Result<T, Error>) -> Result<T, Error> {
    let Err(mut error) = result else {
        return result;
    };
    if let ErrorData::StaleVersion { actor, .. } = &mut error.data
        && (actor.token.is_some() || actor.user.is_some())
    {
        let id = actor
            .token
            .map(|token| token.as_uuid())
            .or_else(|| actor.user.map(|user| user.as_uuid()));
        *actor = oxleaf::audit::actor_ref(cx.tx(), actor.kind.as_str(), id).await?;
    }
    Err(error)
}

/// Adapt only the response. The domain operation owns the audit entry and events.
fn form_output<T, U: From<T>>(result: Outcome<T>) -> Outcome<U> {
    Outcome {
        output: result.output.into(),
        changed: result.changed,
        audit: result.audit,
        audit_entry: result.audit_entry,
        events: result.events,
    }
}

/// The content types that get Commerce tabs and can be sold.
///
/// A single content type already implements this trait. For several, implement
/// it on a marker type with a slice of the content types' `HANDLE` constants.
pub trait ProductTypes: 'static {
    /// Handles of the site's registered purchasable types.
    const HANDLES: &'static [&'static str];
}

impl<T: ContentType> ProductTypes for T {
    const HANDLES: &'static [&'static str] = &[T::HANDLE];
}

/// Commerce with order management and the Variants, Options and Prices tabs on products.
///
/// Register this extension in place of [`Commerce`] and use its [`Self::provider`]
/// to mark the same types as purchasable.
pub struct CommerceAdmin<T>(PhantomData<T>);

impl<T: ProductTypes> CommerceAdmin<T> {
    /// The site's provider with the editor's product types already configured.
    #[must_use]
    pub fn provider(configure: impl FnOnce(&mut CommerceBuilder)) -> CommerceServiceProvider {
        CommerceServiceProvider::new(|builder| {
            builder.product_types(T::HANDLES);
            configure(builder);
        })
    }
}

impl<T: ProductTypes> Extension for CommerceAdmin<T> {
    const NAMESPACE: &'static str = Commerce::NAMESPACE;
    const VERSION: &'static str = Commerce::VERSION;

    fn label() -> Label {
        Commerce::label()
    }

    fn register(ext: &mut ExtensionBuilder) {
        Commerce::register(ext);
        variants::register(ext, T::HANDLES);
        options::register(ext, T::HANDLES);
        prices::register(ext, T::HANDLES);
        orders::register(ext);
    }
}
