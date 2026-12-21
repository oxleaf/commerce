//! Committed deliveries survive lost jobs and failed hand-offs. No mail leaves this process.

use std::io;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use laravel::config::mail::MailerConfig;
use laravel::config::{Config, Env};
use laravel::container::Registrar;
use laravel::event::Event;
use laravel::foundation::ServiceProvider;
use laravel::mail::{Address, Email, SentMessage, Transport};
use laravel::queue::{self, Job};
use laravel::str::Uuid;
use laravel::testing::RunsJobs;
use oxleaf::action::{ContentEvent, Principal};
use oxleaf::id::UserId;
use oxleaf::testing::TestApp;
use serde_json::{Value, json};
use tracing::instrument::WithSubscriber;

use super::ac_cart::{managed, rows};
use super::ac_orders::{EN, add, audit, boot_shop, input, set_stock, shop_builder};
use super::mail::{deliveries, fail_payment, shop};
use super::payment::{current, detail, fake, guest, opened, start, stock, sync, webhook};
use super::payment_lifecycle::reach_stock_limit;
use crate::Commerce;
use crate::events::OrderMailUpdated;
use crate::models::{OrderMail, OrderStatus};
use crate::order_mail::delivery::SendOrderMail;
use crate::order_mail::{MailKind, templates};
use crate::payments;

mod queue_tables {
    laravel::queue::tables!();
}

pub(super) async fn recover(app: &TestApp) {
    let output = app
        .assert_writes_in_actions::<Commerce, _>(app.command(&["commerce:order-mails-send"]))
        .await;
    assert_eq!(output.exit_code, 0, "{output:?}");
    assert_private(&format!("{output:?}"));
}

fn assert_private(output: &str) {
    for secret in [
        "guest@example.test",
        "Robin Example",
        "Voorbeeldstraat",
        "order-status?",
        "access=",
        "EUR 24.90",
        "provider diagnostic",
    ] {
        assert!(!output.contains(secret), "exposed {secret}");
    }
}

async fn rollback(app: &TestApp, actor: Principal, action: &str, data: Value) {
    let before = rows(app, "commerce_order_mails").await;
    let queue = app.scope(async || queue::fake()).await;
    let mailbox = app.mailbox();
    let result: laravel::Result<()> = app
        .scope(async || {
            laravel::db::transaction(async |_tx| {
                Box::pin(app.as_principal(actor).dispatch_json(action, data))
                    .await
                    .expect("transition inside the outer transaction");
                assert_eq!(
                    laravel::db::table("commerce_order_mails").count().await?,
                    before + 1
                );
                queue.assert_not_pushed::<SendOrderMail>();
                Err(laravel::Error::msg("roll back the outer transaction"))
            })
            .await
        })
        .await;
    assert!(result.is_err());
    assert_eq!(rows(app, "commerce_order_mails").await, before);
    recover(app).await;
    queue.assert_not_pushed::<SendOrderMail>();
    assert_eq!(app.mailbox(), mailbox);
}

#[laravel::test]
async fn ac_mail_16_only_commit_can_release_the_overview_or_the_receipt() {
    let (app, mollie) = shop().await;
    add(&app, EN, 1).await;
    let cart = managed(&app).await;
    let checked = app
        .as_user("ada")
        .read_json(
            "commerce_checkout_review",
            json!({"site":EN,"cart":cart["id"],"checkout":input()}),
        )
        .await
        .expect("review");
    rollback(
        &app,
        Principal::admin(UserId::from_uuid(app.id("user.ada")).unwrap()),
        "commerce_order_place",
        json!({"site":EN,"cart":cart["id"],"confirmation":checked["confirmation"]}),
    )
    .await;
    assert_eq!(managed(&app).await, cart);
    assert_eq!(app.mailbox().len(), 0);

    let buyer = opened(&app).await;
    let (attempt, id) = (mollie.attempt(), mollie.id());
    reach_stock_limit(&app, &mollie).await;
    let before = app.mailbox().len();
    mollie.status(&id, "paid");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    assert_eq!(
        detail(&app, &attempt).await["attention"],
        "stock_out_of_range"
    );
    assert_eq!(deliveries(&app, &buyer).await.len(), 1);
    assert_eq!(app.mailbox().len(), before);

    set_stock(&app, json!(3)).await;
    rollback(
        &app,
        Principal::extension::<Commerce>(),
        "commerce_order_payment_confirm",
        json!({"order":buyer.order["id"]}),
    )
    .await;
    assert_eq!(stock(&app).await, 3);
    assert_eq!(current(&app, &buyer).await["status"], "awaiting_payment");
    app.clock().advance(Duration::from_mins(5));
    sync(&app).await;
    sync(&app).await;
    assert_eq!(stock(&app).await, 2);
    assert_eq!(current(&app, &buyer).await["status"], "paid");
    assert_eq!(app.mailbox().len(), before + 1);
    assert!(
        app.mailbox()[before]
            .text
            .contains(buyer.order["number"].as_str().unwrap())
    );
    assert_eq!(
        deliveries(&app, &buyer)
            .await
            .iter()
            .filter(|row| row["kind"] == "placed" && row["status"] == "sent")
            .count(),
        1
    );
}

