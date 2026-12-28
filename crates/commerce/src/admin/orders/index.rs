use std::collections::BTreeMap;

use laravel::crypt::Encrypter;
use laravel::str::Uuid;
use laravel::time::Timestamp;
use oxleaf::action::{ErrorData, ExtensionBuilder, Read as _, ReadCx};
use oxleaf::admin::resource::{Column, Cond, Filter, LabelSource, Options, Ref, Table, Text, Tone};
use oxleaf::auth::{AccessSummary, AdminLanguage, SessionGet};
use oxleaf::id::UserId;
use oxleaf::query::Page;
use oxleaf::schema::Email;
use oxleaf::{Error, ErrorKind};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::capabilities::ORDERS_VIEW;
use crate::catalog::db_failed;
use crate::models::{Order, OrderStatus};
use crate::ops::{
    errors,
    input::{Paging, WireTime},
};
use crate::orders::reads::OrderList;

const LIST: &str = "commerce_admin_order_list";
const MARKETS: &str = "commerce_admin_order_markets";
const EMAIL: &str = "commerce_admin_order_email";

pub(super) fn register(ext: &mut ExtensionBuilder) {
    ext.read::<Index>().read::<Markets>().read::<EmailPicker>();
}

pub(super) fn table() -> Table {
    Table::read(LIST)
        .search(("Order number", "Bestelnummer"))
        .filter(Filter::select(
            "market",
            ("Market", "Markt"),
            options(MARKETS, vec![]),
        ))
        .filter(Filter::select(
            "status",
            ("Status", "Status"),
            Options::Fixed(
                super::status_tones()
                    .into_iter()
                    .map(|(value, _, text)| (value, text))
                    .collect(),
            ),
        ))
        .filter(Filter::select(
            "vat_review",
            ("VAT review", "Btw-beoordeling"),
            Options::Fixed(vec![(
                "pending",
                ("Pending review", "Te beoordelen").into(),
            )]),
        ))
        .filter(Filter::combobox(
            "email",
            ("Full email address", "Volledig e-mailadres"),
            options(EMAIL, vec![("market", Ref::Data("rows.market"))]),
        ))
        .intro(
            Text::from(("{email_filter}", "{email_filter}"))
                .arg("email_filter", Ref::Data("rows.email_filter")),
        )
        .column(Column::text("number", ("Order", "Bestelling")).link_to_detail())
        .column(Column::datetime("created_at", ("Placed", "Geplaatst")))
        .column(Column::label("site", LabelSource::Site, ("Site", "Site")))
        .column(super::status_column().with_badge(
            Cond::Eq(Ref::Row("vat_review_pending"), json!(true)),
            Tone::Warning,
            ("VAT review pending", "Btw te beoordelen"),
        ))
        .column(Column::text("gross", ("Total", "Totaal")))
        .empty((
            "No orders in this market.",
            "Geen bestellingen in deze markt.",
        ))
        .filtered_empty((
            "No orders match the filters.",
            "Geen bestellingen voldoen aan de filters.",
        ))
}

