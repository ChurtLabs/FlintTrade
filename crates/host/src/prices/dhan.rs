//! Dhan's prices, over its own WebSockets.
//!
//! Everything but an index is asked for in `Full` packets, whatever detail is
//! wanted; an index has no such packet and is asked for its last price. The
//! previous close comes once, in a packet of its own, so what was last heard
//! is kept here. Dhan gives no Greeks.
//!
//! A `Full` packet holds five depth levels. Where depth is wanted of a share
//! or contract on NSE, a second socket gives twenty, for up to
//! [`MOST_DEEP`] of them. When that one is lost, or has gone quiet for
//! [`STALE`], the five levels stand in.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_core::brokers::dhan::to_dhan_exchange;
use flinttrade_core::brokers::dhan_feed::{
    self, DepthRow, DepthSide, Tick, TickDetail, decode_depth, decode_tick,
};
use flinttrade_core::codes::Exchange;
use flinttrade_feed::model::{DepthLevel, Detail, InstrumentId, Quote};
use flinttrade_feed::price;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::client::Request;

use super::hub::Clock;
use super::keys::FeedNames;
use super::socket::{self, Book, Heard, Named, Pace, Talk};
use super::source::{EventSink, FeedConnection, FeedConnector, Unfit, Wants};
use super::times::Times;
use crate::link::{AccessToken, FeedCredential, encode};

/// Dhan's price socket.
pub const DHAN_SOCKET: &str = "wss://api-feed.dhan.co";
/// Dhan's socket of twenty depth levels.
pub const DHAN_DEPTH_SOCKET: &str = "wss://depth-api-feed.dhan.co/twentydepth";

/// The most instruments on one price connection.
const MOST: usize = 5_000;
/// The most instruments named in one message.
const MOST_ASKED: usize = 100;
/// The most instruments on the socket of twenty levels.
const MOST_DEEP: usize = 50;
/// How long twenty levels stand in for the newer five.
const STALE: Duration = Duration::from_secs(5);

/// Asks for an instrument's last price. One more stops it.
const TICKER: u8 = 15;
/// Asks for everything but the twenty levels. One more stops it.
const FULL: u8 = 21;
/// Asks for the twenty levels. One more stops them.
const DEEP: u8 = 23;

/// Why Dhan ends a connection for good: no Data API plan.
const NO_PLAN: u32 = 806;
/// And a sign-in that is over, or wrong.
const REFUSED: [u32; 3] = [807, 808, 809];

/// Dhan's price sockets.
pub struct DhanFeed {
    address: String,
    deep: String,
    names: FeedNames,
    clock: Arc<dyn Clock>,
    pace: Pace,
}

impl DhanFeed {
    /// At `address` and, for twenty levels, `deep`, naming instruments by
    /// `names`.
    #[must_use]
    pub fn new(
        address: &str,
        deep: &str,
        names: FeedNames,
        clock: Arc<dyn Clock>,
        pace: Pace,
    ) -> Self {
        Self {
            address: address.to_owned(),
            deep: deep.to_owned(),
            names,
            clock,
            pace,
        }
    }
}

impl FeedConnector for DhanFeed {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        match (wants.keys()).find(|id| to_dhan_exchange(id.exchange()).is_err()) {
            Some(other) => Err(Unfit::Unsupported(other.clone())),
            None if wants.len() > MOST => Err(Unfit::OverLimit),
            None => Ok(()),
        }
    }

    fn gives_greeks(&self) -> bool {
        false
    }

    fn open(&self, credential: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection> {
        let heard = Shared::default();
        let sign_in = SignIn {
            user: credential.user.clone(),
            token: credential.token.clone(),
        };
        let prices = Prices {
            address: self.address.clone(),
            sign_in: sign_in.clone(),
            heard: Arc::clone(&heard),
            clock: Arc::clone(&self.clock),
            times: Times::default(),
        };
        let twenty = Twenty {
            address: self.deep.clone(),
            sign_in,
            heard,
        };
        let (names, clock, pace) = (Arc::clone(&self.names), Arc::clone(&self.clock), self.pace);
        let prices_only = sink.prices_only();
        Box::new(Both {
            main: socket::open(prices, Arc::clone(&names), Arc::clone(&clock), pace, sink),
            deeper: Box::new(move || {
                socket::open(
                    twenty.clone(),
                    Arc::clone(&names),
                    Arc::clone(&clock),
                    pace,
                    prices_only.clone(),
                )
            }),
            deep: Mutex::default(),
        })
    }
}

type Held = Box<dyn FeedConnection>;

/// The price socket, and the one of twenty levels while it is needed.
struct Both {
    main: Held,
    deeper: Box<dyn Fn() -> Held + Send + Sync>,
    deep: Mutex<Option<Held>>,
}