#[laravel::test]
async fn ac_mail_17_identifier_only_jobs_share_one_claim_and_recover_a_lost_dispatch() {
    let (app, fake) = shop().await;
    let queue = app.scope(async || queue::fake()).await;
    let first = guest(&app, EN).await;
    let lost = guest(&app, EN).await;
    queue.assert_pushed_times::<SendOrderMail>(0);
    fail_payment(&app, &fake, &first).await;
    fail_payment(&app, &fake, &lost).await;
    queue.assert_pushed_times::<SendOrderMail>(2);
    let jobs = queue.pushed::<SendOrderMail>();
    // Destructure the complete job. A recipient, customer, message or link cannot fit here.
    let SendOrderMail { delivery } = *jobs[0];
    assert_eq!(deliveries(&app, &first).await[0]["id"], json!(delivery));
    assert_ne!(jobs[1].delivery, delivery);
    drop(queue);
    assert_eq!(app.mailbox().len(), 0);
    let worker = async || app.app().job(SendOrderMail { delivery }).await;
    let (a, b) = laravel::task::join!(worker(), worker());
    a.assert_succeeded();
    b.assert_succeeded();
    assert_eq!(app.mailbox().len(), 1);
    assert_eq!(deliveries(&app, &first).await[0]["attempts"], 1);

    recover(&app).await;
    recover(&app).await;
    worker().await.assert_succeeded();
    assert_eq!(app.mailbox().len(), 2);
    let history = deliveries(&app, &lost).await;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["status"], "sent");
    assert_eq!(history[0]["attempts"], 1);
    let events: Vec<_> = app.events().iter().map(ContentEvent::to_json).collect();
    let diagnostics = json!([audit(&app).await, events, history]).to_string();
    assert_private(&diagnostics);
    for email in app.mailbox() {
        assert!(!diagnostics.contains(&email.subject));
        assert!(!diagnostics.contains(&email.links[0]));
    }
}

#[laravel::test]
async fn the_database_queue_stores_just_one_delivery_id_across_recovery_runs() {
    let builder = shop_builder("test_checkout", |c| {
        c.payment_gateways(EN, &["mollie"]);
    })
    .env("QUEUE_CONNECTION", "database");
    let app = Box::pin(boot_shop(builder)).await;
    let mollie = fake(&app).await;
    app.scope(async || laravel::db::transaction(async |tx| queue_tables::migrate(tx).await).await)
        .await
        .expect("test application's queue tables");
    let buyer = guest(&app, EN).await;
    let history = deliveries(&app, &buyer).await;
    assert_eq!(history[0]["status"], "pending");
    recover(&app).await;
    assert_eq!(rows(&app, "jobs").await, 0);
    fail_payment(&app, &mollie, &buyer).await;
    recover(&app).await;
    recover(&app).await;
    let jobs: Vec<String> = app
        .scope(async || laravel::db::table("jobs").pluck("payload").await)
        .await
        .expect("queued payloads");
    assert_eq!(jobs.len(), 1);
    assert_private(&jobs[0]);
    let payload: Value = serde_json::from_str(&jobs[0]).expect("job payload");
    assert_eq!(payload["data"], json!({"delivery":history[0]["id"]}));
    assert_eq!(app.mailbox().len(), 0);
}

