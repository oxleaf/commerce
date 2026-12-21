//! Storefront payment fixtures. Every request stays inside Laravel's HTTP fake.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use laravel::http::{Method, client};
use oxleaf::action::ContentEvent as _;
use oxleaf::testing::{TestApp, TestResponse};
use serde_json::{Value, json};

use super::ac_cart::host;
use super::ac_orders::{EN, NL, add, input, ok, order, place_on, set_stock, shop_with_payments};
use super::fixture;

pub(super) struct Guest {
    pub(super) cookie: String,
    pub(super) link: String,
    pub(super) order: Value,
}

pub(super) fn paid_events(app: &TestApp) -> usize {
    app.events()
        .iter()
        .filter(|e| e.name() == "OrderPaid")
        .count()
}

pub(super) async fn current(app: &TestApp, guest: &Guest) -> Value {
    order(app, guest.order["number"].as_str().unwrap()).await
}

pub(super) async fn detail(app: &TestApp, attempt: &str) -> Value {
    app.as_user("ada")
        .read_json("commerce_payment_get", json!({"payment":attempt}))
        .await
        .expect("payment detail")
}

pub(super) async fn guest(app: &TestApp, site: &str) -> Guest {
    guest_with(app, site, input()).await
}

pub(super) async fn guest_with(app: &TestApp, site: &str, details: Value) -> Guest {
    let cookie = add(app, site, 1).await;
    let result = Box::pin(place_on(app, site, &cookie, details)).await;
    Guest {
        cookie,
        link: result["link"].as_str().unwrap().to_owned(),
        order: order(app, result["number"].as_str().unwrap()).await,
    }
}

pub(super) async fn shop() -> (TestApp, MollieFake) {
    let app = Box::pin(shop_with_payments(|c| {
        c.payment_gateways(EN, &["mollie"])
            .payment_gateways(NL, &["mollie"]);
    }))
    .await;
    let mollie = fake(&app).await;
    set_stock(&app, json!(3)).await;
    (app, mollie)
}

pub(super) async fn stock(app: &TestApp) -> i64 {
    let id = fixture::variant_id(app, "HO-RED").await;
    app.as_user("ada")
        .read_json("commerce_variant_get", json!({"variant":id}))
        .await
        .expect("variant")["stock"]
        .as_i64()
        .unwrap()
}

pub(super) async fn start(app: &TestApp, link: &str, body: Value) -> TestResponse {
    let tail = link.split_once("/commerce/").unwrap().1;
    let site = tail.split_once('/').unwrap().0;
    app.request("POST", &format!("/commerce/{tail}"))
        .host(&host(app, site))
        .header("accept", "application/json")
        .header("sec-fetch-site", "same-origin")
        .json(body)
        .send()
        .await
}

pub(super) async fn webhook(app: &TestApp, attempt: &str, id: &str) -> TestResponse {
    app.request(
        "POST",
        &format!("/commerce/payments/mollie/webhook/{attempt}"),
    )
    .host(&host(app, EN))
    .body(
        "application/x-www-form-urlencoded",
        format!("id={id}").into_bytes(),
    )
    .send()
    .await
}

pub(super) async fn opened(app: &TestApp) -> Guest {
    let guest = guest(app, EN).await;
    assert_eq!(
        ok(&start(app, &guest.link, json!({})).await)["status"],
        "open"
    );
    guest
}

pub(super) async fn paid(app: &TestApp, mollie: &MollieFake) -> Guest {
    let mut guest = opened(app).await;
    mollie.status(&mollie.id(), "paid");
    let result = webhook(app, &mollie.attempt(), &mollie.id()).await;
    assert_eq!(result.status, 200, "{}", result.text());
    guest.order = current(app, &guest).await;
    assert_eq!(guest.order["status"], "paid");
    guest
}

pub(super) async fn sync(app: &TestApp) {
    let result = app
        .assert_writes_in_actions::<crate::Commerce, _>(app.command(&["commerce:payments-sync"]))
        .await;
    assert_eq!(result.exit_code, 0, "{result:?}");
}

pub(super) struct MollieFake {
    pub(super) http: client::HttpFake,
    state: Arc<Mutex<Provider>>,
}

#[derive(Default)]
struct Provider {
    payments: BTreeMap<String, Value>,
    fail_create: bool,
    fail_get: Option<Value>,
    fail_refund: bool,
    refund_status: Option<String>,
    refunds: usize,
    cancel_status: Option<String>,
}

impl MollieFake {
    pub(super) fn creates(&self) -> Vec<client::Request> {
        self.http
            .sent()
            .into_iter()
            .filter(|r| {
                r.method() == Method::POST && r.url() == "https://api.mollie.com/v2/payments"
            })
            .collect()
    }

    pub(super) fn id(&self) -> String {
        let provider = self.state.lock().unwrap();
        provider.payments.keys().next_back().unwrap().clone()
    }

