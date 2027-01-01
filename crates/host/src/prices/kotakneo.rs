//! Kotak Neo's prices, over the WebSocket it moved to on 15 September 2026.
//!
//! What is asked for is JSON, and the prices are little-endian packets, one
//! or several to a message, each starting with its length. Prices are whole
//! numbers, over a divider that the sign-in's answer gives for each
//! exchange. Kotak's papers do not say what its times count from
//! ([`Times`]). It gives no Greeks.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use flinttrade_core::Decimal;
use flinttrade_core::brokers::kotakneo::{EXCHANGES, to_kotakneo_exchange};
use flinttrade_core::codes::Exchange;
use flinttrade_feed::model::{DepthLevel, Detail, Quote};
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
use crate::link::{AccessToken, FeedCredential};

/// Kotak's price socket, where the sign-in does not name another.
pub const KOTAK_SOCKET: &str = "wss://sfeed.kotaksecurities.com/apifeed";

/// The most instruments on one connection.
const MOST: usize = 3_000;
/// The most instruments named in one message.
const MOST_ASKED: usize = 100;
/// The sign-in's good answers.
const WELCOME: [u64; 2] = [1117, 1119];
/// And its refusal.
const REFUSAL: u64 = 1120;
/// The start of every packet.
const HEADER: usize = 9;
/// Where the depth of a whole packet starts, and how long a row of it is.
const DEPTH: usize = 144;
const ROW: usize = 16;
/// An index's packet, and how long it is.
const INDEX: u16 = 7207;
const INDEX_LEN: usize = 87;
/// The divider of an exchange the sign-in gave none for.
const DIVIDER: u32 = 100;
/// Each segment's number in a packet.
const SEGMENTS: [(u8, &str); 7] = [
    (1, "nse_cm"),
    (2, "nse_fo"),
    (3, "cde_fo"),
    (5, "bse_cm"),
    (6, "bse_fo"),
    (7, "bse_cd"),
    (9, "mcx_fo"),
];

/// Kotak Neo's price socket.
pub struct KotakNeoFeed {
    address: String,
    names: FeedNames,
    clock: Arc<dyn Clock>,
    pace: Pace,
}

impl KotakNeoFeed {
    /// At `address` unless the sign-in names another, naming instruments by
    /// `names`.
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

impl FeedConnector for KotakNeoFeed {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        match (wants.keys()).find(|id| to_kotakneo_exchange(id.exchange()).is_err()) {
            Some(other) => Err(Unfit::Unsupported(other.clone())),
            None if wants.len() > MOST => Err(Unfit::OverLimit),
            None => Ok(()),
        }
    }

    fn gives_greeks(&self) -> bool {
        false
    }

