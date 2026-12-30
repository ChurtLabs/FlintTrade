//! Signing in to Delta Exchange and reading the account.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::delta::{delta_error_kind, to_delta_symbol};
use flinttrade_core::brokers::{Broker, BrokerErrorKind};
use flinttrade_core::codes::Product;
use flinttrade_core::ist::IstDateTime;
use rust_decimal::Decimal;
use serde_json::Value;
use time::{Date, Duration, OffsetDateTime, Time};

use super::client::{CALL_LIMIT, DeltaWire, Failed, http, rows};
use super::reads::{self, Contract};
use crate::account::{
    AccountReads, Call, IndexContracts, MarginFor, MarketReads, OrderReads, ReadError,
};
use crate::row;
use crate::secret::AccessToken;
use crate::signin::{BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, required};

const WALLETS_PATH: &str = "/v2/wallet/balances";
const WALLET_HISTORY_PATH: &str = "/v2/wallet/transactions";
const CANDLES_PATH: &str = "/v2/history/candles";
/// Every open position. `/v2/positions` answers for one contract only.
pub(super) const POSITIONS_PATH: &str = "/v2/positions/margined";
pub(super) const ORDERS_PATH: &str = "/v2/orders";
const HISTORY_PATH: &str = "/v2/orders/history";
const PRODUCTS_PATH: &str = "/v2/products";
const TICKERS_PATH: &str = "/v2/tickers";
pub(super) const FILLS_PATH: &str = "/v2/fills";

/// Delta's keys have no end of their own; FlintTrade asks again in a year.
const KEPT_FOR: Duration = Duration::days(365);

/// Delta's sites. A key made at one is refused at the others.
const PLACES: &[(&str, &str)] = &[
    ("india_prod", "https://api.india.delta.exchange"),
    ("india_testnet", "https://cdn-ind.testnet.deltaex.org"),
    ("global_prod", "https://api.delta.exchange"),
    ("global_testnet", "https://testnet-api.delta.exchange"),
];

const WAYS: &[Way] = &[Way {
    code: "token",
    fields: &[
        Field {
            name: "api_key",
            hidden: false,
            once: false,
        },
        Field {
            name: "api_secret",
            hidden: true,
            once: false,
        },
        Field {
            name: "environment",
            hidden: false,
            once: false,
        },
    ],
}];

/// Delta Exchange's sign-in and account reads.
///
/// One way in: a key and its secret, made on Delta's site, and which of its
/// sites that was. Delta has no session: every request is signed with the
/// secret, so a [`BrokerSession`]'s token is the place, the key and the
/// secret joined by `:`.
#[derive(Debug, Clone)]
pub struct DeltaAccount {
    client: reqwest::Client,
    /// Where to ask instead of Delta's own sites.
    stand_in: Option<String>,
    now: fn() -> OffsetDateTime,
    /// How the day began, once it is known.
    began: Arc<Mutex<Began>>,
}

/// What does not change once a day has begun.
#[derive(Debug, Default)]
struct Began {
    day: Option<OffsetDateTime>,
    /// Each user's money, at each place.
    money: BTreeMap<String, Decimal>,
    /// Each contract's mark price, at each place.
    marks: BTreeMap<String, Decimal>,
    /// What each contract is, at each place; `None` for one FlintTrade cannot
    /// count.
    contracts: BTreeMap<String, Option<Contract>>,
}

impl Began {
    /// The day that began at `midnight`, an earlier one forgotten.
    fn on(&mut self, midnight: OffsetDateTime) -> &mut Self {
        if self.day != Some(midnight) {
            *self = Self {
                day: Some(midnight),
                ..Self::default()
            };
        }
        self
    }
}

/// What a figure of `session`'s is kept under: its place, and its `name`.
fn kept_as(session: &BrokerSession, name: &str) -> String {
    let place = session.token.expose_secret().split(':').next();
    format!("{}:{name}", place.unwrap_or_default())
}