impl Both {
    fn deep(&self) -> MutexGuard<'_, Option<Held>> {
        self.deep.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What of `wants` has twenty levels, as far as they go.
fn deep_of(wants: &Wants) -> Wants {
    wants
        .iter()
        .filter(|(id, detail)| {
            **detail == Detail::Depth && matches!(id.exchange(), Exchange::Nse | Exchange::Nfo)
        })
        .take(MOST_DEEP)
        .map(|(id, detail)| (id.clone(), *detail))
        .collect()
}

impl FeedConnection for Both {
    fn hold(&self, wants: &Wants) -> Vec<InstrumentId> {
        let deep = deep_of(wants);
        let mut open = self.deep();
        if deep.is_empty() {
            if let Some(open) = open.take() {
                open.close();
            }
        } else {
            open.get_or_insert_with(&self.deeper).hold(&deep);
        }
        drop(open);
        self.main.hold(wants)
    }

    fn close(&self) {
        if let Some(open) = self.deep().take() {
            open.close();
        }
        self.main.close();
    }
}

#[derive(Clone)]
struct SignIn {
    user: String,
    token: AccessToken,
}

impl SignIn {
    /// The address that signs in to `socket`.
    fn at(&self, socket: &str, version: &str) -> Option<Request> {
        if self.user.is_empty() {
            return None;
        }
        let (token, user) = (encode(self.token.expose()), encode(&self.user));
        // Without a path the request's first line would not be one.
        let bare = socket.split_once("://")?.1;
        let path = if bare.contains('/') { "" } else { "/" };
        format!("{socket}{path}?{version}token={token}&clientId={user}&authType=2")
            .into_client_request()
            .ok()
    }
}

/// One side of the twenty levels, and when it came.
type Side = Option<(Instant, Vec<DepthRow>)>;

fn fresh(side: &Side) -> Option<&[DepthRow]> {
    let (at, rows) = side.as_ref()?;
    (at.elapsed() < STALE).then_some(rows)
}

/// What was last heard of one instrument, on either socket.
#[derive(Default)]
struct Known {
    quote: Option<Quote>,
    close: Option<Decimal>,
    bids: Side,
    asks: Side,
}

/// The price and quantity of a row; none where a side has fewer rows.
fn level(row: Option<&DepthRow>) -> (Option<Decimal>, u64) {
    row.map_or((None, 0), |row| (rupees(row.price), row.quantity.into()))
}

fn rupees(price: Decimal) -> Option<Decimal> {
    (price > Decimal::ZERO)
        .then(|| price::tidy(price))
        .flatten()
}

impl Known {
    /// The quote, with the twenty levels while they are fresh.
    fn whole(&self) -> Option<Quote> {
        let mut quote = self.quote.clone()?;
        quote.previous_close = self.close;
        if let (Some(bids), Some(asks)) = (fresh(&self.bids), fresh(&self.asks)) {
            quote.depth = (0..bids.len().max(asks.len()))
                .map(|at| {
                    let (bid_price, bid_quantity) = level(bids.get(at));
                    let (ask_price, ask_quantity) = level(asks.get(at));
                    DepthLevel {
                        bid_price,
                        bid_quantity,
                        ask_price,
                        ask_quantity,
                    }
                })
                .filter(|level| level.bid_price.is_some() || level.ask_price.is_some())
                .collect();
        }
        Some(quote)
    }
}

type Shared = Arc<Mutex<HashMap<String, Known>>>;

fn lock(heard: &Shared) -> MutexGuard<'_, HashMap<String, Known>> {
    heard.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The messages that ask `code` of `named`.
fn ask<'a>(code: u8, named: impl Iterator<Item = &'a Named>, most: usize) -> Vec<Message> {
    let keys: BTreeSet<(&str, &str)> = named
        .filter_map(|named| named.key.split_once('|'))
        .collect();
    let keys: Vec<Value> = keys
        .into_iter()
        .map(|(segment, id)| json!({"ExchangeSegment": segment, "SecurityId": id}))
        .collect();
    keys.chunks(most)
        .map(|some| {
            let asked = json!({
                "RequestCode": code, "InstrumentCount": some.len(), "InstrumentList": some,
            });
            Message::text(asked.to_string())
        })
        .collect()
}

/// What an end Dhan gives a reason for comes to. After any other reason the
/// socket closes and is opened again.
fn ended(reason: u32) -> Vec<Heard> {
    match reason {
        NO_PLAN => vec![Heard::Over],
        reason if REFUSED.contains(&reason) => vec![Heard::Rejected],
        _ => Vec::new(),
    }
}

/// Dhan's name for the instrument `id` on `exchange`, when it is in `book`.
fn named(book: &Book, exchange: Option<Exchange>, id: impl fmt::Display) -> Option<&Named> {
    book.of(&format!("{}|{id}", to_dhan_exchange(exchange?).ok()?))
}

fn is_index(named: &Named) -> bool {
    matches!(
        named.instrument.exchange(),
        Exchange::NseIndex | Exchange::BseIndex
    )
}