    fn open(&self, credential: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection> {
        let talk = Batches {
            address: self.address.clone(),
            user: credential.user.clone(),
            token: credential.token.clone(),
            dividers: BTreeMap::new(),
            indices: HashMap::new(),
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

/// What Kotak's price socket says and hears.
struct Batches {
    address: String,
    user: String,
    token: AccessToken,
    /// What each segment's prices are over.
    dividers: BTreeMap<String, u32>,
    /// An index's name in its packets, in small letters, to the one it was
    /// asked for by.
    indices: HashMap<String, String>,
    clock: Arc<dyn Clock>,
    times: Times,
}

fn is_index(named: &Named) -> bool {
    matches!(
        named.instrument.exchange(),
        Exchange::NseIndex | Exchange::BseIndex
    )
}

/// The feed's own name for what FlintTrade's files call `key`. Only BSE's
/// currency segment is called otherwise.
fn theirs(key: &str) -> String {
    let currency = EXCHANGES
        .iter()
        .find(|(exchange, _)| *exchange == Exchange::Bcd);
    match (key.split_once('|'), currency) {
        (Some((segment, token)), Some((_, bcd))) if segment == *bcd => format!("bse_cd|{token}"),
        _ => key.to_owned(),
    }
}

fn ours(segment: &str, token: u32) -> String {
    let segment = if segment == "bse_cd" {
        to_kotakneo_exchange(Exchange::Bcd).unwrap_or(segment)
    } else {
        segment
    };
    format!("{segment}|{token}")
}

fn ask(action: &str, named: &[Named]) -> Vec<Message> {
    let kind = |named: &Named| match named.detail {
        _ if is_index(named) => "Indices",
        Detail::Depth => "Depth",
        _ => "Scrips",
    };
    let mut messages = Vec::new();
    for wanted in ["Indices", "Scrips", "Depth"] {
        let keys: Vec<String> = named
            .iter()
            .filter(|named| kind(named) == wanted)
            .map(|named| theirs(&named.key))
            .collect();
        for some in keys.chunks(MOST_ASKED) {
            let mut asked =
                json!({"event": format!("{action}{wanted}"), "inputtoken": some.join(",")});
            if wanted == "Indices" && action == "subscribe" {
                asked["auction"] = json!(false);
            }
            messages.push(Message::text(asked.to_string()));
        }
    }
    messages
}

/// One packet, read by where its fields are.
#[derive(Clone, Copy)]
struct Packet<'a>(&'a [u8]);

impl Packet<'_> {
    fn bytes<const N: usize>(self, at: usize) -> Option<[u8; N]> {
        self.0.get(at..at + N)?.try_into().ok()
    }

    fn u16(self, at: usize) -> Option<u16> {
        self.bytes(at).map(u16::from_le_bytes)
    }

    fn u32(self, at: usize) -> Option<u32> {
        self.bytes(at).map(u32::from_le_bytes)
    }

    fn i64(self, at: usize) -> Option<i64> {
        self.bytes(at).map(i64::from_le_bytes)
    }

    fn count(self, at: usize) -> Option<u64> {
        self.i64(at).and_then(|count| u64::try_from(count).ok())
    }

    fn rupees(self, at: usize, divider: u32) -> Option<Decimal> {
        // A price below zero is a mark for none.
        let price = self.bytes(at).map(i32::from_le_bytes)?;
        (price > 0)
            .then(|| Decimal::from(price).checked_div(Decimal::from(divider)))
            .flatten()
            .and_then(price::tidy)
    }
}

/// The packets of one message. A last one cut short is left out.
fn packets(mut message: &[u8]) -> Vec<Packet<'_>> {
    let mut all = Vec::new();
    while let Some(length) = Packet(message).u16(0).map(usize::from) {
        if length < HEADER || length > message.len() {
            break;
        }
        let (packet, rest) = message.split_at(length);
        all.push(Packet(packet));
        message = rest;
    }
    all
}

impl Batches {
    fn welcomed(&mut self, said: &Value) -> Heard {
        // Another layout than the one asked for cannot be read.
        if said["format"] != "native_batch" {
            return Heard::Over;
        }
        let exchanges = said["exchanges"].as_object().into_iter().flatten();
        self.dividers = exchanges
            .filter_map(|(name, about)| {
                let divider = u32::try_from(about["divider"].as_u64()?).ok()?;
                (divider > 0).then(|| (name.clone(), divider))
            })
            .collect();
        Heard::Ready
    }