fn read_error(failed: &Failed) -> ReadError {
    let (status, code, message) = match failed {
        Failed::NotSent | Failed::NoAnswer => return ReadError::NoAnswer,
        Failed::Unreadable => return ReadError::Unreadable,
        Failed::Refused {
            status,
            code,
            message,
        } => (*status, code.as_str(), message.as_str()),
    };
    match (status, code) {
        (_, "invalid_api_key" | "Signature Mismatch") => ReadError::SignInNeeded,
        // Older than the five seconds Delta allows: a slow line, or a clock
        // that is wrong. The key is still good.
        (_, "SignatureExpired") => ReadError::Broker(BrokerErrorKind::Timeout),
        (404, _) => ReadError::Broker(BrokerErrorKind::InvalidSymbol),
        (429, _) => ReadError::TooFast,
        // An address not on the key's list, or a permission it lacks.
        (401 | 403, _) => ReadError::Broker(BrokerErrorKind::AuthFailed),
        _ => ReadError::Broker(delta_error_kind(status, code, message)),
    }
}

/// Reading the wallet signs nobody in at Delta, so no answer is a plain
/// failure too.
fn sign_in_error(failed: Failed) -> SignInError {
    let broker_code = match failed {
        Failed::NotSent | Failed::NoAnswer => "no_answer".to_owned(),
        Failed::Unreadable => "unreadable".to_owned(),
        Failed::Refused { status, code, .. } if code.is_empty() => status.to_string(),
        Failed::Refused { code, .. } => code,
    };
    SignInError::Refused { broker_code }
}

fn listed(answer: &Value) -> Result<&Vec<Value>, ReadError> {
    rows(answer).map_err(|failed| read_error(&failed))
}

/// The one user `wallets` belong to.
fn user(wallets: &[Value]) -> Option<String> {
    let users: BTreeSet<u64> = wallets
        .iter()
        .map(|wallet| wallet.get("user_id")?.as_u64())
        .collect::<Option<_>>()?;
    let mut users = users.into_iter();
    match (users.next(), users.next()) {
        (Some(user), None) => Some(user.to_string()),
        _ => None,
    }
}

/// Delta's microseconds.
fn micros(at: OffsetDateTime) -> i128 {
    at.unix_timestamp_nanos() / 1_000
}

