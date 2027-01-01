//! Signing in to Kotak Neo and reading the account.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade, Unread};
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::kotakneo::{
    to_kotakneo_order_type, to_kotakneo_product, to_kotakneo_side,
};
use flinttrade_core::codes::{Exchange, OrderType};
use reqwest::Url;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use time::{Date, Duration, OffsetDateTime};

use super::client::{Carried, Client, Failed, KotakNeoWire, rows};
use super::reads;
use crate::account::{
    AccountReads, Call, IndexContracts, MarginFor, MarketReads, OrderReads, ReadError,
};
use crate::news::{Bell, OrderNews, hear, socket_of};
use crate::number::json_number;
use crate::row::{self, Row};
use crate::secret::AccessToken;
use crate::signin::{BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, required};
use crate::transport::encode;

/// How long one call may take.
const CALL_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Where a person signs in. The answer says where the account itself is.
const LOGIN: &str = "https://mis.kotaksecurities.com";
/// The end of every address an account may be at.
const HOME: &str = ".kotaksecurities.com";
/// What Kotak's own SDK names itself.
const FIN_KEY: &str = "neotradeapi";

const LOGIN_PATH: &str = "/login/1.0/tradeApiLogin";
const VALIDATE_PATH: &str = "/login/1.0/tradeApiValidate";
const FUNDS_PATH: &str = "/quick/user/limits";
const HOLDINGS_PATH: &str = "/portfolio/v1/holdings";
pub(super) const POSITIONS_PATH: &str = "/quick/user/positions";
pub(super) const ORDERS_PATH: &str = "/quick/user/orders";
const TRADES_PATH: &str = "/quick/user/trades";
const MARGIN_PATH: &str = "/quick/user/check-margin";
const FILES_PATH: &str = "/script-details/1.0/masterscrip/file-paths";
const PRICE_PATH: &str = "/script-details/1.0/quotes/neosymbol/";

/// The segments of [`KotakNeoAccount::contract_files`], in its order.
const FILES: [&str; 4] = ["nse_cm", "nse_fo", "bse_cm", "bse_fo"];

/// The longest a session is kept. Kotak does not say how long one lasts.
const LONGEST: Duration = Duration::DAY;
/// The most prices Kotak gives at once.
const MOST_PRICES: usize = 50;

const WAYS: &[Way] = &[Way {
    code: "totp",
    fields: &[
        // What Kotak's page calls the Trade API access token and its SDK the
        // consumer key.
        Field {
            name: "access_token",
            hidden: true,
            once: false,
        },
        Field {
            name: "mobile_number",
            hidden: false,
            once: false,
        },
        Field {
            name: "ucc",
            hidden: false,
            once: false,
        },
        Field {
            name: "totp",
            hidden: true,
            once: true,
        },
        // The PIN opens the whole account, and the code beside it has to be
        // typed each time anyway, so it is not kept.
        Field {
            name: "mpin",
            hidden: true,
            once: true,
        },
    ],
}];

/// Kotak Neo's sign-in and account reads.
///
/// One way in, with no page to open: the app's key, the mobile number and
/// client code, a one-time code, and the PIN. Kotak answers with the address
/// the account is at, which the session keeps with its token.
#[derive(Debug, Clone)]
pub struct KotakNeoAccount {
    client: Client,
    login: String,
}

/// What a session's token holds, each part without a space.
struct Session<'a> {
    base: &'a str,
    sid: &'a str,
    key: &'a str,
    token: &'a str,
}

fn text(answer: &Value, name: &str) -> Option<String> {
    let text = answer.get(name)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn is_word(part: &str) -> bool {
    !part.is_empty() && !part.contains(char::is_whitespace)
}

/// A 4xx is Kotak saying no, but for its own timeout, and so is a refusal
/// with a 200; anything else leaves the outcome unknown.
fn refused(failed: Failed) -> SignInError {
    match failed {
        Failed::Refused { status, code, .. } if status != 408 && !(500..600).contains(&status) => {
            SignInError::Refused {
                broker_code: if code.is_empty() {
                    status.to_string()
                } else {
                    code
                },
            }
        }
        _ => SignInError::Unknown,
    }
}

/// When a token ends, from the token itself; `None` when it does not say.
fn ends(token: &str) -> Option<OffsetDateTime> {
    let body = token.split('.').nth(1)?.trim_end_matches('=');
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(body).ok()?).ok()?;
    OffsetDateTime::from_unix_timestamp(claims.get("exp")?.as_i64()?).ok()
}

