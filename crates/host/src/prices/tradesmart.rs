//! TradeSmart's prices, over its own WebSocket.
//!
//! Its official SDK can stream too, but the library under it writes what it
//! sends, the access token included, to a log at the most detailed level. So
//! FlintTrade opens the socket itself and says the same.
//!
//! Every contract and share is asked for with its depth, whatever detail is
//! wanted: only that says when the last trade was. An index has no depth. The
//! first answer for an instrument holds every field and each one after it only
//! what changed, so what was last heard is kept here. TradeSmart gives no
//! Greeks.

use std::collections::{BTreeSet, HashMap};
use std::str::FromStr as _;
use std::sync::Arc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::brokers::tradesmart::EXCHANGES;
use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{DepthLevel, Quote};
use flinttrade_feed::price;
use serde_json::{Map, Value, json};
use time::macros::format_description;
use time::{Date, Time};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::client::Request;

use super::hub::Clock;
use super::keys::FeedNames;
use super::socket::{self, Book, Heard, Named, Pace, Talk};
use super::source::{EventSink, FeedConnection, FeedConnector, Unfit, Wants};
use crate::link::{AccessToken, FeedCredential};

/// TradeSmart's price socket.
pub const TRADESMART_SOCKET: &str = "wss://v2api.tradesmartonline.in/NorenWSAPI/";

/// The most instruments TradeSmart streams on one connection.
const MOST: usize = 1_000;
/// The most instruments named in one message.
const MOST_ASKED: usize = 100;
/// How often TradeSmart is told the app is still here.
const BEAT: Duration = Duration::from_secs(30);
/// What an order at the market's opening price shows as its price.
const AT_OPEN: Decimal = Decimal::from_parts(4_294_967_295, 0, 0, false, 2);

/// TradeSmart's price socket.
pub struct TradeSmartFeed {
    names: FeedNames,
    clock: Arc<dyn Clock>,
    address: String,
    pace: Pace,
}

impl TradeSmartFeed {
    /// At `address`, naming instruments by `names`.
    #[must_use]
    pub fn new(address: &str, names: FeedNames, clock: Arc<dyn Clock>, pace: Pace) -> Self {
        Self {
            names,
            clock,
            address: address.to_owned(),
            pace,
        }
    }
}