impl DeltaAccount {
    /// Over the address `base` for every place, at the time `now` says.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn new(base: &str, now: fn() -> OffsetDateTime) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: http(CALL_LIMIT)?,
            stand_in: Some(base.to_owned()),
            now,
            began: Arc::default(),
        })
    }

    /// Over Delta's own addresses.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn live() -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: http(CALL_LIMIT)?,
            stand_in: None,
            now: OffsetDateTime::now_utc,
            began: Arc::default(),
        })
    }

    /// The address of `place`; `None` for one Delta does not have.
    fn base(&self, place: &str) -> Option<&str> {
        let (_, base) = PLACES.iter().find(|(name, _)| *name == place)?;
        Some(self.stand_in.as_deref().unwrap_or(base))
    }

    /// The same, giving each answer up after `limit`.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn within(self, limit: std::time::Duration) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: http(limit)?,
            ..self
        })
    }

    /// A session's calls, to write orders through a
    /// [`DeltaAdapter`](super::DeltaAdapter).
    ///
    /// # Errors
    ///
    /// [`ReadError::SignInNeeded`] for a token this did not make. Nothing
    /// has been sent.
    pub fn wire(&self, session: &BrokerSession) -> Result<DeltaWire, ReadError> {
        let mut parts = session.token.expose_secret().splitn(3, ':');
        let mut next = || parts.next().ok_or(ReadError::SignInNeeded);
        let (place, id, secret) = (next()?, next()?, next()?);
        self.signed(place, id, secret)
            .ok_or(ReadError::SignInNeeded)
    }

    /// Calls with one key; `None` for a place Delta does not have.
    fn signed(&self, place: &str, id: &str, secret: &str) -> Option<DeltaWire> {
        Some(DeltaWire {
            client: self.client.clone(),
            base: self.base(place)?.to_owned(),
            id: id.to_owned(),
            secret: AccessToken::new(secret.to_owned()),
            now: self.now,
        })
    }

    async fn answer(&self, session: &BrokerSession, path: &str) -> Result<Value, ReadError> {
        let answer = self.wire(session)?.read(path, &[]).await;
        answer.map_err(|failed| read_error(&failed))
    }

    async fn pages(
        &self,
        session: &BrokerSession,
        path: &str,
        filter: (&'static str, String),
    ) -> Result<Vec<Value>, ReadError> {
        let rows = self.wire(session)?.pages(path, &[filter]).await;
        rows.map_err(|failed| read_error(&failed))
    }

    /// When the day in India began.
    fn midnight(&self) -> OffsetDateTime {
        let today = IstDateTime::from_offset((self.now)()).date();
        IstDateTime::new(today, Time::MIDNIGHT).as_offset()
    }

    /// The day in India as a filter, in Delta's microseconds.
    fn since_today(&self) -> (&'static str, String) {
        ("start_time", micros(self.midnight()).to_string())
    }

    fn began<T>(&self, midnight: OffsetDateTime, what: impl FnOnce(&mut Began) -> T) -> T {
        let mut began = self.began.lock().unwrap_or_else(PoisonError::into_inner);
        what(began.on(midnight))
    }

    /// The money the day began with, from the wallet's history; `None` when
    /// it cannot be read or does not add up.
    async fn opening(&self, session: &BrokerSession, wallets: &[Value]) -> Option<Decimal> {
        let (asset, holds) = reads::purse(wallets)?;
        let (midnight, key) = (self.midnight(), kept_as(session, &session.user_id));
        if let Some(known) = self.began(midnight, |began| began.money.get(&key).copied()) {
            return Some(known);
        }
        let wire = self.wire(session).ok()?;
        let asset = ("asset_ids", asset);
        let filters = [asset.clone(), self.since_today()];
        let today = wire.pages(WALLET_HISTORY_PATH, &filters).await.ok()?;
        let until = (micros(midnight) - 1).to_string();
        let last = [asset, ("end_time", until), ("page_size", "1".to_owned())];
        let before = wire.read(WALLET_HISTORY_PATH, &last).await.ok()?;
        let opening = reads::opening((&today, rows(&before).ok()?), midnight, holds)?;
        self.began(midnight, |began| began.money.insert(key, opening));
        Some(opening)
    }

    /// The mark price of `symbol` as the day began; `None` when Delta gives
    /// none, as for a contract listed since.
    async fn mark(&self, session: &BrokerSession, symbol: &str) -> Option<Decimal> {
        let (midnight, key) = (self.midnight(), kept_as(session, symbol));
        if let Some(known) = self.began(midnight, |began| began.marks.get(&key).copied()) {
            return Some(known);
        }
        let from = midnight.unix_timestamp();
        let minute = [
            ("resolution", "1m".to_owned()),
            ("symbol", format!("MARK:{symbol}")),
            ("start", from.to_string()),
            ("end", (from + 60).to_string()),
        ];
        let answer = self.wire(session).ok()?.read(CANDLES_PATH, &minute).await;
        let mark = reads::mark(rows(&answer.ok()?).ok()?, midnight)?;
        self.began(midnight, |began| began.marks.insert(key, mark));
        Some(mark)
    }

    /// What the contract `symbol` is; `None` for a coin and for a contract
    /// FlintTrade cannot count.
    async fn contract(
        &self,
        session: &BrokerSession,
        symbol: &str,
    ) -> Result<Option<Contract>, ReadError> {
        if reads::product(symbol) == Product::Cnc {
            return Ok(None);
        }
        let (midnight, key) = (self.midnight(), kept_as(session, symbol));
        if let Some(known) = self.began(midnight, |began| began.contracts.get(&key).cloned()) {
            return Ok(known);
        }
        let contract = match self.one(session, PRODUCTS_PATH, symbol).await {
            Ok(product) => reads::contract(&product).ok(),
            Err(ReadError::Broker(BrokerErrorKind::InvalidSymbol)) => None,
            Err(why) => return Err(why),
        };
        self.began(midnight, |began| {
            began.contracts.insert(key, contract.clone())
        });
        Ok(contract)
    }

    /// What Delta answers about one instrument under `path`.
    async fn one(
        &self,
        session: &BrokerSession,
        path: &str,
        symbol: &str,
    ) -> Result<Value, ReadError> {
        let symbol = to_delta_symbol(symbol).map_err(|_| ReadError::Unsupported)?;
        let answer = self.wire(session)?.one(path, symbol).await;
        answer.map_err(|failed| read_error(&failed))
    }
}

