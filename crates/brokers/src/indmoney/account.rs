//! Signing in to INDmoney and reading the account.

use std::collections::{BTreeMap, BTreeSet};

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade, Unread};
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::indmoney::{to_indmoney_product, to_indmoney_side};
use reqwest::header::{AUTHORIZATION, HeaderValue};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use time::macros::time;
use time::{Date, Duration, OffsetDateTime, Time};
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use super::client::{CALL_LIMIT, Client, Failed, IndMoneyWire};
use super::reads;
use crate::account::{
    AccountReads, Call, IndexContracts, MarginFor, MarketReads, OrderReads, ReadError,
};
use crate::approval::{self, Approvals, SellApproval};
use crate::news::{Bell, OrderNews, hear, socket_of};
use crate::number::json_number;
use crate::row;
use crate::secret::AccessToken;
use crate::signin::{
    BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, next, required,
};

const API: &str = "https://api.indstocks.com";
/// Where tokens are made.
const TOKENS: &str = "https://api.indmoney.com";
/// Where INDmoney says that an order changed.
const NEWS: &str = "wss://ws-order-updates.indstocks.com";
const NEWS_PATH: &str = "/api/v1/ws/trades";

const TOKEN_PATH: &str = "/generate/token";
const USER_PATH: &str = "/user/profile";
const FUNDS_PATH: &str = "/funds";
const HOLDINGS_PATH: &str = "/portfolio/holdings";
pub(super) const POSITIONS_PATH: &str = "/portfolio/positions";
pub(super) const ORDERS_PATH: &str = "/order-book";
const TRADES_PATH: &str = "/trade-book";
const PRICE_PATH: &str = "/market/quotes/full";
const MARGIN_PATH: &str = "/margin";

/// Every token ends at this time in India.
const TOKENS_END: Time = time!(07:00);
/// The longest a token lasts: one made at three in the morning, until seven
/// the next day.
const LONGEST: Duration = Duration::hours(28);
const SEGMENTS: [&str; 3] = ["EQUITY", "DERIVATIVE", "COMMODITY"];
/// The most prices INDmoney gives at once.
const MOST_PRICES: usize = 1000;

const WAYS: &[Way] = &[
    Way {
        code: "totp",
        fields: &[
            Field {
                name: "client_id",
                hidden: false,
                once: false,
            },
            // The PIN opens the whole INDmoney account, and the code beside
            // it has to be typed each day anyway, so it is not kept.
            Field {
                name: "mpin",
                hidden: true,
                once: true,
            },
            Field {
                name: "totp",
                hidden: true,
                once: true,
            },
        ],
    },
    Way {
        code: "token",
        fields: &[Field {
            name: "access_token",
            hidden: true,
            once: false,
        }],
    },
];

/// INDmoney's sign-in and account reads.
///
/// Two ways in, neither with a page to open: the client id with the PIN and
/// a one-time code, which ends any token made that way before; or a token
/// made on INDmoney's site and pasted. Every token ends at seven in the
/// morning.
#[derive(Debug, Clone)]
pub struct IndMoneyAccount {
    client: Client,
    base: String,
    tokens: String,
    news: String,
}

fn refused(failed: Failed) -> SignInError {
    SignInError::Refused {
        broker_code: failed.code(),
    }
}

