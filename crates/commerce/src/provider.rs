//! [`CommerceServiceProvider`], which registers commerce's parts with the application.

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;
use oxleaf::schema::SchemaDescription;
use oxleaf::site::{Site, SiteRegistry};

use crate::markets::{self, CommerceBuilder, CommerceSettings};

/// Leave enough of the provider's one-hour replay window to recover a crashed runner.
/// The database still serializes claims if an unusually slow batch overlaps the next one.
pub(crate) const PAYMENT_SYNC_LEASE: std::time::Duration = std::time::Duration::from_mins(10);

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
/// a site runs with its own in filename order, its console commands, the daily task
/// `commerce:exchange-rates-import` at the configured time, run by one server of a site that runs
/// the scheduler on several, and the configuration of `configure`. Booting checks that
/// configuration against the content types and sites Oxleaf registered, and fails with
/// `oxleaf-commerce: <problem>` at the first problem.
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
        app.discover(env!("CARGO_CRATE_NAME"));
        crate::routes::register(app);
        app.schedule()
            .command("commerce:carts-prune")
            .daily()
            .on_one_runner();
        app.schedule()
            .command("commerce:payments-sync")
            .every_minute()
            .on_one_runner()
            .without_overlapping_for(PAYMENT_SYNC_LEASE);
        app.schedule()
            .command("commerce:order-mails-send")
            .every_minute()
            .on_one_runner();
        // A time the boot check refuses schedules nothing, so the boot fails with commerce's
        // problem rather than with the scheduler's, which checks its tasks before any boot.
        if let Some(time) = markets::scheduled_rate_import(&self.builder) {
            app.schedule()
                .command("commerce:exchange-rates-import")
                .daily_at(time)
                .on_one_runner();
        }

        let builder = self.builder.clone();
        app.singleton(move |app| {
            let builder = builder.clone();
            async move { settings(&builder, &app).await }
        });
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

    let mut settings = markets::check(builder, &content_types, &sites)
        .map_err(|problem| laravel::Error::msg(problem.to_string()))?;
    settings.register_mollie(
        app.config()
            .section::<crate::CommerceConfig>()
            .mollie_key
            .as_deref(),
    );
    Ok(settings)
}
