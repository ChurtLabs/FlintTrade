//! INDmoney's prices, over its own WebSocket.
//!
//! A share or a contract is asked for in `full`, which has everything but the
//! quantities of its best bid and offer, and where those are wanted in
//! `depth` too. An index only has `quote`, whose `close` is the last price.
//! INDmoney gives no Greeks.
//!
//! Its messages name an instrument by the exchange's token alone, and two
//! exchanges can give the same one. Where two that are streamed share a
//! token nothing says which a price is of, so neither gets it.

use std::collections::{BTreeMap, HashMap};
use std::str::FromStr as _;
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_feed::model::{DepthLevel, Detail, Quote};
use flinttrade_feed::price;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;

use super::hub::Clock;
use super::keys::FeedNames;
use super::socket::{self, Book, Heard, Named, Pace, Talk};
use super::source::{EventSink, FeedConnection, FeedConnector, Unfit, Wants};
use super::times::Times;
use crate::link::{AccessToken, FeedCredential};

/// INDmoney's price socket.
pub const INDMONEY_SOCKET: &str = "wss://ws-prices.indstocks.com/api/v1/ws/prices";

/// The most instruments on one connection: INDmoney allows 3,000, and one
/// may be asked for twice.
const MOST: usize = 1_500;
/// The most instruments named in one message.
const MOST_ASKED: usize = 100;
/// The depth asked for.
const LEVELS: usize = 5;

/// INDmoney's price socket.
pub struct IndMoneyFeed {
    address: String,
    names: FeedNames,
    clock: Arc<dyn Clock>,
    pace: Pace,
}

impl IndMoneyFeed {
    /// At `address`, naming instruments by `names`.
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

const fn served(exchange: Exchange) -> bool {
    matches!(
        exchange,
        Exchange::Nse
            | Exchange::Bse
            | Exchange::Nfo
            | Exchange::Bfo
            | Exchange::NseIndex
            | Exchange::BseIndex
            | Exchange::Mcx
    )
}

impl FeedConnector for IndMoneyFeed {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        match wants.keys().find(|id| !served(id.exchange())) {
            Some(other) => Err(Unfit::Unsupported(other.clone())),
            None if wants.len() > MOST => Err(Unfit::OverLimit),
            None => Ok(()),
        }
    }

    fn gives_greeks(&self) -> bool {
        false
    }