impl KotakNeoAccount {
    /// Over the sign-in address `login`, which an account may be at too.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn new(login: &str) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Client::new(CALL_LIMIT)?,
            login: login.to_owned(),
        })
    }

    /// The same, giving each answer up after `limit`.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn within(self, limit: std::time::Duration) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Client::new(limit)?,
            ..self
        })
    }

    /// A session's calls, to write orders through a
    /// [`KotakNeoAdapter`](super::KotakNeoAdapter).
    ///
    /// # Errors
    ///
    /// [`ReadError::SignInNeeded`] for a session that is not one of Kotak's.
    pub fn wire(&self, session: &BrokerSession) -> Result<KotakNeoWire, ReadError> {
        let session = self.open(session)?;
        let part = |part: &str| AccessToken::new(part.to_owned());
        Ok(KotakNeoWire {
            client: self.client.clone(),
            base: session.base.to_owned(),
            sid: part(session.sid),
            key: part(session.key),
            token: part(session.token),
        })
    }

    /// Over Kotak's own address.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn live() -> Result<Self, reqwest::Error> {
        Self::new(LOGIN)
    }

    /// `base` without a closing slash, when it is one of Kotak's own sites.
    /// The address comes with an answer, and the token goes there.
    fn home<'a>(&self, base: &'a str) -> Option<&'a str> {
        let base = base.trim_end_matches('/');
        if base == self.login {
            return Some(base);
        }
        let url = Url::parse(base).ok()?;
        let host = url.host_str()?;
        // Nothing but the host: no port, no user, no path.
        (host.ends_with(HOME) && base == format!("https://{host}")).then_some(base)
    }

    /// Where the day's files of NSE's shares, NSE's contracts, BSE's shares
    /// and BSE's contracts are. They are public, and nothing of the session
    /// goes there.
    ///
    /// # Errors
    ///
    /// [`ReadError`]; [`ReadError::Unreadable`] too when one of the four is
    /// not named, or is not at one of Kotak's own sites.
    pub async fn contract_files(&self, session: &BrokerSession) -> Result<[String; 4], ReadError> {
        let session = self.open(session)?;
        let answer = self
            .client
            .ask(
                &format!("{}{FILES_PATH}", session.base),
                &[("authorization", session.key)],
                Carried::Nothing,
            )
            .await
            .map_err(|failed| failed.read_error())?;
        let listed: Vec<&str> = answer["data"]["filesPaths"]
            .as_array()
            .ok_or(ReadError::Unreadable)?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let mut files = FILES.map(|_| String::new());
        for (file, segment) in files.iter_mut().zip(FILES) {
            // `https://<site>/<day>/transformed/nse_cm-v1.csv`
            let found = listed.iter().find(|address| {
                let mut parts = address.splitn(4, '/');
                let site = parts.by_ref().take(3).collect::<Vec<_>>().join("/");
                let name = parts.next().and_then(|path| path.rsplit('/').next());
                self.home(&site).is_some()
                    && name
                        .and_then(|name| name.strip_prefix(segment))
                        .is_some_and(|rest| rest.starts_with(['.', '-']))
            });
            *file = (*found.ok_or(ReadError::Unreadable)?).to_owned();
        }
        Ok(files)
    }

    fn open<'a>(&self, session: &'a BrokerSession) -> Result<Session<'a>, ReadError> {
        let parts: Vec<_> = session.token.expose_secret().split(' ').collect();
        // The address of the prices comes last, where the sign-in gave one.
        let ([base, sid, key, token] | [base, sid, key, token, _]) = parts[..] else {
            return Err(ReadError::SignInNeeded);
        };
        let base = self.home(base).ok_or(ReadError::SignInNeeded)?;
        Ok(Session {
            base,
            sid,
            key,
            token,
        })
    }

    async fn read(
        &self,
        session: &BrokerSession,
        path: &str,
        form: Option<&Value>,
    ) -> Result<Value, Failed> {
        let session = self.open(session).map_err(|_| Failed::signed_out())?;
        let headers = [("sid", session.sid), ("auth", session.token)];
        let carried = form.map_or(Carried::Nothing, Carried::Form);
        let url = format!("{}{path}", session.base);
        self.client.ask(&url, &headers, carried).await
    }

    /// The rows of a list, none when Kotak has no data.
    async fn list(&self, session: &BrokerSession, path: &str) -> Result<Vec<Value>, ReadError> {
        match self.read(session, path, None).await {
            Ok(answer) => rows(answer).ok_or(ReadError::Unreadable),
            Err(Failed::NoData) => Ok(Vec::new()),
            Err(failed) => Err(failed.read_error()),
        }
    }

    async fn day(&self, session: &BrokerSession) -> Result<Book<OrderRow>, ReadError> {
        let rows = self.list(session, ORDERS_PATH).await?;
        Ok(row::book(&rows, reads::order))
    }

    /// One step of the sign-in: the `data` of its answer, with a token and a
    /// session id in it.
    async fn step(
        &self,
        path: &str,
        headers: &[(&'static str, &str)],
        body: &Value,
    ) -> Result<(Value, String, String), SignInError> {
        let url = format!("{}{path}", self.login);
        let mut answer = self
            .client
            .ask(&url, headers, Carried::Json(body))
            .await
            .map_err(refused)?;
        let data = answer["data"].take();
        if let Some(status) = text(&data, "status").filter(|status| status != "success") {
            return Err(SignInError::Refused {
                broker_code: status,
            });
        }
        let part = |name| {
            text(&data, name)
                .filter(|part| is_word(part))
                .ok_or(SignInError::Unknown)
        };
        let (token, sid) = (part("token")?, part("sid")?);
        Ok((data, token, sid))
    }

    async fn sign_in(
        &self,
        given: &Given,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let key = required(given, "access_token")?;
        let mobile = required(given, "mobile_number")?;
        let ucc = required(given, "ucc")?;
        let totp = required(given, "totp")?;
        let mpin = required(given, "mpin")?;
        if !is_word(key) {
            return Err(SignInError::BadToken);
        }
        // Kotak wants the country's code; ten digits are an Indian number.
        let indian = mobile.len() == 10 && mobile.bytes().all(|byte| byte.is_ascii_digit());
        let mobile = if indian {
            format!("+91{mobile}")
        } else {
            mobile.to_owned()
        };

        let who = json!({"mobileNumber": mobile, "ucc": ucc, "totp": totp});
        let app = [("authorization", key), ("neo-fin-key", FIN_KEY)];
        let (_, view, sid) = self.step(LOGIN_PATH, &app, &who).await?;
        let headers = [app[0], app[1], ("sid", &sid), ("auth", &view)];
        let pin = json!({"mpin": mpin});
        let (data, token, sid) = self.step(VALIDATE_PATH, &headers, &pin).await?;

        let base = text(&data, "baseUrl").ok_or(SignInError::Unknown)?;
        let base = self.home(&base).ok_or(SignInError::Unknown)?;
        let mut session = format!("{base} {sid} {key} {token}");
        if let Some(feed) = text(&data, "feedUrl").and_then(|feed| prices_at(&feed)) {
            session = format!("{session} {feed}");
        }
        let longest = now + LONGEST;
        Ok(BrokerSession {
            user_id: text(&data, "ucc").unwrap_or_else(|| ucc.to_owned()),
            expires_at: ends(&token)
                .filter(|at| *at > now)
                .map_or(longest, |at| at.min(longest)),
            token: AccessToken::new(session),
            read_only: false,
        })
    }
}

/// The address of an account's prices, when it is at one of Kotak's own
/// sites: the token goes there.
fn prices_at(feed: &str) -> Option<String> {
    let (_, rest) = feed.split_once("://")?;
    let url = Url::parse(&format!("https://{rest}")).ok()?;
    let plain = url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none();
    let ours = url.host_str()?.ends_with(HOME) && plain && is_word(rest);
    ours.then(|| format!("wss://{rest}"))
}

impl BrokerSignIn for KotakNeoAccount {
    fn broker(&self) -> Broker {
        Broker::KotakNeo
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
            match way {
                "totp" => self.sign_in(given, now).await.map(Step::Done),
                _ => Err(SignInError::UnknownWay),
            }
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

impl AccountReads for KotakNeoAccount {
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError> {
        Box::pin(async move {
            let every = json!({"seg": "ALL", "exch": "ALL", "prod": "ALL"});
            let answer = self
                .read(session, FUNDS_PATH, Some(&every))
                .await
                .map_err(|failed| failed.read_error())?;
            reads::funds(&answer).map_err(|_| ReadError::Unreadable)
        })
    }

    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError> {
        Box::pin(async move {
            let rows = self.list(session, HOLDINGS_PATH).await?;
            Ok(row::book(&rows, reads::holding))
        })
    }

    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError> {
        Box::pin(async move {
            let rows = self.list(session, POSITIONS_PATH).await?;
            Ok(row::book(&rows, reads::position))
        })
    }

    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError> {
        Box::pin(self.day(session))
    }

    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError> {
        Box::pin(async move {
            let day = self.day(session).await?;
            let rows = self.list(session, TRADES_PATH).await?;
            let orders: BTreeMap<_, _> = day
                .rows
                .iter()
                .map(|order| (order.order_id.as_str(), order))
                .collect();
            let mut book = row::book(&rows, |row| reads::trade(row, &orders));
            let missing = |field| Unread { row: None, field };
            // An order that could not be read may have fills too.
            if !day.is_whole() {
                book.unread.push(missing("orders"));
            }
            if book.rows.len() < rows.len() {
                return Ok(book);
            }
            let mut found = BTreeSet::new();
            for order in &day.rows {
                let listed = book
                    .rows
                    .iter()
                    .filter(|fill| fill.order_id == order.order_id)
                    .fold(Decimal::ZERO, |sum, fill| sum.saturating_add(fill.quantity));
                match listed.cmp(&order.filled) {
                    Ordering::Less => found.insert("trades"),
                    // Kotak does not say that a fill's quantity is its own
                    // and not all the order had by then.
                    Ordering::Greater => found.insert("fldQty"),
                    Ordering::Equal => false,
                };
            }
            book.unread.extend(found.into_iter().map(missing));
            Ok(book)
        })
    }
}

impl MarketReads for KotakNeoAccount {
    /// Live prices come only from Upstox so far.
    fn index_contracts<'a>(
        &'a self,
        _session: &'a BrokerSession,
        _underlying: &'a str,
        _today: Date,
    ) -> Call<'a, IndexContracts, ReadError> {
        Box::pin(async { Err(ReadError::Unsupported) })
    }
}

/// Its API has no way to approve a sale.
impl crate::approval::SellApproval for KotakNeoAccount {}

impl crate::kept::KeptReads for KotakNeoAccount {}
impl crate::loss_exit::LossExits for KotakNeoAccount {}

impl OrderNews for KotakNeoAccount {
    fn listen<'a>(&'a self, session: &'a BrokerSession, bell: Bell) -> Call<'a, (), ReadError> {
        Box::pin(async move {
            let Session {
                base, sid, token, ..
            } = self.open(session)?;
            let at = format!("{}/realtime", socket_of(base));
            // Not JSON: Kotak wants the names and values bare.
            let hello = format!("{{type:cn,Authorization:{token},Sid:{sid},src:WEB}}");
            hear(at, hello, about_an_order, bell).await
        })
    }
}

/// Kotak tells of positions on the same connection.
fn about_an_order(text: &str) -> bool {
    serde_json::from_str::<Value>(text)
        .is_ok_and(|said| said.get("type").and_then(Value::as_str) == Some("order"))
}

impl OrderReads for KotakNeoAccount {
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, Price>, ReadError> {
        Box::pin(async move {
            let mut asked = BTreeSet::new();
            for key in instruments {
                if !reads::has_price(key) {
                    return Err(ReadError::Unsupported);
                }
                asked.insert(key.as_str());
            }
            let session = self.open(session)?;
            let asked: Vec<_> = asked.into_iter().collect();
            let mut prices = BTreeMap::new();
            for some in asked.chunks(MOST_PRICES) {
                let names: Vec<_> = some.iter().map(|key| encode(key)).collect();
                let url = format!("{}{PRICE_PATH}{}/all", session.base, names.join(","));
                // The app's key alone reads prices.
                let answer = self
                    .client
                    .ask(&url, &[("authorization", session.key)], Carried::Nothing)
                    .await
                    .map_err(|failed| failed.read_error())?;
                for quote in answer.as_array().ok_or(ReadError::Unreadable)? {
                    let (key, last, previous_close) = quote
                        .as_object()
                        .ok_or("row")
                        .and_then(|quote| reads::quote(Row::new(quote)))
                        .map_err(|_| ReadError::Unreadable)?;
                    if let Some(last) = last.filter(|_| some.contains(&key.as_str())) {
                        let price = Price {
                            last,
                            previous_close,
                        };
                        prices.insert(key, price);
                    }
                }
            }
            Ok(prices)
        })
    }

    /// Kotak gives no Greeks.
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

    /// The margin the order adds. Kotak does not say if a commodity's
    /// quantity is in lots or units, so one is not asked about.
    fn margin<'a>(
        &'a self,
        session: &'a BrokerSession,
        order: &'a MarginFor,
    ) -> Call<'a, Decimal, ReadError> {
        Box::pin(async move {
            let (segment, exchange, token) =
                reads::instrument(&order.instrument).ok_or(ReadError::Unsupported)?;
            if !matches!(
                exchange,
                Exchange::Nse | Exchange::Bse | Exchange::Nfo | Exchange::Bfo
            ) {
                return Err(ReadError::Unsupported);
            }
            let kind = if order.price.is_some() {
                OrderType::Limit
            } else {
                OrderType::Market
            };
            let asked = json!({
                "exSeg": segment,
                "prc": json_number(order.price.unwrap_or_default()),
                "prcTp": to_kotakneo_order_type(kind),
                "prod": to_kotakneo_product(order.product),
                "qty": order.units.to_string(),
                "tok": token,
                "trnsTp": to_kotakneo_side(order.side),
                "trgPrc": "0",
                "brkName": "KOTAK",
                "brnchId": "ONLINE",
            });
            let answer = self
                .read(session, MARGIN_PATH, Some(&asked))
                .await
                .map_err(|failed| failed.read_error())?;
            reads::whole(&answer)
                .and_then(|answer| answer.needed("ordMrgn"))
                .map_err(|_| ReadError::Unreadable)
        })
    }
}
