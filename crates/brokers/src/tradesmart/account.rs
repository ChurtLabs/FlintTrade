//! Signing in to TradeSmart and reading the account.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade, Unread};
use flinttrade_core::accounts::today::{Greek, Price as LastPrice};
use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::tradesmart::{from_tradesmart_key, tradesmart_error_kind};
use flinttrade_core::codes::Exchange;
use rust_decimal::Decimal;
use serde_json::Value;
use time::{Date, OffsetDateTime, Time};
use tradesmart::{
    AsyncTradeSmart, ClientConfig, ClientOptions, Environment, Error, HoldingsOptions,
    OrderMarginParams, Price, build_authorize_url,
};

use super::orders::{product_of, side_of};
use super::reads;
use crate::account::{
    AccountReads, Call, IndexContracts, MarginFor, MarketReads, OrderReads, ReadError,
};
use crate::kept::{Kept, KeptReads};
use crate::row::{self, Row, Stopped};
use crate::secret::AccessToken;
use crate::signin::{
    self, BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, required,
};

/// How long one answer may take.
const CALL_LIMIT: Duration = Duration::from_secs(20);
/// TradeSmart ends every session at six in the morning in India.
const DAY_ENDS: Time = time::macros::time!(06:00);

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

/// TradeSmart's sign-in and account reads.
///
/// One way in: TradeSmart's own page, with the app the person made on its
/// API Dashboard. The page sends them back to the address registered with
/// that app, with a code and nothing else: no `state`
/// ([`BrokerSignIn::returns_state`]).
#[derive(Clone)]
pub struct TradeSmartAccount {
    config: ClientConfig,
    /// One client for each user and the token it carries, so its connections
    /// are used again.
    clients: Arc<Mutex<HashMap<String, (AccessToken, AsyncTradeSmart)>>>,
}

impl std::fmt::Debug for TradeSmartAccount {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TradeSmartAccount")
            .field("base", &self.config.base_url)
            .finish_non_exhaustive()
    }
}

impl Default for TradeSmartAccount {
    fn default() -> Self {
        Self::new(&ClientConfig::default().base_url)
    }
}

fn read_error(error: &Error) -> ReadError {
    match error {
        Error::Authentication(_) => ReadError::SignInNeeded,
        Error::RateLimit(_) => ReadError::TooFast,
        Error::ResponseParse(_) => ReadError::Unreadable,
        Error::RequestValidation(_) => ReadError::Unsupported,
        // The token cannot be sent at all.
        Error::Configuration(_) => ReadError::SignInNeeded,
        other => other.as_api().map_or(ReadError::NoAnswer, |refused| {
            ReadError::Broker(tradesmart_error_kind(refused.http_status))
        }),
    }
}

/// Only an answer that says no is a refusal: after any other, TradeSmart may
/// have signed the person in. The SDK calls both an authentication error;
/// TradeSmart's own words are there only when it answered.
fn sign_in_error(error: &Error) -> SignInError {
    let said_no = error.as_api().is_some_and(|refused| {
        refused.http_status.is_some_and(|status| status < 500)
            && refused
                .emsg
                .as_deref()
                .is_some_and(|said| !said.trim().is_empty())
    });
    if said_no {
        SignInError::Refused {
            broker_code: "Not_Ok".to_owned(),
        }
    } else {
        SignInError::Unknown
    }
}