#[laravel::test]
async fn settlement_during_an_interrupted_overview_recovers_one_paid_message() {
    let (app, mollie) = shop().await;
    let queue = app.scope(async || queue::fake()).await;
    let buyer = guest(&app, EN).await;
    fail_payment(&app, &mollie, &buyer).await;
    let id = deliveries(&app, &buyer).await[0]["id"].clone();
    drop(queue);
    let claimed = app
        .as_principal(Principal::extension::<Commerce>())
        .dispatch_json("commerce_order_mail_claim", json!({"delivery":id}))
        .await
        .unwrap();
    assert_eq!(claimed, 1);
    assert_eq!(start(&app, &buyer.link, json!({})).await.status, 200);
    mollie.status(&mollie.id(), "paid");
    assert_eq!(
        webhook(&app, &mollie.attempt(), &mollie.id()).await.status,
        200
    );
    app.clock().advance(Duration::from_secs(89));
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    app.clock().advance(Duration::from_secs(1));
    recover(&app).await;
    recover(&app).await;
    let messages = app.mailbox();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].text.contains("HO-RED"));
    assert!(messages[0].text.contains("Paid"));
    assert!(!messages[0].text.contains("Continue payment"));
}

#[laravel::test]
async fn recovery_waits_for_an_interrupted_worker_and_honours_the_attempt_limit() {
    let (app, fake) = shop().await;
    let queue = app.scope(async || queue::fake()).await;
    let first = guest(&app, EN).await;
    let second = guest(&app, EN).await;
    fail_payment(&app, &fake, &first).await;
    fail_payment(&app, &fake, &second).await;
    drop(queue);
    let first_id = deliveries(&app, &first).await[0]["id"].clone();
    let second_id = deliveries(&app, &second).await[0]["id"].clone();
    let claim = async |id: &Value| {
        app.as_principal(Principal::extension::<Commerce>())
            .dispatch_json("commerce_order_mail_claim", json!({"delivery":id}))
            .await
            .expect("claimed by an interrupted worker")
    };
    assert_eq!(claim(&first_id).await, 1);
    assert_eq!(claim(&second_id).await, 1);
    app.clock().advance(Duration::from_secs(89));
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    app.clock().advance(Duration::from_secs(1));
    assert_eq!(claim(&second_id).await, 2);
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 1);
    assert_eq!(deliveries(&app, &first).await[0]["attempts"], 2);
    app.clock().advance(Duration::from_secs(90));
    assert_eq!(claim(&second_id).await, 3);
    app.clock().advance(Duration::from_secs(90));
    recover(&app).await;
    let exhausted = &deliveries(&app, &second).await[0];
    assert_eq!(exhausted["status"], "failed");
    assert_eq!(exhausted["reason"], "delivery_failed");
    assert_eq!(exhausted["attempts"], 3);
    assert_eq!(app.mailbox().len(), 1);
}

struct RetryAfterClaim;

impl ServiceProvider for RetryAfterClaim {
    fn register(&self, app: &mut Registrar) {
        app.events().listen(async |event: Event<OrderMailUpdated>| {
            let mail = OrderMail::query()
                .filter(OrderMail::id.eq(event.delivery))
                .first()
                .await?
                .expect("claimed overview");
            let order = crate::orders::find(event.order)
                .await
                .map_err(oxleaf::Error::into_http)?;
            // After the claim commits, the buyer starts another payment before rendering.
            if mail.status == "sending" && order.status == OrderStatus::AwaitingPayment {
                payments::dispatch(payments::start::StartPayment {
                    order: order.id,
                    gateway: None,
                    guest: true,
                })
                .await
                .map_err(oxleaf::Error::into_http)?;
            }
            Ok::<(), laravel::Error>(())
        });
    }
}