impl BrokerSignIn for DeltaAccount {
    fn broker(&self) -> Broker {
        Broker::Delta
    }

    fn ways(&self) -> &'static [Way] {
        WAYS
    }

    fn begin<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        _redirect: &'a str,
        _state: &'a str,
        now: OffsetDateTime,
    ) -> Call<'a, Step, SignInError> {
        Box::pin(async move {
            if way != "token" {
                return Err(SignInError::UnknownWay);
            }
            let id = required(given, "api_key")?;
            if id.contains(':') {
                return Err(SignInError::Missing("api_key"));
            }
            let secret = required(given, "api_secret")?;
            let place = required(given, "environment")?;
            let wire = self
                .signed(place, id, secret)
                .ok_or(SignInError::Missing("environment"))?;
            let answer = wire.read(WALLETS_PATH, &[]).await.map_err(sign_in_error)?;
            let user_id = rows(&answer).ok().and_then(|wallets| user(wallets));
            Ok(Step::Done(BrokerSession {
                user_id: user_id.ok_or_else(|| SignInError::Refused {
                    broker_code: "no_wallet".to_owned(),
                })?,
                token: AccessToken::new(format!("{place}:{id}:{secret}")),
                read_only: false,
                expires_at: now + KEPT_FOR,
            }))
        })
    }

    fn finish<'a>(
        &'a self,
        _way: &'a str,
        _given: &'a Given,
        _redirect: &'a str,
        _returned: &'a [(String, String)],
        _now: OffsetDateTime,
    ) -> Call<'a, BrokerSession, SignInError> {
        Box::pin(async { Err(SignInError::UnknownWay) })
    }
}

impl AccountReads for DeltaAccount {
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError> {
        Box::pin(async move {
            let answer = self.answer(session, WALLETS_PATH).await?;
            let wallets = listed(&answer)?;
            let mut funds = reads::funds(wallets).map_err(|_| ReadError::Unreadable)?;
            funds.opening = self.opening(session, wallets).await;
            Ok(funds)
        })
    }

    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError> {
        Box::pin(async move {
            let answer = self.answer(session, WALLETS_PATH).await?;
            Ok(reads::coins(listed(&answer)?))
        })
    }

    /// Delta says a change may take ten seconds to show here.
    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError> {
        Box::pin(async move {
            let answer = self.answer(session, POSITIONS_PATH).await?;
            let mut rows = listed(&answer)?.clone();
            for row in &mut rows {
                // Delta's page leaves the contract out of the row, and its
                // answers have it.
                if row.get("product").is_some_and(Value::is_object) {
                    continue;
                }
                let Some(symbol) = row.get("product_symbol").and_then(Value::as_str) else {
                    continue;
                };
                match self.one(session, PRODUCTS_PATH, symbol).await {
                    Ok(product) => row["product"] = product,
                    Err(ReadError::SignInNeeded) => return Err(ReadError::SignInNeeded),
                    // The row then says that its contract is missing.
                    Err(_) => {}
                }
            }
            Ok(row::book(&rows, reads::position))
        })
    }

    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError> {
        Box::pin(async move {
            let working = ("states", "open,pending".to_owned());
            let mut all = self.pages(session, ORDERS_PATH, working).await?;
            // Asked second, so an order that ends meanwhile is in one of the
            // two at least; where it is in both, this is the later word.
            for ended in self
                .pages(session, HISTORY_PATH, self.since_today())
                .await?
            {
                let id = ended.get("id");
                match all
                    .iter_mut()
                    .find(|row| id.is_some() && row.get("id") == id)
                {
                    Some(row) => *row = ended,
                    None => all.push(ended),
                }
            }
            Ok(row::book(&all, reads::order))
        })
    }

    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError> {
        Box::pin(async move {
            let fills = self.pages(session, FILLS_PATH, self.since_today()).await?;
            let mut book = row::book(&fills, reads::trade);
            for trade in &mut book.rows {
                // Without it the day's profit or loss is not known, which is
                // said there; the fills are still the day's fills.
                trade.multiplier = match self.contract(session, &trade.symbol).await {
                    Ok(contract) => contract.map(|contract| contract.worth),
                    Err(ReadError::SignInNeeded) => return Err(ReadError::SignInNeeded),
                    Err(_) => None,
                };
            }
            Ok(book)
        })
    }
}