/// The rows of a list answer.
fn book<T>(
    rows: impl Iterator<Item = Value>,
    read: impl Fn(Row<'_>) -> Result<T, Stopped>,
) -> Book<T> {
    row::book(&rows.collect::<Vec<_>>(), read)
}

impl TradeSmartAccount {
    /// Over the address `base`.
    #[must_use]
    pub fn new(base: &str) -> Self {
        let mut config = ClientConfig::default();
        base.clone_into(&mut config.base_url);
        // Named, so nothing in this computer's settings chooses it.
        config.environment = Some(Environment::Production);
        config.read_timeout = CALL_LIMIT;
        // FlintTrade's callers decide when to ask again.
        config.max_retries = 0;
        Self {
            config,
            clients: Arc::default(),
        }
    }

    /// The same, giving each answer up after `limit`.
    #[must_use]
    pub fn within(mut self, limit: Duration) -> Self {
        self.config.read_timeout = limit;
        self.clients = Arc::default();
        self
    }

    /// The SDK's client for a session, to write orders through a
    /// [`TradeSmartAdapter`](super::TradeSmartAdapter).
    ///
    /// # Errors
    ///
    /// [`ReadError::SignInNeeded`] for a token that cannot be sent. Nothing
    /// has been sent.
    pub fn wire(&self, session: &BrokerSession) -> Result<AsyncTradeSmart, ReadError> {
        self.client(session)
    }

    fn client(&self, session: &BrokerSession) -> Result<AsyncTradeSmart, ReadError> {
        let mut clients = self.clients.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((token, client)) = clients.get(&session.user_id)
            && token.expose_secret() == session.token.expose_secret()
        {
            return Ok(client.clone());
        }
        let options = ClientOptions::default()
            .config(self.config.clone())
            .access_token(session.token.expose_secret());
        let client = AsyncTradeSmart::new(session.user_id.as_str(), options)
            .map_err(|error| read_error(&error))?;
        let token = AccessToken::new(session.token.expose_secret().to_owned());
        clients.insert(session.user_id.clone(), (token, client.clone()));
        Ok(client)
    }

    /// Exchanges the single-use code for the day's session.
    async fn exchange(
        &self,
        given: &Given,
        code: &str,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let api_key = required(given, "api_key")?;
        let options = ClientOptions::default()
            .config(self.config.clone())
            .app_key(api_key)
            .secret_key(tradesmart::Secret::new(required(given, "api_secret")?));
        // Who the person is comes with the answer; this call sends no user.
        let client =
            AsyncTradeSmart::new(api_key, options).map_err(|_| SignInError::Missing("api_key"))?;
        let answer = client
            .generate_session(code)
            .await
            .map_err(|error| sign_in_error(&error))?;
        // From here on the code is spent, so a bad answer is an unknown one.
        let user_id = answer
            .user_id()
            .map(str::trim)
            .filter(|user| !user.is_empty())
            .ok_or(SignInError::Unknown)?;
        Ok(BrokerSession {
            user_id: user_id.to_owned(),
            token: AccessToken::new(answer.value().expose().to_owned()),
            read_only: false,
            expires_at: signin::next(DAY_ENDS, now),
        })
    }

    async fn held(
        &self,
        session: &BrokerSession,
        product: tradesmart::Product,
    ) -> Result<impl Iterator<Item = Value>, ReadError> {
        let rows = self
            .client(session)?
            .holdings(HoldingsOptions::default().product(product))
            .await
            .map_err(|error| read_error(&error))?;
        Ok(rows.into_iter().map(|row| reads::value(row.raw())))
    }

    async fn quote(&self, session: &BrokerSession, key: &str) -> Result<Value, ReadError> {
        let (exchange, token) = from_tradesmart_key(key).map_err(|_| ReadError::Unsupported)?;
        let quote = self
            .client(session)?
            .quote(exchange_of(exchange)?, token)
            .await
            .map_err(|error| read_error(&error))?;
        Ok(reads::value(quote.raw()))
    }
}

pub(super) fn exchange_of(exchange: Exchange) -> Result<tradesmart::Exchange, ReadError> {
    match exchange {
        Exchange::Nse => Ok(tradesmart::Exchange::Nse),
        Exchange::Bse => Ok(tradesmart::Exchange::Bse),
        Exchange::Nfo => Ok(tradesmart::Exchange::Nfo),
        Exchange::Bfo => Ok(tradesmart::Exchange::Bfo),
        Exchange::Cds => Ok(tradesmart::Exchange::Cds),
        Exchange::Bcd => Ok(tradesmart::Exchange::Bcd),
        Exchange::Mcx => Ok(tradesmart::Exchange::Mcx),
        _ => Err(ReadError::Unsupported),
    }
}

impl BrokerSignIn for TradeSmartAccount {
    fn broker(&self) -> Broker {
        Broker::TradeSmart
    }

    fn ways(&self) -> &'static [Way] {
        WAYS
    }

    fn returns_state(&self) -> bool {
        false
    }

    fn begin<'a>(
        &'a self,
        way: &'a str,
        given: &'a Given,
        _redirect: &'a str,
        _state: &'a str,
        _now: OffsetDateTime,
    ) -> Call<'a, Step, SignInError> {
        Box::pin(async move {
            if way != "browser" {
                return Err(SignInError::UnknownWay);
            }
            // Asked for now, not after the person has signed in.
            required(given, "api_secret")?;
            let url = build_authorize_url(&self.config, required(given, "api_key")?)
                .map_err(|_| SignInError::Missing("api_key"))?;
            Ok(Step::Open { url })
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
                .find(|(name, code)| name == "code" && !code.trim().is_empty())
                .map(|(_, code)| code.trim())
                .ok_or(SignInError::Cancelled)?;
            self.exchange(given, code, now).await
        })
    }
}

