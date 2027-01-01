//! Delta Exchange India's prices, over its public WebSocket.
//!
//! The feed needs no sign-in, so the account's key is never sent to it. Every
//! contract is asked for in two channels: `ticker`, every five seconds, with
//! the best bid and ask, open interest and an option's Greeks, and `trades`,
//! as they happen, which alone says when the last one was. The order book is
//! asked for where depth is wanted.
//!
//! Crypto never closes, so there is no previous close: what stands there is
//! the price 24 hours ago, which Delta measures a contract's change from.
//! Quantities are in contracts.

use std::collections::{BTreeSet, HashMap};
use std::str::FromStr as _;
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{DepthLevel, Detail, Greeks, InstrumentId, Quote};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::client::Request;

use super::hub::Clock;
use super::keys::FeedNames;
use super::socket::{self, Book, Heard, Named, Pace, Talk};
use super::source::{EventSink, FeedConnection, FeedConnector, Unfit, Wants};
use crate::link::FeedCredential;

/// Delta's public price socket.
pub const DELTA_SOCKET: &str = "wss://public-socket.india.delta.exchange";

/// The most contracts whose book Delta streams on one connection.
const MOST_BOOKS: usize = 100;
/// The most contracts asked for on one connection.
const MOST: usize = 1_000;
/// The depth shown.
const LEVELS: usize = 5;
/// The fewest places a price is written with: 40 reads 40.00.
const FEWEST_PLACES: u32 = 2;

/// Delta's public price socket.
pub struct DeltaFeed {
    address: String,
    names: FeedNames,
    clock: Arc<dyn Clock>,
    pace: Pace,
}

impl DeltaFeed {
    /// At `address`, naming contracts by `names`.
    #[must_use]
    pub fn new(address: &str, names: FeedNames, clock: Arc<dyn Clock>, pace: Pace) -> Self {
        Self {
            address: address.to_owned(),
            names,
            clock,
            pace,
        }
    }
}

impl FeedConnector for DeltaFeed {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        if let Some(other) = wants.keys().find(|id| id.exchange() != Exchange::Crypto) {
            return Err(Unfit::Unsupported(other.clone()));
        }
        let books = wants.values().filter(|detail| **detail == Detail::Depth);
        if wants.len() > MOST || books.count() > MOST_BOOKS {
            return Err(Unfit::OverLimit);
        }
        Ok(())
    }

    fn open(&self, _credential: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection> {
        let talk = Public {
            address: self.address.clone(),
            last: HashMap::new(),
        };
        socket::open(
            talk,
            Arc::clone(&self.names),
            Arc::clone(&self.clock),
            self.pace,
            sink,
        )
    }
}

/// What Delta's public socket says and hears.
struct Public {
    address: String,
    /// What was last heard of each contract.
    last: HashMap<String, Quote>,
}

/// `kind` for every channel the contracts `named` are streamed in.
fn ask(kind: &str, named: &[Named]) -> Option<Message> {
    let symbols = |depth: bool| -> BTreeSet<&str> {
        named
            .iter()
            .filter(|named| !depth || named.detail == Detail::Depth)
            .map(|named| named.key.as_str())
            .collect()
    };
    let channels: Vec<Value> = [("ticker", false), ("trades", false), ("ob_l2", true)]
        .into_iter()
        .map(|(channel, depth)| (channel, symbols(depth)))
        .filter(|(_, symbols)| !symbols.is_empty())
        .map(|(channel, symbols)| json!({"name": channel, "symbols": symbols}))
        .collect();
    (!channels.is_empty()).then(|| {
        Message::text(json!({"type": kind, "payload": {"channels": channels}}).to_string())
    })
}

impl Talk for Public {
    const READY_AT_ONCE: bool = true;

    fn request(&self) -> Option<Request> {
        self.address.as_str().into_client_request().ok()
    }

    fn hello(&mut self) -> Vec<Message> {
        self.last.clear();
        vec![Message::text(
            json!({"type": "enable_heartbeat"}).to_string(),
        )]
    }

    fn asks(&mut self, stop: &[Named], start: &[Named]) -> Vec<Message> {
        for named in stop {
            self.last.remove(&named.key);
        }
        [ask("unsubscribe", stop), ask("subscribe", start)]
            .into_iter()
            .flatten()
            .collect()
    }