fn text(answer: &Value, name: &str) -> Option<String> {
    let text = answer.get(name)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// When a new token ends. What INDmoney calls `expires_in` is the moment
/// itself; one that no token of its could have gives way to the next seven
/// in the morning.
fn ends(answer: &Value, now: OffsetDateTime) -> OffsetDateTime {
    answer["expires_in"]
        .as_i64()
        .and_then(|at| OffsetDateTime::from_unix_timestamp(at).ok())
        .filter(|at| *at > now && *at - now <= LONGEST)
        .unwrap_or_else(|| next(TOKENS_END, now))
}

impl IndMoneyAccount {
    /// Over the address `base`, with tokens made at `tokens`.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn new(base: &str, tokens: &str) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Client::new(CALL_LIMIT)?,
            base: base.to_owned(),
            tokens: tokens.to_owned(),
            news: socket_of(base),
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

    /// A session's calls, to write orders through an
    /// [`IndMoneyAdapter`](super::IndMoneyAdapter).
    #[must_use]
    pub fn wire(&self, session: &BrokerSession) -> IndMoneyWire {
        IndMoneyWire {
            client: self.client.clone(),
            base: self.base.clone(),
            token: AccessToken::new(session.token.expose_secret().to_owned()),
        }
    }

    /// Over INDmoney's own addresses.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn live() -> Result<Self, reqwest::Error> {
        Ok(Self {
            news: NEWS.to_owned(),
            ..Self::new(API, TOKENS)?
        })
    }

    async fn read(
        &self,
        session: &BrokerSession,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value, ReadError> {
        self.client
            .data(&self.base, path, query, session.token.expose_secret(), body)
            .await
            .map_err(|failed| failed.read_error())
    }

    async fn list(
        &self,
        session: &BrokerSession,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<Value>, ReadError> {
        reads::list(self.read(session, path, query, None).await?).ok_or(ReadError::Unreadable)
    }

    async fn day(&self, session: &BrokerSession) -> Result<Book<OrderRow>, ReadError> {
        let rows = self.list(session, ORDERS_PATH, &[]).await?;
        Ok(row::book(&rows, reads::order))
    }

    /// The user INDmoney knows the holder of `token` as.
    async fn whose(&self, token: &AccessToken) -> Result<String, Failed> {
        let user = self
            .client
            .data(&self.base, USER_PATH, &[], token.expose_secret(), None)
            .await?;
        text(&user, "user_id").ok_or(Failed::Unreadable)
    }

    /// Asks for a new token with the PIN and a one-time code.
    async fn mint(&self, given: &Given, now: OffsetDateTime) -> Result<BrokerSession, SignInError> {
        let id = required(given, "client_id")?;
        let codes = json!({"mpin": required(given, "mpin")?, "totp": required(given, "totp")?});
        let url = format!("{}{TOKEN_PATH}", self.tokens);
        let answer = self
            .client
            .mint(&url, id, &codes)
            .await
            .map_err(|failed| match failed {
                Failed::Refused { status, .. } if status < 500 && status != 408 => refused(failed),
                _ => SignInError::Unknown,
            })?;
        // From here on INDmoney has made a token, so a bad answer is an
        // unknown one.
        let token = text(&answer, "token")
            .map(AccessToken::new)
            .ok_or(SignInError::Unknown)?;
        Ok(BrokerSession {
            user_id: self.whose(&token).await.map_err(|_| SignInError::Unknown)?,
            token,
            read_only: false,
            expires_at: ends(&answer, now),
        })
    }

    /// Signs in with a pasted token by asking INDmoney whose it is.
    async fn paste(
        &self,
        given: &Given,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let token = AccessToken::new(required(given, "access_token")?.to_owned());
        let user_id = self
            .whose(&token)
            .await
            .map_err(|failed| match failed.read_error() {
                ReadError::SignInNeeded => SignInError::BadToken,
                _ => refused(failed),
            })?;
        Ok(BrokerSession {
            user_id,
            token,
            read_only: false,
            expires_at: next(TOKENS_END, now),
        })
    }
}

impl BrokerSignIn for IndMoneyAccount {
    fn broker(&self) -> Broker {
        Broker::IndMoney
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
            let session = match way {
                "totp" => self.mint(given, now).await,
                "token" => self.paste(given, now).await,
                _ => Err(SignInError::UnknownWay),
            };
            session.map(Step::Done)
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

impl AccountReads for IndMoneyAccount {
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError> {
        Box::pin(async move {
            let answer = self.read(session, FUNDS_PATH, &[], None).await?;
            reads::funds(&answer).map_err(|_| ReadError::Unreadable)
        })
    }

    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError> {
        Box::pin(async move {
            let rows = self.list(session, HOLDINGS_PATH, &[]).await?;
            Ok(row::book(&rows, reads::holding))
        })
    }

    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError> {
        Box::pin(async move {
            let rows = self.list(session, POSITIONS_PATH, &[]).await?;
            Ok(row::book(&rows, reads::position))
        })
    }

    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError> {
        Box::pin(self.day(session))
    }

    /// INDmoney lists fills by segment, so each one an order filled in is
    /// asked about.
    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError> {
        Box::pin(async move {
            let day = self.day(session).await?;
            let mut orders = reads::ByExchangeId::new();
            let mut filled = Vec::new();
            for order in &day.rows {
                let (_, segment) = reads::market(order.exchange).ok_or(ReadError::Unreadable)?;
                if let Some(id) = &order.exchange_order_id {
                    orders.entry((segment, id)).or_default().push(order);
                }
                if !order.filled.is_zero() {
                    filled.push((segment, order));
                }
            }
            let mut rows = Vec::new();
            for segment in SEGMENTS {
                if !filled.iter().any(|(other, _)| *other == segment) {
                    continue;
                }
                let query = [("segment", segment.to_owned())];
                let mut some = self.list(session, TRADES_PATH, &query).await?;
                for fill in some.iter_mut().filter_map(Value::as_object_mut) {
                    fill.insert("segment".to_owned(), json!(segment));
                }
                rows.append(&mut some);
            }
            let mut book = row::book(&rows, |row| reads::trade(row, &orders));
            let missing = |field| Unread { row: None, field };
            // An order that could not be read may have fills too.
            if !day.is_whole() {
                book.unread.push(missing("orders"));
            }
            let short = filled.iter().any(|(_, order)| {
                let listed = book
                    .rows
                    .iter()
                    .filter(|fill| fill.order_id == order.order_id)
                    .fold(Decimal::ZERO, |sum, fill| sum.saturating_add(fill.quantity));
                listed < order.filled
            });
            if book.rows.len() == rows.len() && short {
                book.unread.push(missing("trades"));
            }
            Ok(book)
        })
    }
}

impl MarketReads for IndMoneyAccount {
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

/// Approving a sale is for INDmoney's own app; its API says whether a DDPI
/// makes it needless.
impl crate::kept::KeptReads for IndMoneyAccount {}
impl crate::loss_exit::LossExits for IndMoneyAccount {}

impl SellApproval for IndMoneyAccount {
    fn approvals<'a>(
        &'a self,
        session: &'a BrokerSession,
        _today: Date,
    ) -> Call<'a, Approvals, ReadError> {
        Box::pin(async move {
            let user = self.read(session, USER_PATH, &[], None).await?;
            let ddpi = user.get("is_ddpi_active").and_then(Value::as_bool);
            Ok(Approvals {
                needed: approval::needed(&[ddpi]),
                ..Approvals::default()
            })
        })
    }
}

impl OrderNews for IndMoneyAccount {
    fn listen<'a>(&'a self, session: &'a BrokerSession, bell: Bell) -> Call<'a, (), ReadError> {
        Box::pin(async move {
            let mut request = format!("{}{NEWS_PATH}", self.news)
                .into_client_request()
                .map_err(|_| ReadError::NoAnswer)?;
            // The token alone, with no word before it.
            let mut token = HeaderValue::from_str(session.token.expose_secret())
                .map_err(|_| ReadError::SignInNeeded)?;
            token.set_sensitive(true);
            request.headers_mut().insert(AUTHORIZATION, token);
            let hello = json!({"action": "subscribe", "mode": "order_update"});
            hear(request, hello.to_string(), about_an_order, bell).await
        })
    }
}

/// INDmoney names what each message is; the order is written into it as a
/// JSON text within the JSON.
fn about_an_order(text: &str) -> bool {
    text.contains("order_update")
}

impl OrderReads for IndMoneyAccount {
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, Price>, ReadError> {
        Box::pin(async move {
            let mut asked = BTreeSet::new();
            for key in instruments {
                reads::scrip(key).ok_or(ReadError::Unsupported)?;
                asked.insert(key.as_str());
            }
            let asked: Vec<_> = asked.into_iter().collect();
            let mut prices = BTreeMap::new();
            for some in asked.chunks(MOST_PRICES) {
                let query = [("scrip-codes", some.join(","))];
                let answer = self.read(session, PRICE_PATH, &query, None).await?;
                for &key in some {
                    // One INDmoney has no price for is not in the answer.
                    let Some(quote) = answer.get(key).filter(|quote| !quote.is_null()) else {
                        continue;
                    };
                    let read = reads::whole(quote).and_then(|quote| {
                        Ok((quote.number("live_price")?, quote.number("prev_close")?))
                    });
                    let (last, close) = read.map_err(|_| ReadError::Unreadable)?;
                    let above = |price: &Decimal| *price > Decimal::ZERO;
                    if let Some(last) = last.filter(above) {
                        let price = Price {
                            last,
                            previous_close: close.filter(above),
                        };
                        prices.insert(key.to_owned(), price);
                    }
                }
            }
            Ok(prices)
        })
    }

    /// INDmoney gives Greeks with a whole option chain, by its underlying
    /// and expiry, which an option's scrip code does not say.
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

    fn margin<'a>(
        &'a self,
        session: &'a BrokerSession,
        order: &'a MarginFor,
    ) -> Call<'a, Decimal, ReadError> {
        Box::pin(async move {
            let (exchange, token) =
                reads::scrip(&order.instrument).ok_or(ReadError::Unsupported)?;
            let (exchange, segment) = reads::market(exchange).ok_or(ReadError::Unsupported)?;
            let asked = json!({
                "segment": segment,
                "exchange": exchange,
                "securityID": token,
                "txnType": to_indmoney_side(order.side),
                "quantity": order.units.to_string(),
                // Zero asks at the live price.
                "price": json_number(order.price.unwrap_or_default()),
                "product": to_indmoney_product(order.product)
                    .map_err(|_| ReadError::Unsupported)?,
            });
            let answer = self.read(session, MARGIN_PATH, &[], Some(&asked)).await?;
            reads::whole(&answer)
                .and_then(|answer| answer.needed("total_margin"))
                .map_err(|_| ReadError::Unreadable)
        })
    }
}