#[laravel::test]
async fn a_retry_after_claim_defers_the_overview_without_using_a_transport_attempt() {
    let app = with_transport(RetryAfterClaim).await;
    let mollie = fake(&app).await;
    let buyer = guest(&app, EN).await;
    fail_payment(&app, &mollie, &buyer).await;
    assert_eq!(rows(&app, "commerce_payments").await, 2);
    assert_eq!(app.mailbox().len(), 0);
    let overview = &deliveries(&app, &buyer).await[0];
    assert_eq!(overview["status"], "pending");
    assert_eq!(overview["attempts"], 0);
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
    sync(&app).await;
    mollie.status(&mollie.id(), "paid");
    assert_eq!(
        webhook(&app, &mollie.attempt(), &mollie.id()).await.status,
        200
    );
    let sent = app.mailbox();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].text.contains("Paid"));
    assert!(sent[0].text.contains("HO-RED"));
    assert!(!sent[0].text.contains("Continue payment"));
}

#[derive(Clone, Default)]
struct SettleDuringDelivery {
    notification: Arc<Mutex<Option<(Uuid, String)>>>,
    messages: Arc<Mutex<Vec<String>>>,
}

impl ServiceProvider for SettleDuringDelivery {
    fn config(&self, config: &mut Config, _: &Env) {
        config
            .mail
            .add_mailer("overlap", MailerConfig::custom("overlap"));
        config.mail.default = "overlap".to_owned();
    }

    fn register(&self, app: &mut Registrar) {
        let transport = self.clone();
        app.mail().extend("overlap", move |_, _| {
            std::future::ready(Ok(transport.clone()))
        });
    }
}

impl Transport for SettleDuringDelivery {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        assert!(!laravel::db::in_transaction()?);
        self.messages
            .lock()
            .unwrap()
            .push(email.text().unwrap().to_owned());
        let notification = self.notification.lock().unwrap().take();
        if let Some((attempt, id)) = notification {
            payments::sync::notify("mollie", attempt, &id)
                .await
                .map_err(oxleaf::Error::into_http)?;
            // The first hand-off is still in progress.
            assert_eq!(self.messages.lock().unwrap().len(), 1);
        }
        Ok(SentMessage::default())
    }
}

#[laravel::test]
async fn settlement_during_an_unpaid_hand_off_waits_then_releases_one_short_receipt() {
    let transport = SettleDuringDelivery::default();
    let app = with_transport(transport.clone()).await;
    let mollie = fake(&app).await;
    let queue = app.scope(async || queue::fake()).await;
    let buyer = guest(&app, EN).await;
    fail_payment(&app, &mollie, &buyer).await;
    drop(queue);
    mollie.status(&mollie.id(), "paid");
    *transport.notification.lock().unwrap() =
        Some((Uuid::parse_str(&mollie.attempt()).unwrap(), mollie.id()));
    recover(&app).await;
    assert_eq!(current(&app, &buyer).await["status"], "paid");
    assert_eq!(transport.messages.lock().unwrap().len(), 2);
    recover(&app).await;
    let sent = transport.messages.lock().unwrap();
    assert_eq!(sent.len(), 2);
    assert!(sent[0].contains("Continue payment"));
    assert!(sent[1].contains("Payment received for order"));
    assert!(!sent[1].contains("HO-RED"));
}

#[derive(Clone, Default)]
struct Timeouts(Arc<AtomicUsize>);

impl Transport for Timeouts {
    async fn send(&self, email: &Email) -> laravel::Result<SentMessage> {
        assert!(!laravel::db::in_transaction()?);
        assert_eq!(
            laravel::db::table("commerce_order_mails")
                .filter(laravel::db::col("status").eq("sending"))
                .count()
                .await?,
            1
        );
        assert_eq!(email.from().email(), "shop@example.test");
        assert_eq!(email.to()[0].email(), "guest@example.test");
        assert!(email.html().is_some() && email.text().is_some());
        tracing::warn!(target: "order_mail_test.transport", "Simulated transport diagnostic");
        // Only the second hand-off succeeds, so the receipt exhausts its retries.
        if self.0.fetch_add(1, Ordering::SeqCst) == 1 {
            return Ok(SentMessage::default());
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "provider diagnostic guest@example.test",
        )
        .into())
    }
}

impl ServiceProvider for Timeouts {
    fn config(&self, config: &mut Config, _: &Env) {
        config
            .mail
            .add_mailer("timeouts", MailerConfig::custom("timeouts"));
        config.mail.default = "timeouts".to_owned();
        config.mail.from = Address::new("shop@example.test");
    }