    fn hears(&mut self, said: &Message, book: &Book) -> Vec<Heard> {
        let Message::Text(text) = said else {
            return Vec::new();
        };
        let Ok(said) = serde_json::from_str::<Value>(text) else {
            return Vec::new();
        };
        let take: fn(&Value, &mut Quote) = match said["type"].as_str() {
            Some("ticker") => ticker,
            Some("trades") => trade,
            Some("ob_l2") => depth,
            _ => return Vec::new(),
        };
        let Some(named) = said["sy"].as_str().and_then(|symbol| book.of(symbol)) else {
            return Vec::new();
        };
        let quote = self
            .last
            .entry(named.key.clone())
            .or_insert_with(|| unheard(&named.instrument, named.detail));
        take(&said, quote);
        vec![Heard::Quotes(vec![quote.clone()])]
    }
}

fn unheard(instrument: &InstrumentId, detail: Detail) -> Quote {
    Quote {
        instrument: instrument.clone(),
        detail: Some(detail),
        last_price: None,
        last_quantity: None,
        last_traded_at: None,
        previous_close: None,
        volume: None,
        open_interest: None,
        greeks: None,
        depth: Vec::new(),
    }
}

fn number(value: &Value) -> Option<Decimal> {
    let text = match value {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .ok()
}

/// A price with every place it was given: some coins trade at a tiny part of
/// a dollar.
fn price(value: &Value) -> Option<Decimal> {
    let mut price = number(value)
        .filter(|price| *price > Decimal::ZERO)?
        .normalize();
    if price.scale() < FEWEST_PLACES {
        price.rescale(FEWEST_PLACES);
    }
    Some(price)
}

fn count(value: &Value) -> Option<u64> {
    number(value)
        .filter(|count| count.fract().is_zero())
        .and_then(|count| u64::try_from(count).ok())
}

fn ticker(said: &Value, quote: &mut Quote) {
    let now = &said["d"][0];
    quote.last_price = price(&now["ohlc"][3]).or(quote.last_price);
    quote.previous_close = price(&now["ohlc"][0]);
    quote.open_interest = count(&now["oi"][0]);
    let float = |value: &Value| value.as_str().and_then(|text| text.parse::<f64>().ok());
    let greek = |at: usize| float(&now["g"][at]);
    quote.greeks = match (
        float(&now["qiv"][2]),
        greek(0),
        greek(1),
        greek(3),
        greek(4),
    ) {
        (Some(iv), Some(delta), Some(gamma), Some(theta), Some(vega)) => Some(Greeks {
            iv,
            delta,
            gamma,
            theta,
            vega,
        }),
        _ => None,
    };
    // The book's own channel is newer and deeper.
    if quote.detail != Some(Detail::Depth) {
        quote.depth = vec![DepthLevel {
            bid_price: price(&now["q"][2]),
            bid_quantity: count(&now["q"][3]).unwrap_or(0),
            ask_price: price(&now["q"][0]),
            ask_quantity: count(&now["q"][1]).unwrap_or(0),
        }];
    }
}

fn trade(said: &Value, quote: &mut Quote) {
    let at = said["t"]
        .as_i64()
        .and_then(|micros| {
            time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(micros) * 1_000).ok()
        })
        .map(IstDateTime::from_offset);
    // Trades can arrive a little out of order.
    let (Some(price), Some(at)) = (price(&said["p"]), at) else {
        return;
    };
    if quote
        .last_traded_at
        .is_some_and(|last| last.as_offset() > at.as_offset())
    {
        return;
    }
    quote.last_price = Some(price);
    quote.last_quantity = count(&said["s"]);
    quote.last_traded_at = Some(at);
}

fn depth(said: &Value, quote: &mut Quote) {
    quote.depth = (0..LEVELS)
        .map(|level| DepthLevel {
            bid_price: price(&said["b"][level][0]),
            bid_quantity: count(&said["b"][level][1]).unwrap_or(0),
            ask_price: price(&said["a"][level][0]),
            ask_quantity: count(&said["a"][level][1]).unwrap_or(0),
        })
        .collect();
}
