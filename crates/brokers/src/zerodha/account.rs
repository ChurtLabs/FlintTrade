//! Signing in to Zerodha and reading the account.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade, Unread};
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::zerodha::{from_zerodha_key, zerodha_error_kind};
use kiteconnect::{ApiSecret, CloseReason, Error, KiteConnect, Request, TickerEvent};
use reqwest::Url;
use rust_decimal::Decimal;
use serde_json::{Number, Value, json};
use time::{Date, OffsetDateTime, Time};

use super::adapter::TRIGGERS_PATH;
use super::reads;
use crate::account::{
    AccountReads, BasketMargin, Call, IndexContracts, MarginFor, MarketReads, OrderReads, ReadError,
};
use crate::approval::{ApprovalPage, ApprovalWay, Approvals, SellApproval, ToApprove};
use crate::kept::{self, Kept, KeptReads};
use crate::news::{Bell, OrderNews, socket_of};
use crate::number::json_number;
use crate::secret::AccessToken;
use crate::signin::{
    self, BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, required,
};
use crate::transport::encode_query;

const FUNDS_PATH: &str = "/user/margins";
const HOLDINGS_PATH: &str = "/portfolio/holdings";
const POSITIONS_PATH: &str = "/portfolio/positions";
const ORDERS_PATH: &str = "/orders";
const TRADES_PATH: &str = "/trades";
const APPROVAL_PATH: &str = "/portfolio/holdings/authorise";
const PRICE_PATH: &str = "/quote/ohlc";
const MARGIN_PATH: &str = "/margins/orders";
const BASKET_MARGIN_PATH: &str = "/margins/basket";
/// Orders in one question of the second. Kite names no most.
const MOST_LEGS: usize = 20;

/// Where a person approves a sale: then the app's key and the request's id.
const APPROVAL_PAGE: &str = "https://kite.zerodha.com/connect/portfolio/authorise/holdings";

/// How long one call may take.
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// Kite ends every session at six in the morning in India.
const DAY_ENDS: Time = time::macros::time!(06:00);
/// The most instruments in one price question.
const MOST_PRICES: usize = 1_000;

const WAYS: &[Way] = &[Way {
    code: "browser",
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
    ],
}];

/// Zerodha's sign-in and account reads.
///
/// One way in: Kite's own page, with the person's Kite Connect app. The page
/// sends them back to the address registered with that app, not to one named
/// here.
///
/// Kite takes the app's key with the access token on every request, so a
/// [`BrokerSession`]'s token is the two joined by a `:`.
#[derive(Debug, Clone)]
pub struct ZerodhaAccount {
    base: String,
    /// Where order news comes from, when not from Kite's own address.
    news: Option<String>,
    limit: Duration,
    /// One client for each app's key, so its connections are used again.
    clients: Arc<Mutex<HashMap<String, KiteConnect>>>,
}

impl Default for ZerodhaAccount {
    fn default() -> Self {
        let mut live = Self::new(kiteconnect::DEFAULT_BASE_URL);
        live.news = None;
        live
    }
}

fn read_error(error: &Error) -> ReadError {
    match error {
        Error::Api(refused) if refused.is_session_expired() => ReadError::SignInNeeded,
        Error::Api(refused) if refused.status == 429 => ReadError::TooFast,
        Error::Api(refused) => {
            ReadError::Broker(zerodha_error_kind(refused.status, refused.kind.as_str()))
        }
        Error::Http { status: 429, .. } => ReadError::TooFast,
        Error::Http { status, .. } | Error::Blocked { status, .. } => {
            ReadError::Broker(zerodha_error_kind(*status, ""))
        }
        Error::Decode { .. } => ReadError::Unreadable,
        Error::InvalidInput(_) | Error::NoAccessToken => ReadError::SignInNeeded,
        _ => ReadError::NoAnswer,
    }
}