    fn register(&self, app: &mut Registrar) {
        let transport = self.clone();
        app.mail().extend("timeouts", move |_, _| {
            let transport = transport.clone();
            async move { Ok(transport) }
        });
    }
}

async fn with_transport(provider: impl ServiceProvider) -> TestApp {
    let builder = shop_builder("test_checkout", |c| {
        c.payment_gateways(EN, &["mollie"]);
    });
    let app = Box::pin(boot_shop(builder.provider(provider))).await;
    set_stock(&app, json!(3)).await;
    app
}

struct SafeFailover;

impl ServiceProvider for SafeFailover {
    fn config(&self, config: &mut Config, _: &Env) {
        config.mail.add_mailer(
            "alternate",
            MailerConfig::failover(["timeouts", "oxleaf-mailbox"]),
        );
        config.mail.default = "alternate".to_owned();
        config.mail.queue = Some("customer-mail".to_owned());
    }
}

#[derive(Clone, Default)]
struct SiteFailover(Arc<AtomicUsize>);

impl ServiceProvider for SiteFailover {
    fn config(&self, config: &mut Config, _: &Env) {
        config
            .mail
            .add_mailer("site", MailerConfig::failover(["oxleaf-mailbox"]));
        config.mail.default = "site".to_owned();
    }

    fn register(&self, app: &mut Registrar) {
        let transport = self.clone();
        app.mail().extend("failover", move |_, definition| {
            assert_eq!(definition.name(), "site");
            std::future::ready(Ok(transport.clone()))
        });
    }
}

impl Transport for SiteFailover {
    fn send(&self, email: &Email) -> impl Future<Output = laravel::Result<SentMessage>> + Send {
        assert_eq!(email.to()[0].email(), "guest@example.test");
        self.0.fetch_add(1, Ordering::SeqCst);
        std::future::ready(Ok(SentMessage::default()))
    }
}

#[laravel::test]
async fn a_sites_failover_driver_receives_the_email_instead_of_its_members() {
    let transport = SiteFailover::default();
    let app = with_transport(transport.clone()).await;
    let mollie = fake(&app).await;
    let buyer = guest(&app, EN).await;
    fail_payment(&app, &mollie, &buyer).await;
    assert_eq!(transport.0.load(Ordering::SeqCst), 1);
    assert_eq!(app.mailbox().len(), 0);
    assert_eq!(deliveries(&app, &buyer).await[0]["status"], "sent");
}

#[derive(Clone, Default)]
struct TraceTargets(Arc<Mutex<Vec<String>>>);

impl tracing::Subscriber for TraceTargets {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.is_event()
            && (metadata.target().starts_with("order_mail_test.")
                || metadata.target() == "laravel::mail")
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::Id, _: &tracing::Id) {}
    fn enter(&self, _: &tracing::Id) {}
    fn exit(&self, _: &tracing::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        self.0
            .lock()
            .unwrap()
            .push(event.metadata().target().to_owned());
    }
}

#[laravel::test]
async fn only_the_mail_transport_is_isolated_from_the_workers_trace_subscriber() {
    let transport = Timeouts::default();
    let builder = shop_builder("test_checkout", |c| {
        c.payment_gateways(EN, &["mollie"])
            .order_mail_view(EN, MailKind::Placed, |data| {
                tracing::warn!(target: "order_mail_test.render", "Rendering");
                templates::render(data, false)
            });
    })
    .provider(transport.clone())
    .provider(SafeFailover);
    let app = Box::pin(boot_shop(builder)).await;
    let mollie = fake(&app).await;
    let queue = app.scope(async || queue::fake()).await;
    let buyer = guest(&app, EN).await;
    fail_payment(&app, &mollie, &buyer).await;
    let delivery = queue.pushed::<SendOrderMail>()[0].delivery;
    drop(queue);
    app.scope(async || {
        laravel::db::listen(|query| {
            if query.sql.to_ascii_lowercase().starts_with("update ")
                && query.sql.contains("commerce_order_mails")
            {
                tracing::warn!(target: "order_mail_test.delivery", "Delivery changed");
            }
        });
    })
    .await;
    let trace = TraceTargets::default();
    app.app()
        .job(SendOrderMail { delivery })
        .into_future()
        .with_subscriber(trace.clone())
        .await
        .assert_succeeded();
    assert_eq!(transport.0.load(Ordering::SeqCst), 1);
    assert_eq!(app.mailbox().len(), 1);
    assert_eq!(deliveries(&app, &buyer).await[0]["status"], "sent");
    assert_eq!(
        *trace.0.lock().unwrap(),
        [
            "order_mail_test.delivery",
            "order_mail_test.render",
            "order_mail_test.delivery"
        ]
    );
}