    fn open(&self, credential: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection> {
        let talk = Prices {
            address: self.address.clone(),
            token: credential.token.clone(),
            streamed: BTreeMap::new(),
            last: HashMap::new(),
            clock: Arc::clone(&self.clock),
            times: Times::default(),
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

/// What INDmoney's price socket says and hears.
struct Prices {
    address: String,
    token: AccessToken,
    /// The names streamed, by the token alone.
    streamed: BTreeMap<String, Vec<String>>,
    last: HashMap<String, Quote>,
    clock: Arc<dyn Clock>,
    times: Times,
}

/// The modes an instrument is asked for in.
fn modes(named: &Named) -> &'static [&'static str] {
    match named.instrument.exchange() {
        Exchange::NseIndex | Exchange::BseIndex => &["quote"],
        _ if named.detail == Detail::Last => &["full"],
        _ => &["full", "depth"],
    }
}

/// The token in INDmoney's name for an instrument, `NSE:2885`.
fn token(key: &str) -> &str {
    key.rsplit(':').next().unwrap_or(key)
}

fn ask(action: &str, named: &[Named]) -> Vec<Message> {
    let mut messages = Vec::new();
    for mode in ["quote", "full", "depth"] {
        let keys: Vec<&str> = named
            .iter()
            .filter(|named| modes(named).contains(&mode))
            .map(|named| named.key.as_str())
            .collect();
        for some in keys.chunks(MOST_ASKED) {
            let mut asked = json!({"action": action, "mode": mode, "instruments": some});
            if mode == "depth" {
                asked["level"] = json!(LEVELS);
            }
            messages.push(Message::text(asked.to_string()));
        }
    }
    messages
}

fn number(said: &Value) -> Option<Decimal> {
    match said {
        Value::Number(number) => Decimal::from_str(&number.to_string()).ok(),
        Value::String(text) => Decimal::from_str(text.trim()).ok(),
        _ => None,
    }
}

fn rupees(said: &Value) -> Option<Decimal> {
    number(said)
        .filter(|price| *price > Decimal::ZERO)
        .and_then(price::tidy)
}

fn count(said: &Value) -> Option<u64> {
    number(said)
        .filter(|count| count.fract().is_zero())
        .and_then(|count| u64::try_from(count).ok())
}

/// The bids and offers of a `depth` message, side by side.
fn levels(data: &Value) -> Vec<DepthLevel> {
    let side = |name: &str| data[name].as_array().map_or(&[][..], Vec::as_slice);
    let (bids, asks) = (side("bids"), side("asks"));
    let row = |side: &[Value], at: usize| {
        side.get(at).map_or((None, 0), |row| {
            (rupees(&row["price"]), count(&row["quantity"]).unwrap_or(0))
        })
    };
    (0..bids.len().max(asks.len()).min(LEVELS))
        .map(|at| {
            let (bid_price, bid_quantity) = row(bids, at);
            let (ask_price, ask_quantity) = row(asks, at);
            DepthLevel {
                bid_price,
                bid_quantity,
                ask_price,
                ask_quantity,
            }
        })
        .collect()
}

impl Prices {
    /// The name streamed that a message calls `said`, when it is only one.
    fn name_of(&self, said: &str) -> Option<String> {
        match self.streamed.get(token(said))?.as_slice() {
            [only] => Some(only.clone()),
            several => several.iter().find(|name| *name == said).cloned(),
        }
    }

    fn take(&mut self, said: &Value, named: &Named) -> Option<Quote> {
        let data = &said["data"];
        let known = self.last.get(&named.key);
        if said["mode"] == "depth" {
            let mut quote = known?.clone();
            quote.depth = levels(data);
            self.last.insert(named.key.clone(), quote.clone());
            return Some(quote);
        }
        let index = said["mode"] == "quote";
        let at = if index {
            &said["timestamp"]
        } else {
            &data["ltt"]
        };
        let quote = Quote {
            instrument: named.instrument.clone(),
            detail: Some(named.detail),
            last_price: rupees(&data[if index { "close" } else { "ltp" }]),
            last_quantity: count(&data["ltq"]),
            last_traded_at: at
                .as_i64()
                .and_then(|at| self.times.read(at, self.clock.now())),
            previous_close: rupees(&data["prev_close"]),
            volume: (!index).then(|| count(&data["volume"])).flatten(),
            open_interest: count(&data["oi"]),
            greeks: None,
            depth: known.map(|known| known.depth.clone()).unwrap_or_default(),
        };
        self.last.insert(named.key.clone(), quote.clone());
        Some(quote)
    }
}

impl Talk for Prices {
    const READY_AT_ONCE: bool = true;

    fn request(&self) -> Option<Request> {
        let mut request = self.address.as_str().into_client_request().ok()?;
        let mut token = HeaderValue::from_str(self.token.expose()).ok()?;
        token.set_sensitive(true);
        request.headers_mut().insert(AUTHORIZATION, token);
        Some(request)
    }

    fn hello(&mut self) -> Vec<Message> {
        self.last.clear();
        self.streamed.clear();
        Vec::new()
    }

    fn asks(&mut self, stop: &[Named], start: &[Named]) -> Vec<Message> {
        for named in stop {
            self.last.remove(&named.key);
            if let Some(names) = self.streamed.get_mut(token(&named.key)) {
                names.retain(|name| *name != named.key);
            }
        }
        for named in start {
            let names = self
                .streamed
                .entry(token(&named.key).to_owned())
                .or_default();
            names.push(named.key.clone());
        }
        let mut messages = ask("unsubscribe", stop);
        messages.extend(ask("subscribe", start));
        messages
    }

    fn hears(&mut self, said: &Message, book: &Book) -> Vec<Heard> {
        let Message::Text(text) = said else {
            return Vec::new();
        };
        let Ok(mut said) = serde_json::from_str::<Value>(text) else {
            return Vec::new();
        };
        // Its papers call the data a JSON string, which may hold another.
        if let Some(Ok(inner)) = said.as_str().map(serde_json::from_str) {
            said = inner;
        }
        if !matches!(said["mode"].as_str(), Some("quote" | "full" | "depth")) {
            return Vec::new();
        }
        let named = said["instrument"]
            .as_str()
            .and_then(|called| self.name_of(called))
            .and_then(|name| book.of(&name));
        named
            .and_then(|named| self.take(&said, named))
            .map(|quote| Heard::Quotes(vec![quote]))
            .into_iter()
            .collect()
    }
}