/// Only an answer that says no is a refusal: after any other, Kite may have
/// signed the person in.
fn sign_in_error(error: &Error) -> SignInError {
    match error {
        Error::Api(refused) if (400..500).contains(&refused.status) && refused.status != 408 => {
            SignInError::Refused {
                broker_code: refused.kind.as_str().to_owned(),
            }
        }
        Error::Blocked { status, .. } => SignInError::Refused {
            broker_code: status.to_string(),
        },
        _ => SignInError::Unknown,
    }
}

impl ZerodhaAccount {
    /// Over the address `base`.
    #[must_use]
    pub fn new(base: &str) -> Self {
        Self {
            base: base.to_owned(),
            news: Some(socket_of(base)),
            limit: CALL_LIMIT,
            clients: Arc::default(),
        }
    }

    /// The same, giving each call up after `limit`.
    #[must_use]
    pub fn within(self, limit: Duration) -> Self {
        Self {
            limit,
            clients: Arc::default(),
            ..self
        }
    }

    /// The client of the app with `api_key`, with no session.
    fn client(&self, api_key: &str) -> Result<KiteConnect, Error> {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(client) = clients.get(api_key) {
            return Ok(client.clone());
        }
        let client = KiteConnect::builder(api_key)
            .base_url(&self.base)
            .timeout(self.limit)
            .build()?;
        clients.insert(api_key.to_owned(), client.clone());
        Ok(client)
    }

    /// Kite's `data` for `request`, which must change nothing at Zerodha.
    async fn ask(&self, session: &BrokerSession, request: Request) -> Result<Value, ReadError> {
        let ask = async { self.wire(&session.token)?.call(request).raw().await };
        ask.await.map_err(|error| read_error(&error))
    }

    /// The SDK's client for a session's token, to read with or to write
    /// orders through a [`ZerodhaAdapter`](super::ZerodhaAdapter).
    ///
    /// # Errors
    ///
    /// The SDK's, for a token it will not send. Nothing has been sent.
    pub fn wire(&self, token: &AccessToken) -> Result<KiteConnect, Error> {
        let (api_key, token) = token
            .expose_secret()
            .split_once(':')
            .ok_or(Error::NoAccessToken)?;
        let mut client = self.client(api_key)?;
        client.set_access_token(kiteconnect::AccessToken::new(token)?);
        Ok(client)
    }

    /// Exchanges the single-use request token for the day's session.
    async fn exchange(
        &self,
        given: &Given,
        code: &str,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let api_key = required(given, "api_key")?;
        let secret = ApiSecret::new(required(given, "api_secret")?)
            .map_err(|_| SignInError::Missing("api_secret"))?;
        let client = self
            .client(api_key)
            .map_err(|_| SignInError::Missing("api_key"))?;
        let answer = client
            .generate_session(code, &secret)
            .raw()
            .await
            .map_err(|error| sign_in_error(&error))?;
        // From here on the token is spent, so a bad answer is an unknown one.
        let text = |name: &str| {
            answer
                .get(name)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .ok_or(SignInError::Unknown)
        };
        Ok(BrokerSession {
            user_id: text("user_id")?.to_owned(),
            token: AccessToken::new(format!("{api_key}:{}", text("access_token")?)),
            read_only: false,
            expires_at: signin::next(DAY_ENDS, now),
        })
    }
}

impl BrokerSignIn for ZerodhaAccount {
    fn broker(&self) -> Broker {
        Broker::Zerodha
    }