    fn read(&mut self, packet: Packet<'_>, book: &Book) -> Option<Quote> {
        let code = packet.u16(2)?;
        let number = *packet.0.get(4)?;
        let (_, segment) = SEGMENTS.iter().find(|(id, _)| *id == number)?;
        let divider = self.dividers.get(*segment).copied().unwrap_or(DIVIDER);
        let token = packet.u32(HEADER)?;
        let now = self.clock.now();
        if code == INDEX && packet.0.len() >= INDEX_LEN {
            let name = packet.0.get(66..INDEX_LEN)?;
            let name = name.split(|byte| *byte == 0).next()?;
            let name = String::from_utf8_lossy(name).trim().to_lowercase();
            let key = self.indices.get(&format!("{segment}|{name}"))?;
            let named = book.of(key)?;
            return Some(Quote {
                instrument: named.instrument.clone(),
                detail: Some(named.detail),
                last_price: packet.rupees(29, divider),
                last_quantity: None,
                last_traded_at: self.times.read(packet.i64(33)?, now),
                previous_close: packet.rupees(17, divider),
                volume: None,
                open_interest: None,
                greeks: None,
                depth: Vec::new(),
            });
        }
        // A packet is told by its level: a share's or contract's has one of these.
        if !matches!(packet.0.get(5), Some(2 | 4 | 8 | 16)) || packet.0.len() < DEPTH {
            return None;
        }
        let named = book.of(&ours(segment, token))?;
        // The touch line always has one row a side, whatever it counts.
        let touch = packet.0.get(5) == Some(&4);
        let rows = |at: usize| packet.u32(at).and_then(|rows| usize::try_from(rows).ok());
        let (bids, asks) = if touch {
            (1, 1)
        } else {
            (rows(89)?, rows(93)?)
        };
        let row = |at: usize, of: usize, before: usize| {
            let start = (at < of).then(|| DEPTH + (before + at) * ROW);
            let level = start
                .and_then(|start| Some((packet.rupees(start + 8, divider)?, packet.count(start)?)));
            level.map_or((None, 0), |(price, quantity)| (Some(price), quantity))
        };
        let most = (packet.0.len() - DEPTH) / ROW;
        let depth = (0..bids.max(asks).min(most))
            .map(|at| {
                let (bid_price, bid_quantity) = row(at, bids, 0);
                let (ask_price, ask_quantity) = row(at, asks, bids);
                DepthLevel {
                    bid_price,
                    bid_quantity,
                    ask_price,
                    ask_quantity,
                }
            })
            .collect();
        Some(Quote {
            instrument: named.instrument.clone(),
            detail: Some(named.detail),
            last_price: packet.rupees(69, divider),
            last_quantity: packet.count(73),
            last_traded_at: self.times.read(packet.i64(37)?, now),
            previous_close: packet.rupees(57, divider),
            volume: packet.count(29),
            open_interest: packet.u32(103).map(u64::from),
            greeks: None,
            depth,
        })
    }
}

impl Talk for Batches {
    const READY_AT_ONCE: bool = false;

    /// The session is the account's address, session id, app key and token,
    /// and the address of its prices when the sign-in gave one.
    fn request(&self) -> Option<Request> {
        if self.user.is_empty() {
            return None;
        }
        let parts: Vec<&str> = self.token.expose().split(' ').collect();
        match parts[..] {
            [_, _, _, _] => self.address.as_str().into_client_request().ok(),
            [_, _, _, _, feed] => feed.into_client_request().ok(),
            _ => None,
        }
    }

    fn hello(&mut self) -> Vec<Message> {
        self.indices.clear();
        let parts: Vec<&str> = self.token.expose().split(' ').collect();
        let (Some(sid), Some(token)) = (parts.get(1), parts.get(3)) else {
            return Vec::new();
        };
        vec![Message::text(
            json!({
                "user": self.user,
                "auth": sid,
                "token": token,
                "format": "native_batch",
                "source": "NEOTRADEAPI",
                "platform": "Web",
                "version": "1.2.3",
                "sdk_version": 2,
                "sdk_date": "2026-08-07T09:41:17.667Z",
                "sessionValidation": false,
            })
            .to_string(),
        )]
    }

    fn asks(&mut self, stop: &[Named], start: &[Named]) -> Vec<Message> {
        for named in start.iter().filter(|named| is_index(named)) {
            self.indices
                .insert(named.key.to_lowercase(), named.key.clone());
        }
        let mut messages = ask("unsubscribe", stop);
        messages.extend(ask("subscribe", start));
        messages
    }

    fn hears(&mut self, said: &Message, book: &Book) -> Vec<Heard> {
        match said {
            Message::Text(text) => {
                let Ok(said) = serde_json::from_str::<Value>(text) else {
                    return Vec::new();
                };
                match said["message_code"].as_u64() {
                    Some(REFUSAL) => vec![Heard::Rejected],
                    Some(code) if WELCOME.contains(&code) => vec![self.welcomed(&said)],
                    _ => Vec::new(),
                }
            }
            Message::Binary(said) => {
                let quotes: Vec<Quote> = packets(said)
                    .into_iter()
                    .filter_map(|packet| self.read(packet, book))
                    .collect();
                if quotes.is_empty() {
                    return Vec::new();
                }
                vec![Heard::Quotes(quotes)]
            }
            _ => Vec::new(),
        }
    }
}
