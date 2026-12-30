//! Signing in to Delta Exchange and reading the account.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade};
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::delta::{delta_error_kind, to_delta_symbol};
use flinttrade_core::brokers::{Broker, BrokerErrorKind};
use flinttrade_core::ist::IstDateTime;
use rust_decimal::Decimal;
use serde_json::Value;
use time::{Date, Duration, OffsetDateTime, Time};

use super::client::{CALL_LIMIT, DeltaWire, Failed, http, rows};
use super::reads;
use crate::account::{
    AccountReads, Call, IndexContracts, MarginFor, MarketReads, OrderReads, ReadError,
};
use crate::row;
use crate::secret::AccessToken;
use crate::signin::{BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, required};

const WALLETS_PATH: &str = "/v2/wallet/balances";
/// Every open position. `/v2/positions` answers for one contract only.
pub(super) const POSITIONS_PATH: &str = "/v2/positions/margined";
pub(super) const ORDERS_PATH: &str = "/v2/orders";
const HISTORY_PATH: &str = "/v2/orders/history";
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
        filter: (&str, String),
    ) -> Result<Vec<Value>, ReadError> {
        let rows = self.wire(session)?.pages(path, filter).await;
        rows.map_err(|failed| read_error(&failed))
    }

    /// The day in India as a filter, in Delta's microseconds.
    fn since_today(&self) -> (&'static str, String) {
        let today = IstDateTime::from_offset((self.now)()).date();
        let start = IstDateTime::new(today, Time::MIDNIGHT).as_offset();
        let micros = i128::from(start.unix_timestamp()) * 1_000_000;
        ("start_time", micros.to_string())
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
            reads::funds(listed(&answer)?).map_err(|_| ReadError::Unreadable)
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
                match self.one(session, "/v2/products", symbol).await {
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
            Ok(row::book(&fills, reads::trade))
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

impl OrderReads for DeltaAccount {
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, Price>, ReadError> {
        Box::pin(async move {
            let mut prices = BTreeMap::new();
            for symbol in instruments {
                match self.one(session, "/v2/tickers", symbol).await {
                    Ok(ticker) => {
                        let price = reads::price(&ticker).map_err(|_| ReadError::Unreadable)?;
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

    /// Delta gives Greeks and does not say whether they are a coin's or a
    /// contract's, so they are not used.
    fn greeks<'a>(
        &'a self,
        _session: &'a BrokerSession,
        options: &'a [String],
    ) -> Call<'a, BTreeMap<String, Greek>, ReadError> {
        Box::pin(async move {
            if options.is_empty() {
                Ok(BTreeMap::new())
            } else {
                Err(ReadError::Unsupported)
            }
        })
    }

    /// Delta has no margin calculator to ask.
    fn margin<'a>(
        &'a self,
        _session: &'a BrokerSession,
        _order: &'a MarginFor,
    ) -> Call<'a, Decimal, ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }
}