impl MarketReads for DeltaAccount {
    /// Delta has no Indian index.
    fn index_contracts<'a>(
        &'a self,
        _session: &'a BrokerSession,
        _underlying: &'a str,
        _today: Date,
    ) -> Call<'a, IndexContracts, ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }
}

/// Delta Exchange holds no shares.
impl crate::approval::SellApproval for DeltaAccount {}

impl crate::kept::KeptReads for DeltaAccount {}
impl crate::loss_exit::LossExits for DeltaAccount {}

impl crate::news::OrderNews for DeltaAccount {}

impl OrderReads for DeltaAccount {
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, Price>, ReadError> {
        Box::pin(async move {
            let mut prices = BTreeMap::new();
            for symbol in instruments {
                match self.one(session, TICKERS_PATH, symbol).await {
                    Ok(ticker) => {
                        let began = self.mark(session, symbol).await;
                        let price =
                            reads::price(&ticker, began).map_err(|_| ReadError::Unreadable)?;
                        prices.insert(symbol.clone(), price);
                    }
                    // Not listed, or not any more.
                    Err(ReadError::Broker(BrokerErrorKind::InvalidSymbol)) => {}
                    Err(why) => return Err(why),
                }
            }
            Ok(prices)
        })
    }

    fn greeks<'a>(
        &'a self,
        session: &'a BrokerSession,
        options: &'a [String],
    ) -> Call<'a, BTreeMap<String, Greek>, ReadError> {
        Box::pin(async move {
            let mut greeks = BTreeMap::new();
            for symbol in options {
                let Some(contract) = self.contract(session, symbol).await? else {
                    continue;
                };
                let ticker = self.one(session, TICKERS_PATH, symbol).await?;
                if let Some(greek) = contract.greek(&ticker) {
                    greeks.insert(symbol.clone(), greek);
                }
            }
            Ok(greeks)
        })
    }

    /// Delta has no margin calculator to ask, so this is worked out from the
    /// contract and the leverage the account trades it with.
    fn margin<'a>(
        &'a self,
        session: &'a BrokerSession,
        order: &'a MarginFor,
    ) -> Call<'a, Decimal, ReadError> {
        Box::pin(async move {
            let contract = self.contract(session, &order.instrument).await?;
            let contract = contract.ok_or(ReadError::Unsupported)?;
            // Other money than the account's says nothing about its margin.
            let wallets = self.answer(session, WALLETS_PATH).await?;
            let funds = reads::funds(listed(&wallets)?).map_err(|_| ReadError::Unreadable)?;
            if funds.currency.as_ref() != Some(&contract.currency) {
                return Err(ReadError::Unsupported);
            }
            let path = format!("{PRODUCTS_PATH}/{}/orders/leverage", contract.id);
            let answer = self.answer(session, &path).await?;
            let leverage = answer.get("result").and_then(reads::leverage);
            let ticker = self.one(session, TICKERS_PATH, &order.instrument).await?;
            let order = (order.side, Decimal::from(order.units), order.price);
            leverage
                .and_then(|leverage| contract.margin(&ticker, order, leverage))
                .ok_or(ReadError::Unreadable)
        })
    }
}