    pub(super) fn attempt(&self) -> String {
        let provider = self.state.lock().unwrap();
        let latest = provider.payments.values().next_back().unwrap();
        latest["metadata"]["attempt"].as_str().unwrap().to_owned()
    }

    pub(super) fn update(&self, id: &str, edit: impl FnOnce(&mut Value)) {
        let mut provider = self.state.lock().unwrap();
        edit(provider.payments.get_mut(id).expect("a hosted payment"));
    }

    pub(super) fn status(&self, id: &str, status: &str) {
        self.update(id, |p| {
            p["status"] = json!(status);
            p["isCancelable"] = json!(status == "open");
        });
    }

    pub(super) fn fail_create(&self) {
        self.state.lock().unwrap().fail_create = true;
    }

    pub(super) fn fail_get(&self, body: Value) {
        self.state.lock().unwrap().fail_get = Some(body);
    }

    pub(super) fn refund_status(&self, status: &str) {
        self.state.lock().unwrap().refund_status = Some(status.to_owned());
    }

    pub(super) fn fail_refund(&self) {
        self.state.lock().unwrap().fail_refund = true;
    }

    pub(super) fn cancel_status(&self, status: &str) {
        self.state.lock().unwrap().cancel_status = Some(status.to_owned());
    }
}

pub(super) async fn fake(app: &TestApp) -> MollieFake {
    let state = Arc::new(Mutex::new(Provider::default()));
    let records = Arc::clone(&state);
    let http = app
        .scope(async || {
            client::fake()
                .with(
                    "https://api.mollie.com/v2/*",
                    move |request: &client::Request| {
                        assert!(
                            !laravel::db::in_transaction().unwrap(),
                            "provider request inside a transaction"
                        );
                        records.lock().unwrap().respond(request)
                    },
                )
                .prevent_stray_requests()
        })
        .await;
    MollieFake { http, state }
}

impl Provider {
    fn respond(&mut self, request: &client::Request) -> client::FakeHandler {
        let path = request
            .url()
            .split('?')
            .next()
            .unwrap()
            .strip_prefix("https://api.mollie.com/v2/")
            .unwrap();
        if path == "methods" {
            assert_eq!(request.method(), Method::GET);
            return json!({"count":1,"_embedded":{"methods":[{"id":"ideal"}]}}).into();
        }
        if path == "payments" {
            assert_eq!(request.method(), Method::POST);
            return self.create(request);
        }
        let path = path
            .strip_prefix("payments/")
            .expect("Mollie payment endpoint");
        let id = path.split('/').next().unwrap();
        let Some(payment) = self.payments.get_mut(id) else {
            return 404.into();
        };
        match *request.method() {
            Method::GET => {
                if let Some(body) = self.fail_get.take() {
                    return client::response().status(503).json(body).into();
                }
                payment.clone().into()
            }
            Method::DELETE => {
                payment["status"] =
                    json!(self.cancel_status.take().as_deref().unwrap_or("canceled"));
                payment["isCancelable"] = json!(false);
                payment.clone().into()
            }
            Method::POST => {
                assert_eq!(path, format!("{id}/refunds"));
                self.refund(id, request)
            }
            _ => panic!("unexpected payment request"),
        }
    }

    fn create(&mut self, request: &client::Request) -> client::FakeHandler {
        let body = request.data();
        let key = request.header("idempotency-key").expect("protected create");
        if let Some(existing) = self
            .payments
            .values()
            .find(|p| p["metadata"]["attempt"] == key)
        {
            return existing.clone().into();
        }
        let id = format!("tr_{:010}", self.payments.len() + 1);
        let payment = json!({
            "resource":"payment","id":id,"mode":"test","status":"open","isCancelable":true,
            "amount":body["amount"],"metadata":body["metadata"],
            "amountRemaining":body["amount"],
            "amountChargedBack":{"currency":body["amount"]["currency"],"value":"0.00"},
            "_embedded":{"refunds":[]},
            "_links":{"checkout":{"href":format!("https://www.mollie.com/checkout/{id}")}}
        });
        self.payments.insert(id, payment.clone());
        if std::mem::take(&mut self.fail_create) {
            return client::failed_connection();
        }
        client::response().status(201).json(payment).into()
    }

    fn refund(&mut self, id: &str, request: &client::Request) -> client::FakeHandler {
        self.refunds += 1;
        let payment = self.payments.get_mut(id).unwrap();
        let body = request.data();
        let refund = json!({
            "resource":"refund","id":format!("re_{:010}",self.refunds),"paymentId":payment["id"],
            "amount":body["amount"],"metadata":body["metadata"],
            "status":self.refund_status.as_deref().unwrap_or("queued")
        });
        payment["_embedded"]["refunds"]
            .as_array_mut()
            .unwrap()
            .push(refund.clone());
        if std::mem::take(&mut self.fail_refund) {
            return client::failed_connection();
        }
        client::response().status(201).json(refund).into()
    }
}