#[laravel::test]
async fn safe_failover_uses_the_mail_queue_and_stops_at_the_first_success() {
    let transport = Timeouts::default();
    let builder = shop_builder("test_checkout", |c| {
        c.payment_gateways(EN, &["mollie"]);
    })
    .provider(transport.clone())
    .provider(SafeFailover);
    let app = Box::pin(boot_shop(builder)).await;
    let mollie = fake(&app).await;
    let queue = app.scope(async || queue::fake()).await;
    let first = guest(&app, EN).await;
    fail_payment(&app, &mollie, &first).await;
    queue.assert_pushed_where::<SendOrderMail>(|job| job.queue() == "customer-mail");
    drop(queue);
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 1);
    assert_eq!(deliveries(&app, &first).await[0]["status"], "sent");
    let second = guest(&app, EN).await;
    fail_payment(&app, &mollie, &second).await;
    assert_eq!(transport.0.load(Ordering::SeqCst), 2);
    assert_eq!(app.mailbox().len(), 1);
    assert_eq!(deliveries(&app, &second).await[0]["status"], "sent");
}

#[laravel::test]
async fn ac_mail_18_timeouts_retry_outside_the_transaction_and_stop_after_three_attempts() {
    let transport = Timeouts::default();
    let app = with_transport(transport.clone()).await;
    let mollie = fake(&app).await;
    let buyer = guest(&app, EN).await;
    fail_payment(&app, &mollie, &buyer).await;
    assert_eq!(SendOrderMail::options().tries, Some(3));
    assert_eq!(transport.0.load(Ordering::SeqCst), 1);
    let first = &deliveries(&app, &buyer).await[0];
    assert_eq!(first["status"], "pending");
    assert_eq!(first["attempts"], 1);
    recover(&app).await;
    assert_eq!(transport.0.load(Ordering::SeqCst), 1);
    app.clock().advance(Duration::from_mins(1));
    recover(&app).await;
    let retried = &deliveries(&app, &buyer).await[0];
    assert_eq!(retried["status"], "sent");
    assert_eq!(retried["attempts"], 2);
    assert_eq!(current(&app, &buyer).await, buyer.order);
    assert_eq!(stock(&app).await, 3);
    assert_eq!(rows(&app, "commerce_carts").await, 1);

    assert_eq!(start(&app, &buyer.link, json!({})).await.status, 200);
    let (attempt, id) = (mollie.attempt(), mollie.id());
    mollie.status(&id, "paid");
    assert_eq!(webhook(&app, &attempt, &id).await.status, 200);
    let payment = detail(&app, &attempt).await;
    let order = current(&app, &buyer).await;
    assert_eq!(order["status"], "paid");
    assert_eq!(payment["status"], "paid");
    let row = deliveries(&app, &buyer)
        .await
        .into_iter()
        .find(|row| row["kind"] == "paid")
        .unwrap();
    assert_eq!(row["attempts"], 1);
    let delivery = serde_json::from_value(row["id"].clone()).unwrap();
    for attempt in 2..=3 {
        app.clock().advance(Duration::from_mins(1));
        let result = app
            .app()
            .job(SendOrderMail { delivery })
            .attempt(attempt)
            .await;
        result.assert_failed();
        assert_private(&format!("{result:?}"));
    }
    app.clock().advance(Duration::from_hours(1));
    recover(&app).await;
    app.app()
        .job(SendOrderMail { delivery })
        .await
        .assert_succeeded();
    let history = deliveries(&app, &buyer).await;
    let failed = history.iter().find(|row| row["kind"] == "paid").unwrap();
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["attempts"], 3);
    assert_eq!(failed["reason"], "delivery_failed");
    assert!(failed["completed_at"].is_string());
    assert_private(&json!([history, audit(&app).await]).to_string());
    assert_eq!(transport.0.load(Ordering::SeqCst), 5);
    assert_eq!(detail(&app, &attempt).await, payment);
    assert_eq!(current(&app, &buyer).await, order);
    assert_eq!(stock(&app).await, 2);
    assert_eq!(rows(&app, "commerce_carts").await, 0);
}

