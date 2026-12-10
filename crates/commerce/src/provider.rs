//! [`CommerceServiceProvider`], which registers commerce's parts with the application.

use laravel::config::{Config, Env};
use laravel::container::{Container, Inject, Registrar};
use laravel::foundation::ServiceProvider;
use oxleaf::schema::SchemaDescription;
use oxleaf::site::{Site, SiteRegistry};
use oxleaf::storage::Storage;

use crate::markets::{self, CommerceBuilder, CommerceSettings};
use crate::rates::import;

laravel::db::migrations!(fn migrations = "database/migrations");

/// The service provider of Oxleaf Commerce. A site adds it after Oxleaf's provider:
///
/// ```ignore
/// providers.add(oxleaf_commerce::CommerceServiceProvider::new(|c| {
///     c.purchasable::<Product>();
///     c.market(Market::new("eu").sites(&["demo-en"]).currencies(&["EUR"]));
/// }));
/// ```
///
/// It registers commerce's environment settings ([`crate::CommerceConfig`]), its migrations, which
/// a site runs with its own in filename order, the configuration of `configure`, and the daily
/// import of the rate provider's rates, the scheduled task `commerce:exchange-rates-import`. Booting
/// checks that configuration against the content types and sites Oxleaf registered, and fails
/// with `oxleaf-commerce: <problem>` at the first problem.
pub struct CommerceServiceProvider {
    builder: CommerceBuilder,
}

impl CommerceServiceProvider {
    /// The provider of a site that configures commerce with `configure`.
    #[must_use]
    pub fn new(configure: impl FnOnce(&mut CommerceBuilder)) -> Self {
        let mut builder = CommerceBuilder::default();
        configure(&mut builder);
        Self { builder }
    }
}

impl ServiceProvider for CommerceServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());

        let builder = self.builder.clone();
        app.singleton(move |app| {
            let builder = builder.clone();
            async move { settings(&builder, &app).await }
        });

        // Daily at 16:00 UTC, after the ECB publishes at about 16:00 CET (spec 8.2); on one
        // runner when the site's instances share a cache store with locks.
        app.schedule()
            .call(
                |storage: Inject<dyn Storage>, settings: Inject<CommerceSettings>| async move {
                    import::run_scheduled(storage.into(), settings.into()).await
                },
            )
            .name("commerce:exchange-rates-import")
            .daily_at("16:00")
            .on_one_runner();
    }

    /// Fails the boot with the first problem of the configuration, or builds the settings. The
    /// container prefixes an error of a singleton's factory with its own context, so the boot
    /// runs the check itself first; the factory then cannot fail.
    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        settings(&self.builder, app).await?;
        app.resolve::<CommerceSettings>().await?;
        Ok(())
    }
}

/// The checked configuration, from the content types and sites Oxleaf registered.
async fn settings(builder: &CommerceBuilder, app: &Container) -> laravel::Result<CommerceSettings> {
    let schema = app.resolve::<SchemaDescription>().await?;
    let sites = app.resolve::<SiteRegistry>().await?;

    let content_types: Vec<&str> = schema
        .content_types()
        .iter()
        .map(|def| def.handle.as_str())
        .collect();
    let sites: Vec<&str> = sites.sites().map(Site::handle).collect();

    markets::check(builder, &content_types, &sites)
        .map_err(|problem| laravel::Error::msg(problem.to_string()))
}