    fn ways(&self) -> &'static [Way] {
        WAYS
    }

    fn begin<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        _redirect: &'a str,
        state: &'a str,
        _now: OffsetDateTime,
    ) -> Call<'a, Step, SignInError> {
        Box::pin(async move {
            if way != "browser" {
                return Err(SignInError::UnknownWay);
            }
            // Asked for now, not after the person has signed in.
            required(given, "api_secret")?;
            let client = self
                .client(required(given, "api_key")?)
                .map_err(|_| SignInError::Missing("api_key"))?;
            // Kite adds these to the address it sends the person back to.
            let back = encode_query(&[("state", state.to_owned())]);
            let back = encode_query(&[("redirect_params", back)]);
            Ok(Step::Open {
                url: format!("{}&{back}", client.login_url()),
            })
        })
    }

    fn finish<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        _redirect: &'a str,
        returned: &'a [(String, String)],
        now: OffsetDateTime,
    ) -> Call<'a, BrokerSession, SignInError> {
        Box::pin(async move {
            if way != "browser" {
                return Err(SignInError::UnknownWay);
            }
            let code = returned
                .iter()
                .find(|(name, code)| name == "request_token" && !code.trim().is_empty())
                .map(|(_, code)| code.trim())
                .ok_or(SignInError::Cancelled)?;
            self.exchange(given, code, now).await
        })
    }
}

impl AccountReads for ZerodhaAccount {
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError> {
        Box::pin(async move { reads::funds(&self.ask(session, Request::get(FUNDS_PATH)).await?) })
    }

    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError> {
        Box::pin(async move {
            let data = self.ask(session, Request::get(HOLDINGS_PATH)).await?;
            reads::book(Some(&data), reads::holding)
        })
    }

    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError> {
        Box::pin(async move {
            let data = self.ask(session, Request::get(POSITIONS_PATH)).await?;
            let mut book = reads::book(data.get("net"), reads::position)?;
            // Margin-funded shares carried from an earlier day are with the
            // holdings.
            let funded = self
                .ask(session, Request::get(HOLDINGS_PATH))
                .await
                .and_then(|data| reads::book(Some(&data), reads::mtf));
            match funded {
                Ok(funded) if funded.is_whole() => {
                    book.rows.extend(funded.rows.into_iter().flatten());
                }
                Err(ReadError::SignInNeeded) => return Err(ReadError::SignInNeeded),
                Ok(_) | Err(_) => book.unread.push(Unread {
                    row: None,
                    field: "mtf_positions",
                }),
            }
            Ok(book)
        })
    }

    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError> {
        Box::pin(async move {
            let data = self.ask(session, Request::get(ORDERS_PATH)).await?;
            reads::book(Some(&data), reads::order)
        })
    }

    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError> {
        Box::pin(async move {
            let data = self.ask(session, Request::get(TRADES_PATH)).await?;
            reads::book(Some(&data), reads::trade)
        })
    }
}

impl SellApproval for ZerodhaAccount {
    fn approvals<'a>(
        &'a self,
        session: &'a BrokerSession,
        today: Date,
    ) -> Call<'a, Approvals, ReadError> {
        Box::pin(async move {
            let data = self.ask(session, Request::get(HOLDINGS_PATH)).await?;
            Ok(Approvals {
                // Kite does not say when a DDPI makes it needless.
                needed: None,
                way: ApprovalWay::Page,
                pin: false,
                shares: Some(reads::book(Some(&data), |row| reads::approved(row, today))?),
            })
        })
    }

    fn approval_page<'a>(
        &'a self,
        session: &'a BrokerSession,
        shares: &'a [ToApprove],
    ) -> Call<'a, ApprovalPage, ReadError> {
        Box::pin(async move {
            let form = shares.iter().flat_map(|share| {
                [
                    ("isin", share.isin.clone()),
                    ("quantity", share.units.to_string()),
                ]
            });
            let data = self
                .ask(session, Request::post(APPROVAL_PATH).form(form))
                .await?;
            let (api_key, _) =
                (session.token.expose_secret().split_once(':')).ok_or(ReadError::SignInNeeded)?;
            let id = data.get("request_id").and_then(Value::as_str);
            let plain = |text: &str| {
                !text.is_empty()
                    && (text.bytes()).all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            };
            let id = id.filter(|id| plain(id)).ok_or(ReadError::Unreadable)?;
            Ok(ApprovalPage::Url(format!("{APPROVAL_PAGE}/{api_key}/{id}")))
        })
    }
}

impl crate::loss_exit::LossExits for ZerodhaAccount {}