impl AccountReads for TradeSmartAccount {
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError> {
        Box::pin(async move {
            let limits = self.client(session)?.margins().await;
            let limits = limits.map_err(|error| read_error(&error))?;
            reads::funds(&reads::value(limits.raw()))
        })
    }

    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError> {
        Box::pin(async move {
            let rows = self.held(session, tradesmart::Product::Cnc).await?;
            Ok(book(rows, reads::holding))
        })
    }

    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError> {
        Box::pin(async move {
            let rows = self.client(session)?.positions().await;
            let rows = rows.map_err(|error| read_error(&error))?;
            let mut positions = book(
                rows.iter().map(|row| reads::value(row.raw())),
                reads::position,
            );
            // Margin-funded shares carried from an earlier day are with the
            // holdings.
            let funded = self.held(session, tradesmart::Product::Mtf).await;
            match funded.map(|rows| book(rows, reads::mtf)) {
                Ok(funded) if funded.is_whole() => positions.rows.extend(funded.rows),
                Err(ReadError::SignInNeeded) => return Err(ReadError::SignInNeeded),
                Ok(_) | Err(_) => positions.unread.push(Unread {
                    row: None,
                    field: "mtf_positions",
                }),
            }
            Ok(positions)
        })
    }

    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError> {
        Box::pin(async move {
            let rows = self.client(session)?.orders().await;
            let rows = rows.map_err(|error| read_error(&error))?;
            Ok(book(
                rows.iter().map(|row| reads::value(row.raw())),
                reads::order,
            ))
        })
    }

    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError> {
        Box::pin(async move {
            let rows = self.client(session)?.trades().await;
            let rows = rows.map_err(|error| read_error(&error))?;
            Ok(book(
                rows.iter().map(|row| reads::value(row.raw())),
                reads::trade,
            ))
        })
    }
}

impl MarketReads for TradeSmartAccount {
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
impl crate::approval::SellApproval for TradeSmartAccount {}

impl crate::loss_exit::LossExits for TradeSmartAccount {}

impl KeptReads for TradeSmartAccount {
    fn kept<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Kept>, ReadError> {
        Box::pin(async move {
            let rows = self.client(session)?.pending_gtts().await;
            let rows = rows.map_err(|error| read_error(&error))?;
            Ok(book(
                rows.iter().map(|row| reads::value(row.raw())),
                reads::kept,
            ))
        })
    }
}

impl crate::news::OrderNews for TradeSmartAccount {}

impl OrderReads for TradeSmartAccount {
    /// One question for each instrument: TradeSmart documents no way to ask
    /// for several together, and lets a hundred through a second.
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, LastPrice>, ReadError> {
        Box::pin(async move {
            let mut prices = BTreeMap::new();
            for key in instruments {
                let quote = self.quote(session, key).await?;
                let price = reads::price(&quote).map_err(|_| ReadError::Unreadable)?;
                prices.insert(key.clone(), price);
            }
            Ok(prices)
        })
    }

    /// TradeSmart gives no Greeks.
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
            let (exchange, _) =
                from_tradesmart_key(&order.instrument).map_err(|_| ReadError::Unsupported)?;
            // It asks for the trading symbol, which the quote has. An order
            // at the market is priced at the last trade, never at nothing.
            let quote = self.quote(session, &order.instrument).await?;
            let price = match order.price {
                Some(price) => price,
                None => reads::needed(&quote, "lp")?,
            };
            let asked = OrderMarginParams::new(
                exchange_of(exchange)?,
                reads::text(&quote, "tsym")?,
                order.units,
                product_of(order.product),
                side_of(order.side),
                if order.price.is_some() {
                    tradesmart::OrderType::Limit
                } else {
                    tradesmart::OrderType::Market
                },
            )
            .price(Price::from(price));
            let margin = self.client(session)?.order_margin(asked).await;
            let margin = margin.map_err(|error| read_error(&error))?;
            reads::needed(&reads::value(margin.raw()), "ordermargin")
        })
    }
}