fn options(name: &'static str, input: Vec<(&'static str, Ref)>) -> Options {
    Options::Read {
        name,
        input,
        value: "value",
        label: "label",
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Index {
    market: Option<String>,
    status: Option<OrderStatus>,
    vat_review: Option<String>,
    q: Option<String>,
    email: Option<String>,
    page: Option<u32>,
    per_page: Option<u32>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct IndexPage {
    #[serde(flatten)]
    rows: Page<OrderRow>,
    market: Option<String>,
    email_filter: &'static str,
}

#[derive(Serialize, schemars::JsonSchema)]
struct OrderRow {
    id: Uuid,
    row_key: Uuid,
    number: String,
    site: String,
    status: OrderStatus,
    #[schemars(with = "WireTime")]
    #[serde(serialize_with = "crate::ops::time::serialize")]
    created_at: Timestamp,
    gross: String,
    vat_review_pending: bool,
}

impl TryFrom<Order> for OrderRow {
    type Error = Error;

    fn try_from(order: Order) -> Result<Self, Error> {
        let vat_review_pending = crate::orders::lifecycle::vat_review_open(&order);
        Ok(Self {
            id: order.id,
            row_key: order.id,
            number: order.number,
            site: order.site,
            status: order.status,
            created_at: order.created_at,
            gross: super::money(order.gross, &order.currency)?,
            vat_review_pending,
        })
    }
}

read!(Index -> IndexPage, LIST, ORDERS_VIEW);

impl Index {
    async fn run(self, cx: &ReadCx<'_>) -> Result<IndexPage, Error> {
        let scope = MarketScope::read(cx).await?;
        let market = scope.select(self.market.as_deref()).await?;
        let paging = Paging::checked(self.page, self.per_page)?;
        let email = self.email.as_deref().filter(|value| !value.is_empty());
        let filter = email.map(|value| EmailSelection::open(value, scope.user, market.as_deref()));
        let email_filter = match filter {
            Some(Some(_)) => scope.text("Email filter is active.", "E-mailfilter is actief."),
            Some(None) => scope.text(
                "Email filter is no longer available. Clear it and enter the address again.",
                "Dit e-mailfilter is niet meer geldig. Wis het filter en voer het adres opnieuw in.",
            ),
            None => "",
        };

        let rows = match (market.as_ref(), filter) {
            (Some(market), None) => self.rows(&scope.sites, market, None).await?,
            (Some(market), Some(Some(selection))) => {
                self.rows(&scope.sites, market, Some(&selection.indexes))
                    .await?
            }
            _ => paging.page(Vec::new(), 0),
        };
        Ok(IndexPage {
            rows,
            market,
            email_filter,
        })
    }

    async fn rows(
        self,
        sites: &[String],
        market: &str,
        indexes: Option<&[String]>,
    ) -> Result<Page<OrderRow>, Error> {
        let page = OrderList {
            site: None,
            status: self.status,
            vat_review: self.vat_review,
            q: self.q,
            page: self.page,
            per_page: self.per_page,
        }
        .page(sites, Some(market), indexes)
        .await?;
        Ok(Page {
            items: page
                .items
                .into_iter()
                .map(OrderRow::try_from)
                .collect::<Result<_, _>>()?,
            total: page.total,
            page: page.page,
            per_page: page.per_page,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Markets {}

#[derive(Serialize, schemars::JsonSchema)]
struct Choices {
    items: Vec<Choice>,
}

#[derive(Serialize, schemars::JsonSchema)]
struct Choice {
    value: String,
    label: String,
}

read!(Markets -> Choices, MARKETS, ORDERS_VIEW);

impl Markets {
    async fn run(self, cx: &ReadCx<'_>) -> Result<Choices, Error> {
        let scope = MarketScope::read(cx).await?;
        let markets = scope.markets().await?;
        let items = if markets.is_empty() {
            vec![Choice {
                value: String::new(),
                label: scope
                    .text("No accessible markets", "Geen toegankelijke markten")
                    .to_owned(),
            }]
        } else {
            markets
                .into_iter()
                .enumerate()
                .map(|(index, market)| Choice {
                    // Core uses the empty first option as its filter default.
                    value: if index == 0 {
                        String::new()
                    } else {
                        market.handle
                    },
                    label: market.label,
                })
                .collect()
        };
        Ok(Choices { items })
    }
}

struct MarketScope {
    sites: Vec<String>,
    user: UserId,
    language: AdminLanguage,
}

struct MarketChoice {
    handle: String,
    name: String,
    label: String,
}

fn order_sites(access: AccessSummary) -> Result<Vec<String>, Error> {
    let sites: Vec<_> = access
        .sites
        .into_iter()
        .filter(|site| site.capabilities.contains(&ORDERS_VIEW.into()))
        .map(|site| site.site)
        .collect();
    if sites.is_empty() {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "Reading orders requires access to an order site.",
            ErrorData::PermissionDenied {
                permission: Some(ORDERS_VIEW.key().to_owned()),
                site: None,
                reason: None,
            },
        ));
    }
    Ok(sites)
}

impl MarketScope {
    async fn read(cx: &ReadCx<'_>) -> Result<Self, Error> {
        let session = SessionGet {}.run(cx).await?;
        Ok(Self {
            sites: order_sites(session.access)?,
            user: session.user.id,
            language: session.user.admin_language,
        })
    }

    async fn markets(&self) -> Result<Vec<MarketChoice>, Error> {
        let language = self.language.as_str();
        let sites = &self.sites;
        let settings = crate::reads::settings().await?;
        let mut choices = BTreeMap::<String, &str>::new();
        for market in settings.markets() {
            if market.sites.iter().any(|site| sites.contains(site)) {
                choices.insert(market.handle.clone(), market.label.get(language));
            }
        }
        // A stored market remains selectable on the sites that own its orders.
        let historical: Vec<(String,)> = Order::query()
            .use_write_connection()
            .filter(Order::site.is_in(sites))
            .select_column(Order::market)
            .distinct()
            .get()
            .await
            .map_err(db_failed)?;
        for (handle,) in historical {
            let name = settings
                .market(&handle)
                .map_or("", |market| market.label.get(language));
            choices.insert(handle, name);
        }
        let mut markets: Vec<_> = choices
            .into_iter()
            .map(|(handle, name)| {
                if name.is_empty() {
                    MarketChoice {
                        label: handle.clone(),
                        name: handle.to_lowercase(),
                        handle,
                    }
                } else {
                    MarketChoice {
                        label: format!("{name} ({handle})"),
                        name: name.to_lowercase(),
                        handle,
                    }
                }
            })
            .collect();
        markets.sort_unstable_by(|a, b| (&a.name, &a.handle).cmp(&(&b.name, &b.handle)));

        Ok(markets)
    }

    async fn select(&self, market: Option<&str>) -> Result<Option<String>, Error> {
        let Some(handle) = market.filter(|handle| !handle.is_empty()) else {
            return Ok(self
                .markets()
                .await?
                .into_iter()
                .next()
                .map(|market| market.handle));
        };
        let settings = crate::reads::settings().await?;
        let current = settings
            .market(handle)
            .is_some_and(|market| market.sites.iter().any(|site| self.sites.contains(site)));
        if current
            || Order::query()
                .use_write_connection()
                .filter(Order::market.eq(handle) & Order::site.is_in(&self.sites))
                .exists()
                .await
                .map_err(db_failed)?
        {
            return Ok(Some(handle.to_owned()));
        }
        Ok(None)
    }

    const fn text(&self, en: &'static str, nl: &'static str) -> &'static str {
        match self.language {
            AdminLanguage::Nl => nl,
            AdminLanguage::En => en,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct EmailPicker {
    market: Option<String>,
    q: Option<String>,
}

read!(EmailPicker -> Choices, EMAIL, ORDERS_VIEW);

impl EmailPicker {
    async fn run(self, cx: &ReadCx<'_>) -> Result<Choices, Error> {
        let market = self.market.as_deref().filter(|handle| !handle.is_empty());
        let email = self
            .q
            .as_deref()
            .and_then(|value| Email::try_from(value.trim()).ok());
        let (Some(market), Some(email)) = (market, email) else {
            order_sites(cx.access().summary(cx.principal()).await)?;
            return Ok(Choices { items: Vec::new() });
        };
        let scope = MarketScope::read(cx).await?;
        let Some(market) = scope.select(Some(market)).await? else {
            return Ok(Choices { items: Vec::new() });
        };

        // Offer the same search for every address. Only the list checks for matches.
        let selection = EmailSelection {
            purpose: EmailSelection::PURPOSE.to_owned(),
            market,
            user: scope.user,
            indexes: crate::orders::email_index::lookup(email.as_str())
                .map_err(|_| errors::internal("Order email search is unavailable."))?,
        };
        let value = laravel::crypt::encrypt(&selection)
            .map_err(|_| errors::internal("Order email search is unavailable."))?;
        Ok(Choices {
            items: vec![Choice {
                value,
                label: scope
                    .text("Filter by this email", "Filter op dit e-mailadres")
                    .to_owned(),
            }],
        })
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct EmailSelection {
    purpose: String,
    market: String,
    user: UserId,
    indexes: Vec<String>,
}

impl EmailSelection {
    const PURPOSE: &'static str = "commerce.order-email-filter";

    fn open(value: &str, user: UserId, market: Option<&str>) -> Option<Self> {
        // A selection from a previous key would omit orders placed after rotation.
        let config = laravel::config();
        let active = Encrypter::new(config.app.key.as_deref()?, config.app.cipher).ok()?;
        let selection = active.decrypt::<Self>(value).ok()?;
        (selection.purpose == Self::PURPOSE
            && selection.user == user
            && Some(selection.market.as_str()) == market
            && !selection.indexes.is_empty())
        .then_some(selection)
    }
}