/// What Dhan's price socket says and hears.
struct Prices {
    address: String,
    sign_in: SignIn,
    heard: Shared,
    clock: Arc<dyn Clock>,
    times: Times,
}

impl Prices {
    fn quote(&mut self, tick: &Tick, named: &Named) -> Quote {
        let mut quote = Quote {
            instrument: named.instrument.clone(),
            detail: Some(named.detail),
            last_price: rupees(tick.ltp),
            last_quantity: tick.last_quantity.map(u64::from),
            last_traded_at: self.times.read(tick.last_traded.into(), self.clock.now()),
            previous_close: None,
            volume: None,
            open_interest: None,
            greeks: None,
            depth: Vec::new(),
        };
        if let TickDetail::Full {
            volume,
            open_interest,
            depth,
            ..
        } = &tick.detail
        {
            quote.volume = Some((*volume).into());
            quote.open_interest = Some((*open_interest).into());
            quote.depth = depth
                .iter()
                .map(|level| DepthLevel {
                    bid_price: rupees(level.bid_price),
                    bid_quantity: level.bid_quantity.into(),
                    ask_price: rupees(level.ask_price),
                    ask_quantity: level.ask_quantity.into(),
                })
                .collect();
        }
        quote
    }
}

impl Talk for Prices {
    const READY_AT_ONCE: bool = true;

    fn request(&self) -> Option<Request> {
        self.sign_in.at(&self.address, "version=2&")
    }

    fn asks(&mut self, stop: &[Named], start: &[Named]) -> Vec<Message> {
        let mut heard = lock(&self.heard);
        for named in stop {
            heard.remove(&named.key);
        }
        drop(heard);
        [(stop, 1), (start, 0)]
            .into_iter()
            .flat_map(|(named, more)| {
                let indices = named.iter().filter(|named| is_index(named));
                let others = named.iter().filter(|named| !is_index(named));
                let mut messages = ask(TICKER + more, indices, MOST_ASKED);
                messages.extend(ask(FULL + more, others, MOST_ASKED));
                messages
            })
            .collect()
    }

    fn hears(&mut self, said: &Message, book: &Book) -> Vec<Heard> {
        let Message::Binary(said) = said else {
            return Vec::new();
        };
        if let Some(reason) = dhan_feed::decode_end(said) {
            return ended(reason);
        }
        let close = dhan_feed::decode_previous_close(said);
        let tick = decode_tick(said);
        let (exchange, id) = match (&close, &tick) {
            (Some(close), _) => (close.exchange, close.security_id),
            (None, Some(tick)) => (tick.exchange, tick.security_id),
            (None, None) => return Vec::new(),
        };
        let Some(named) = named(book, exchange, id) else {
            return Vec::new();
        };
        let quote = tick.map(|tick| self.quote(&tick, named));
        let mut heard = lock(&self.heard);
        let known = heard.entry(named.key.clone()).or_default();
        if let Some(close) = close {
            known.close = rupees(close.price);
        }
        if quote.is_some() {
            known.quote = quote;
        }
        let quote = known.whole();
        quote
            .map(|quote| Heard::Quotes(vec![quote]))
            .into_iter()
            .collect()
    }
}

/// What Dhan's socket of twenty levels says and hears.
#[derive(Clone)]
struct Twenty {
    address: String,
    sign_in: SignIn,
    heard: Shared,
}

impl Talk for Twenty {
    const READY_AT_ONCE: bool = true;

    fn request(&self) -> Option<Request> {
        self.sign_in.at(&self.address, "")
    }

    fn asks(&mut self, stop: &[Named], start: &[Named]) -> Vec<Message> {
        let mut messages = ask(DEEP + 1, stop.iter(), MOST_DEEP);
        messages.extend(ask(DEEP, start.iter(), MOST_DEEP));
        messages
    }

    fn hears(&mut self, said: &Message, book: &Book) -> Vec<Heard> {
        let Message::Binary(said) = said else {
            return Vec::new();
        };
        if let Some(reason) = dhan_feed::decode_depth_end(said) {
            return ended(reason);
        }
        let mut changed = BTreeSet::new();
        let mut heard = lock(&self.heard);
        for message in decode_depth(said) {
            let Some(named) = named(book, message.exchange, message.security_id) else {
                continue;
            };
            let known = heard.entry(named.key.clone()).or_default();
            let side = match message.side {
                DepthSide::Bid => &mut known.bids,
                DepthSide::Ask => &mut known.asks,
            };
            *side = Some((Instant::now(), message.depth));
            changed.insert(&named.key);
        }
        let quotes: Vec<Quote> = changed
            .into_iter()
            .filter_map(|key| heard.get(key)?.whole())
            .collect();
        drop(heard);
        if quotes.is_empty() {
            return Vec::new();
        }
        vec![Heard::Quotes(quotes)]
    }
}