struct UnsafeMailer(&'static str);

impl ServiceProvider for UnsafeMailer {
    fn config(&self, config: &mut Config, _: &Env) {
        config
            .mail
            .add_mailer("journal", MailerConfig::Log)
            .add_mailer(
                "backup",
                MailerConfig::failover(["oxleaf-mailbox", "journal"]),
            )
            .add_mailer(
                "nested",
                MailerConfig::failover(["oxleaf-mailbox", "backup"]),
            );
        config.mail.default = self.0.to_owned();
    }
}

#[laravel::test]
async fn a_worker_rechecks_the_current_mailer_before_decrypting_a_queued_orders_recipient() {
    let (app, mollie) = shop().await;
    let queue = app.scope(async || queue::fake()).await;
    let buyer = guest(&app, EN).await;
    fail_payment(&app, &mollie, &buyer).await;
    queue.assert_pushed_times::<SendOrderMail>(1);
    drop(queue);
    let worker = Box::pin(
        shop_builder("test_checkout", |c| {
            c.payment_gateways(EN, &["mollie"]);
        })
        .provider(UnsafeMailer("nested"))
        .reuse(&app.store())
        .build(),
    )
    .await;
    worker.clock().set(app.clock().now());
    let mail = worker.scope(async || laravel::mail::fake()).await;
    recover(&worker).await;
    mail.assert_nothing_sent();
    let history = deliveries(&app, &buyer).await;
    assert_eq!(history[0]["status"], "skipped");
    assert_eq!(history[0]["reason"], "log_mailer");
    assert_eq!(history[0]["attempts"], 0);
    recover(&app).await;
    assert_eq!(app.mailbox().len(), 0);
}

#[laravel::test]
async fn ac_mail_19_log_and_failover_are_skipped_until_a_manager_requests_new_mail() {
    for name in ["log", "journal", "backup", "nested"] {
        let app = with_transport(UnsafeMailer(name)).await;
        let _mollie = fake(&app).await;
        let mail = app.scope(async || laravel::mail::fake()).await;
        let buyer = guest(&app, EN).await;
        let history = deliveries(&app, &buyer).await;
        assert_eq!(history.len(), 1);
        assert_eq!(history[0]["status"], "skipped");
        assert_eq!(history[0]["reason"], "log_mailer");
        assert_eq!(history[0]["attempts"], 0);
        assert!(history[0]["completed_at"].is_string());
        mail.assert_nothing_sent();
        assert_private(&json!([history, audit(&app).await]).to_string());

        let safe = Box::pin(
            shop_builder("test_checkout", |c| {
                c.payment_gateways(EN, &["mollie"]);
            })
            .reuse(&app.store())
            .build(),
        )
        .await;
        safe.clock().set(app.clock().now());
        let _safe_payments = fake(&safe).await;
        recover(&safe).await;
        assert_eq!(safe.mailbox().len(), 0);
        safe.as_user("ada")
            .dispatch_json(
                "commerce_order_mail_resend",
                json!({
                    "order":buyer.order["id"],"kind":"placed","request_id":Uuid::new_v4()
                }),
            )
            .await
            .expect("manual resend through a safe transport");
        recover(&safe).await;
        assert_eq!(safe.mailbox().len(), 1);
        assert_eq!(safe.mailbox()[0].to, "guest@example.test");
        let history = deliveries(&safe, &buyer).await;
        assert_eq!(history.len(), 2);
        assert!(
            history
                .iter()
                .any(|row| row["status"] == "sent" && row["manual"] == true)
        );
        assert!(
            history
                .iter()
                .any(|row| row["status"] == "skipped" && row["manual"] == false)
        );
    }
}
