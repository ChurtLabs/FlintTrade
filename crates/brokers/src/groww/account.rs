//! Signing in to Groww and reading the account.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use flinttrade_core::accounts::book::{Book, Funds, Holding, OrderRow, Position, Trade, Unread};
use flinttrade_core::accounts::today::{Greek, Price};
use flinttrade_core::brokers::Broker;
use flinttrade_core::brokers::groww::{from_groww_exchange, to_groww_product, to_groww_side};
use rust_decimal::Decimal;
use serde_json::{Number, Value, json};
use sha2::{Digest as _, Sha256};
use time::macros::time;
use time::{Date, OffsetDateTime, Time};

use super::client::{Client, Failed};
use super::reads;
use crate::account::{
    AccountReads, Call, IndexContracts, MarginFor, MarketReads, OrderReads, ReadError,
};
use crate::number::json_number;
use crate::row;
use crate::secret::AccessToken;
use crate::signin::{
    BrokerSession, BrokerSignIn, Field, Given, SignInError, Step, Way, next, required,
};
use crate::transport::encode;

const API: &str = "https://api.groww.in";

const TOKEN_PATH: &str = "/v1/token/api/access";
const USER_PATH: &str = "/v1/user/detail";
const FUNDS_PATH: &str = "/v1/margins/detail/user";
const HOLDINGS_PATH: &str = "/v1/holdings/user";
const POSITIONS_PATH: &str = "/v1/positions/user";
const ORDERS_PATH: &str = "/v1/order/list";
const TRADES_PATH: &str = "/v1/order/trades/";
const PRICE_PATH: &str = "/v1/live-data/ltp";
const MARGIN_PATH: &str = "/v1/margins/detail/orders";

/// Every token of Groww's ends at this time in India.
const TOKENS_END: Time = time!(06:00);
/// The segments Groww's API trades. Commodities are only in its app.
const SEGMENTS: [&str; 2] = ["CASH", "FNO"];
/// The most orders, fills and prices Groww gives at once.
const ORDERS_A_PAGE: usize = 100;
const FILLS_A_PAGE: usize = 50;
const MOST_PRICES: usize = 50;
/// More pages than a day's orders can fill.
const MOST_PAGES: usize = 100;

const API_KEY: Field = Field {
    name: "api_key",
    hidden: false,
    once: false,
};