impl KeptReads for ZerodhaAccount {
    fn kept<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Kept>, ReadError> {
        Box::pin(async move {
            let data = self.ask(session, Request::get(TRIGGERS_PATH)).await?;
            Ok(kept::flat(reads::book(Some(&data), reads::kept)?))
        })
    }
}

impl MarketReads for ZerodhaAccount {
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

impl OrderNews for ZerodhaAccount {
    fn listen<'a>(&'a self, session: &'a BrokerSession, bell: Bell) -> Call<'a, (), ReadError> {
        Box::pin(async move {
            let mut ticker = self
                .wire(&session.token)
                .map_err(|error| read_error(&error))?
                .ticker();
            if let Some(news) = &self.news {
                ticker = ticker.url(Url::parse(news).map_err(|_| ReadError::NoAnswer)?);
            }
            // The SDK opens the connection again when it is lost, and closes
            // it once both of these are gone.
            let (_open, mut events) = ticker.spawn().map_err(|error| read_error(&error))?;
            while let Some(event) = events.recv().await {
                match event {
                    TickerEvent::Connected
                    | TickerEvent::OrderUpdate(_)
                    | TickerEvent::InvalidOrderUpdate { .. } => bell.ring(),
                    TickerEvent::Closed(CloseReason::AuthRejected(_)) => {
                        return Err(ReadError::SignInNeeded);
                    }
                    _ => {}
                }
            }
            Err(ReadError::NoAnswer)
        })
    }
}

/// `order` as Kite's margin calculators take it.
fn margin_order(order: &MarginFor) -> Result<Value, ReadError> {
    let (exchange, symbol) =
        from_zerodha_key(&order.instrument).map_err(|_| ReadError::Unsupported)?;
    let mut asked = json!({
        "exchange": exchange.code(),
        "tradingsymbol": symbol,
        "transaction_type": order.side.code(),
        "variety": "regular",
        "product": order.product.code(),
        "order_type": if order.price.is_some() { "LIMIT" } else { "MARKET" },
        "quantity": order.units,
    });
    if let Some(price) = order.price {
        let price: Number = json_number(price)
            .parse()
            .map_err(|_| ReadError::Unsupported)?;
        asked["price"] = Value::Number(price);
    }
    Ok(asked)
}

impl OrderReads for ZerodhaAccount {
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, Price>, ReadError> {
        Box::pin(async move {
            let mut prices = BTreeMap::new();
            for some in instruments.chunks(MOST_PRICES) {
                let asked = some.iter().map(|key| ("i", key.as_str()));
                let data = self
                    .ask(session, Request::get(PRICE_PATH).query(asked))
                    .await?;
                let quotes = data.as_object().ok_or(ReadError::Unreadable)?;
                for key in some {
                    // Kite leaves out an instrument it has no price for.
                    if let Some(quote) = quotes.get(key) {
                        let price = reads::price(quote).map_err(|_| ReadError::Unreadable)?;
                        prices.insert(key.clone(), price);
                    }
                }
            }
            Ok(prices)
        })
    }

    /// Kite gives no Greeks.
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
            let asked = margin_order(order)?;
            let data = self
                .ask(session, Request::post(MARGIN_PATH).json(json!([asked])))
                .await?;
            reads::margin(&data).ok_or(ReadError::Unreadable)
        })
    }

    fn most_in_basket(&self) -> usize {
        MOST_LEGS
    }

    fn basket_margin<'a>(
        &'a self,
        session: &'a BrokerSession,
        orders: &'a [MarginFor],
    ) -> Call<'a, BasketMargin, ReadError> {
        Box::pin(async move {
            let asked: Vec<Value> = orders.iter().map(margin_order).collect::<Result<_, _>>()?;
            // Kite counts what the account holds unless it is told not to.
            let request = Request::post(BASKET_MARGIN_PATH)
                .query([("consider_positions", "false")])
                .json(json!(asked));
            let data = self.ask(session, request).await?;
            reads::basket_margin(&data).ok_or(ReadError::Unreadable)
        })
    }
}