impl FeedConnector for TradeSmartFeed {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        let served = |exchange| {
            matches!(exchange, Exchange::NseIndex | Exchange::BseIndex)
                || EXCHANGES.iter().any(|(on, _)| *on == exchange)
        };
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
        let talk = Noren {
            address: self.address.clone(),
            user: credential.user.clone(),
            token: credential.token.clone(),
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

/// Noren's messages, which TradeSmart's socket speaks.
struct Noren {
    address: String,
    user: String,
    token: AccessToken,
    /// What was last heard of each instrument.
    last: HashMap<String, Map<String, Value>>,
}

fn is_index(named: &Named) -> bool {
    matches!(
        named.instrument.exchange(),
        Exchange::NseIndex | Exchange::BseIndex
    )
}

/// The messages that ask `index` of the indices of `named` and `other` of the
/// rest.
fn asked(named: &[Named], index: &str, other: &str) -> Vec<Message> {
    let mut messages = Vec::new();
    for (kind, indices) in [(index, true), (other, false)] {
        let keys: BTreeSet<&str> = named
            .iter()
            .filter(|named| is_index(named) == indices)
            .map(|named| named.key.as_str())
            .collect();
        let keys: Vec<&str> = keys.into_iter().collect();
        for some in keys.chunks(MOST_ASKED) {
            let text = json!({"t": kind, "k": some.join("#")}).to_string();
            messages.push(Message::text(text));
        }
    }
    messages
}

impl Talk for Noren {
    const READY_AT_ONCE: bool = false;

    fn request(&self) -> Option<Request> {
        if self.user.is_empty() {
            return None;
        }
        self.address.as_str().into_client_request().ok()
    }

    fn hello(&mut self) -> Vec<Message> {
        self.last.clear();
        vec![Message::text(
            json!({
                "t": "a",
                "uid": self.user,
                "actid": self.user,
                "source": "API",
                "accesstoken": self.token.expose(),
            })
            .to_string(),
        )]
    }

    fn asks(&mut self, stop: &[Named], start: &[Named]) -> Vec<Message> {
        for named in stop {
            self.last.remove(&named.key);
        }
        let mut messages = asked(stop, "u", "ud");
        messages.extend(asked(start, "t", "d"));
        messages
    }

    fn beat(&self) -> Option<(Duration, Message)> {
        Some((BEAT, Message::text(json!({"t": "h"}).to_string())))
    }

    fn hears(&mut self, said: &Message, book: &Book) -> Vec<Heard> {
        let Message::Text(text) = said else {
            return Vec::new();
        };
        let Ok(Value::Object(said)) = serde_json::from_str::<Value>(text) else {
            return Vec::new();
        };
        let word = |name: &str| said.get(name).and_then(Value::as_str).unwrap_or_default();
        match word("t") {
            "ak" if word("s").trim().eq_ignore_ascii_case("ok") => vec![Heard::Ready],
            "ak" => vec![Heard::Rejected],
            "tk" | "tf" | "dk" | "df" => {
                let key = format!("{}|{}", word("e"), word("tk"));
                let Some(named) = book.of(&key) else {
                    return Vec::new();
                };
                let last = self.last.entry(key).or_default();
                last.extend(said);
                vec![Heard::Quotes(vec![quote(last, named)])]
            }
            _ => Vec::new(),
        }
    }
}

fn number(said: &Map<String, Value>, name: &str) -> Option<Decimal> {
    let text = match said.get(name)? {
        Value::String(text) => text.trim().to_owned(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    Decimal::from_str(&text).ok()
}

fn rupees(said: &Map<String, Value>, name: &str) -> Option<Decimal> {
    number(said, name)
        .filter(|price| *price > Decimal::ZERO && *price != AT_OPEN)
        .and_then(price::tidy)
}

fn count(said: &Map<String, Value>, name: &str) -> Option<u64> {
    number(said, name)
        .filter(|count| count.fract().is_zero())
        .and_then(|count| u64::try_from(count).ok())
}

/// When the last trade was: TradeSmart gives the time of day, and the day is
/// that of the message. One later than the message was the day before.
fn traded_at(said: &Map<String, Value>, index: bool) -> Option<IstDateTime> {
    let sent = number(said, "ft").and_then(|seconds| i64::try_from(seconds.trunc()).ok())?;
    let sent = time::OffsetDateTime::from_unix_timestamp(sent)
        .ok()
        .filter(|sent| sent.unix_timestamp() > 0)
        .map(IstDateTime::from_offset)?;
    if index {
        return Some(sent);
    }
    let said = said.get("ltt")?.as_str()?.trim();
    let clock = format_description!("[hour]:[minute]:[second]");
    if let Some((day, at)) = said.split_once(' ') {
        let day = Date::parse(day, format_description!("[day]-[month]-[year]")).ok()?;
        return Some(IstDateTime::new(day, Time::parse(at, clock).ok()?));
    }
    let at = Time::parse(said, clock).ok()?;
    let traded = IstDateTime::new(sent.date(), at);
    if traded.as_offset() - sent.as_offset() > time::Duration::minutes(1) {
        return Some(IstDateTime::new(sent.date().previous_day()?, at));
    }
    Some(traded)
}

fn quote(said: &Map<String, Value>, named: &Named) -> Quote {
    let level = |level: usize| DepthLevel {
        bid_price: rupees(said, &format!("bp{level}")),
        bid_quantity: count(said, &format!("bq{level}")).unwrap_or(0),
        ask_price: rupees(said, &format!("sp{level}")),
        ask_quantity: count(said, &format!("sq{level}")).unwrap_or(0),
    };
    let depth = if is_index(named) {
        Vec::new()
    } else {
        (1..=5).map(level).collect()
    };
    Quote {
        instrument: named.instrument.clone(),
        detail: Some(named.detail),
        last_price: rupees(said, "lp"),
        last_quantity: count(said, "ltq"),
        last_traded_at: traded_at(said, is_index(named)),
        previous_close: rupees(said, "c"),
        volume: count(said, "v"),
        open_interest: count(said, "oi"),
        greeks: None,
        depth,
    }
}