const WAYS: &[Way] = &[
    Way {
        code: "approval",
        fields: &[
            API_KEY,
            Field {
                name: "api_secret",
                hidden: true,
                once: false,
            },
        ],
    },
    Way {
        code: "totp",
        fields: &[
            API_KEY,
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

/// Groww's sign-in and account reads.
///
/// Three ways in, none with a page to open: a key and its secret, once the
/// person has approved the key for the day on Groww's site; a key and a
/// one-time code; or a token made on Groww's site and pasted. Every token
/// ends at six in the morning.
#[derive(Debug, Clone)]
pub struct GrowwAccount {
    client: Client,
    base: String,
}

/// The exchange, segment and trading symbol in an instrument key such as
/// `NSE_CASH|RELIANCE`.
fn instrument(key: &str) -> Result<(&str, &str, &str), ReadError> {
    key.split_once('|')
        .and_then(|(market, symbol)| {
            let (exchange, segment) = market.split_once('_')?;
            from_groww_exchange(exchange, segment).ok()?;
            (!symbol.is_empty()).then_some((exchange, segment, symbol))
        })
        .ok_or(ReadError::Unsupported)
}

/// What proves the secret to Groww without sending it.
fn checksum(secret: &str, timestamp: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(secret);
    hash.update(timestamp);
    let mut hex = String::new();
    for byte in hash.finalize() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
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

impl GrowwAccount {
    /// Over the address `base`.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn new(base: &str) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: Client::new()?,
            base: base.to_owned(),
        })
    }

    /// Over Groww's own address.
    ///
    /// # Errors
    ///
    /// When the HTTP client cannot be made.
    pub fn live() -> Result<Self, reqwest::Error> {
        Self::new(API)
    }

    async fn read(
        &self,
        session: &BrokerSession,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<Value, ReadError> {
        self.client
            .payload(&self.base, path, query, session.token.expose_secret(), body)
            .await
            .map_err(|failed| failed.read_error())
    }

    /// The rows under `name`, each carrying the segment it was asked for. A
    /// row of another segment would come again with that one.
    async fn rows(
        &self,
        session: &BrokerSession,
        path: &str,
        name: &str,
        query: &[(&str, String)],
        segment: &str,
    ) -> Result<Vec<Value>, ReadError> {
        let mut answer = self.read(session, path, query, None).await?;
        let Some(Value::Array(mut rows)) = answer.get_mut(name).map(Value::take) else {
            return Err(ReadError::Unreadable);
        };
        for row in rows.iter_mut().filter_map(Value::as_object_mut) {
            let own = row.entry("segment").or_insert_with(|| json!(segment));
            if !own
                .as_str()
                .is_some_and(|own| own.eq_ignore_ascii_case(segment))
            {
                return Err(ReadError::Unreadable);
            }
        }
        Ok(rows)
    }

    /// Every page of a list. A page that is not full is the last. A row that
    /// a new one pushed on to the next page, known by `id`, counts once.
    async fn pages(
        &self,
        session: &BrokerSession,
        path: &str,
        (name, id): (&str, &str),
        segment: &str,
        size: usize,
    ) -> Result<Vec<Value>, ReadError> {
        let (mut all, mut seen) = (Vec::new(), BTreeSet::new());
        for page in 0..MOST_PAGES {
            let query = [
                ("segment", segment.to_owned()),
                ("page", page.to_string()),
                ("page_size", size.to_string()),
            ];
            let rows = self.rows(session, path, name, &query, segment).await?;
            let (full, before) = (rows.len() >= size, all.len());
            all.extend(rows.into_iter().filter(|row| {
                row.get(id)
                    .is_none_or(|id| id.is_null() || seen.insert(id.to_string()))
            }));
            if !full {
                return Ok(all);
            }
            if all.len() == before {
                return Err(ReadError::Unreadable);
            }
        }
        Err(ReadError::Unreadable)
    }

    async fn day(&self, session: &BrokerSession) -> Result<Book<OrderRow>, ReadError> {
        let mut rows = Vec::new();
        for segment in SEGMENTS {
            let names = ("order_list", "groww_order_id");
            rows.extend(
                self.pages(session, ORDERS_PATH, names, segment, ORDERS_A_PAGE)
                    .await?,
            );
        }
        Ok(row::book(&rows, reads::order))
    }

    /// The client code Groww knows the holder of `token` by.
    async fn whose(&self, token: &AccessToken) -> Result<String, Failed> {
        let user = self
            .client
            .payload(&self.base, USER_PATH, &[], token.expose_secret(), None)
            .await?;
        text(&user, "ucc").ok_or(Failed::Unreadable)
    }

    /// Asks for the day's token with an app's key.
    async fn mint(
        &self,
        given: &Given,
        proof: &Value,
        now: OffsetDateTime,
    ) -> Result<BrokerSession, SignInError> {
        let key = required(given, "api_key")?;
        let answer = self
            .client
            .ask(&self.base, TOKEN_PATH, &[], key, Some(proof))
            .await
            .map_err(|failed| match failed {
                Failed::Refused { status, .. } if status < 500 && status != 408 => refused(failed),
                _ => SignInError::Unknown,
            })?;
        // From here on Groww has made a token, so a bad answer is an unknown
        // one.
        let token = text(&answer, "token")
            .map(AccessToken::new)
            .ok_or(SignInError::Unknown)?;
        Ok(BrokerSession {
            user_id: self.whose(&token).await.map_err(|_| SignInError::Unknown)?,
            token,
            read_only: false,
            // The answer's own `expiry` does not say on which clock it is.
            expires_at: next(TOKENS_END, now),
        })
    }

    /// Signs in with a pasted token by asking Groww whose it is.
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

impl BrokerSignIn for GrowwAccount {
    fn broker(&self) -> Broker {
        Broker::Groww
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
                "approval" => {
                    let timestamp = now.unix_timestamp().to_string();
                    let proof = json!({
                        "key_type": "approval",
                        "checksum": checksum(required(given, "api_secret")?, &timestamp),
                        "timestamp": timestamp,
                    });
                    self.mint(given, &proof, now).await
                }
                "totp" => {
                    let proof = json!({"key_type": "totp", "totp": required(given, "totp")?});
                    self.mint(given, &proof, now).await
                }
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

impl AccountReads for GrowwAccount {
    fn funds<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Funds, ReadError> {
        Box::pin(async move {
            let answer = self.read(session, FUNDS_PATH, &[], None).await?;
            reads::funds(&answer).map_err(|_| ReadError::Unreadable)
        })
    }

    fn holdings<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Holding>, ReadError> {
        Box::pin(async move {
            let answer = self.read(session, HOLDINGS_PATH, &[], None).await?;
            let rows = answer["holdings"].as_array();
            Ok(row::book(
                rows.ok_or(ReadError::Unreadable)?,
                reads::holding,
            ))
        })
    }

    /// One segment is asked for at a time, as Groww does not say what an
    /// answer without one covers.
    fn positions<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Position>, ReadError> {
        Box::pin(async move {
            let mut rows = Vec::new();
            for segment in SEGMENTS {
                let query = [("segment", segment.to_owned())];
                rows.extend(
                    self.rows(session, POSITIONS_PATH, "positions", &query, segment)
                        .await?,
                );
            }
            Ok(row::book(&rows, reads::position))
        })
    }

    fn orders<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<OrderRow>, ReadError> {
        Box::pin(self.day(session))
    }

    /// Groww lists fills by order only, so each order that has some is asked
    /// about.
    fn trades<'a>(&'a self, session: &'a BrokerSession) -> Call<'a, Book<Trade>, ReadError> {
        Box::pin(async move {
            let day = self.day(session).await?;
            let (mut rows, mut filled) = (Vec::new(), Decimal::ZERO);
            for order in day.rows.iter().filter(|order| !order.filled.is_zero()) {
                filled = filled.saturating_add(order.filled);
                let (_, segment, _) = instrument(&order.instrument)?;
                let path = format!("{TRADES_PATH}{}", encode(&order.order_id));
                let names = ("trade_list", "groww_trade_id");
                rows.extend(
                    self.pages(session, &path, names, segment, FILLS_A_PAGE)
                        .await?,
                );
            }
            let mut book = row::book(&rows, reads::trade);
            let missing = |field| Unread { row: None, field };
            // An order that could not be read may have fills too.
            if !day.is_whole() {
                book.unread.push(missing("orders"));
            }
            let listed = book
                .rows
                .iter()
                .fold(Decimal::ZERO, |sum, fill| sum.saturating_add(fill.quantity));
            if book.rows.len() == rows.len() && listed < filled {
                book.unread.push(missing("trades"));
            }
            Ok(book)
        })
    }
}

impl MarketReads for GrowwAccount {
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

impl OrderReads for GrowwAccount {
    /// Groww's day prices have a `close`, but it does not say of which day,
    /// so there is no previous close.
    fn prices<'a>(
        &'a self,
        session: &'a BrokerSession,
        instruments: &'a [String],
    ) -> Call<'a, BTreeMap<String, Price>, ReadError> {
        Box::pin(async move {
            let mut asked: BTreeMap<&str, BTreeSet<(&str, &str)>> = BTreeMap::new();
            for key in instruments {
                let (exchange, segment, symbol) = instrument(key)?;
                asked.entry(segment).or_default().insert((exchange, symbol));
            }
            let mut prices = BTreeMap::new();
            for (segment, some) in asked {
                let some: Vec<_> = some.into_iter().collect();
                for some in some.chunks(MOST_PRICES) {
                    let names: Vec<_> = some
                        .iter()
                        .map(|(exchange, symbol)| format!("{exchange}_{symbol}"))
                        .collect();
                    let query = [
                        ("segment", segment.to_owned()),
                        ("exchange_symbols", names.join(",")),
                    ];
                    let answer = self.read(session, PRICE_PATH, &query, None).await?;
                    let answer = reads::whole(&answer).map_err(|_| ReadError::Unreadable)?;
                    for ((exchange, symbol), name) in some.iter().zip(&names) {
                        let last = answer.figure(name).map_err(|()| ReadError::Unreadable)?;
                        if let Some(last) = last.filter(|last| *last > Decimal::ZERO) {
                            let price = Price {
                                last,
                                previous_close: None,
                            };
                            prices.insert(format!("{exchange}_{segment}|{symbol}"), price);
                        }
                    }
                }
            }
            Ok(prices)
        })
    }

    /// Groww gives Greeks for one option at a time, by its underlying and
    /// expiry, which its key does not say.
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
            let (exchange, segment, symbol) = instrument(&order.instrument)?;
            let price: Number = json_number(order.price.unwrap_or_default())
                .parse()
                .map_err(|_| ReadError::Unsupported)?;
            let asked = json!([{
                "trading_symbol": symbol,
                "transaction_type": to_groww_side(order.side),
                "quantity": order.units,
                "price": price,
                "order_type": if order.price.is_some() { "LIMIT" } else { "MARKET" },
                "product": to_groww_product(order.product).map_err(|_| ReadError::Unsupported)?,
                "exchange": exchange,
            }]);
            let query = [("segment", segment.to_owned())];
            let answer = self
                .read(session, MARGIN_PATH, &query, Some(&asked))
                .await?;
            reads::whole(&answer)
                .and_then(|answer| answer.needed("total_requirement"))
                .map_err(|_| ReadError::Unreadable)
        })
    }
}
