//! Groww's prices, which it sends over NATS inside a WebSocket.
//!
//! The socket has a sign-in of its own: a key pair is made here, Groww's API
//! gives a pass for its public half, and the server's question is signed with
//! the private half. Nothing of it is kept after the connection.
//!
//! The price topic is the one Groww's own SDK reads. Volume and open interest
//! are on `price_detailed`, and depth on `book`, so those are asked for too
//! wherever more than the last price is wanted. A message says zero for what
//! it does not know, so what was last heard is kept. An index has a level and
//! a time alone. Groww gives no Greeks.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use flinttrade_core::codes::Exchange;
use flinttrade_feed::model::{DepthLevel, Detail, InstrumentId, Quote};
use flinttrade_feed::price;
use prost::Message as _;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::client::Request;

use super::hub::Clock;
use super::keys::FeedNames;
use super::socket::{self, Book, Heard, Named, Pace, Prepared, Talk};
use super::source::{EventSink, FeedConnection, FeedConnector, Unfit, Wants};
use super::times::Times;
use crate::link::{AccessToken, FeedCredential};

/// Groww's price socket.
pub const GROWW_SOCKET: &str = "wss://socket-api.groww.in";
/// Where Groww gives a pass to it.
pub const GROWW_PASS: &str = "https://api.groww.in/v1/api/apex/v1/socket/token/create/";

/// The most topics on one connection.
const MOST: usize = 1_000;
/// How long the pass may take.
const PASS_LIMIT: Duration = Duration::from_secs(10);
/// How often the server is asked whether it is there.
const BEAT: Duration = Duration::from_secs(20);
/// The most bytes kept of a message that is not whole yet.
const MOST_KEPT: usize = 1 << 20;
/// Depth levels read.
const LEVELS: usize = 5;

/// Groww's price socket.
pub struct GrowwFeed {
    address: String,
    pass: String,
    names: FeedNames,
    clock: Arc<dyn Clock>,
    pace: Pace,
}

impl GrowwFeed {
    /// At `address`, with its passes from `pass`, naming instruments by
    /// `names`.
    #[must_use]
    pub fn new(
        address: &str,
        pass: &str,
        names: FeedNames,
        clock: Arc<dyn Clock>,
        pace: Pace,
    ) -> Self {
        Self {
            address: address.to_owned(),
            pass: pass.to_owned(),
            names,
            clock,
            pace,
        }
    }
}

/// Groww's word for what trades on `exchange`, and for the exchange.
const fn place(exchange: Exchange) -> Option<(&'static str, &'static str)> {
    match exchange {
        Exchange::Nse => Some(("eq", "nse")),
        Exchange::Bse => Some(("eq", "bse")),
        Exchange::Nfo => Some(("fo", "nse")),
        Exchange::Bfo => Some(("fo", "bse")),
        Exchange::NseIndex => Some(("indices", "nse")),
        Exchange::BseIndex => Some(("indices", "bse")),
        _ => None,
    }
}

/// The topics an instrument is asked for on.
fn topics(instrument: &InstrumentId, detail: Detail) -> &'static [&'static str] {
    match instrument.exchange() {
        Exchange::NseIndex | Exchange::BseIndex => &["price"],
        _ if detail == Detail::Last => &["price"],
        _ => &["price", "price_detailed", "book"],
    }
}

impl FeedConnector for GrowwFeed {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        if let Some(other) = wants.keys().find(|id| place(id.exchange()).is_none()) {
            return Err(Unfit::Unsupported(other.clone()));
        }
        let all: usize = wants
            .iter()
            .map(|(id, detail)| topics(id, *detail).len())
            .sum();
        if all > MOST {
            return Err(Unfit::OverLimit);
        }
        Ok(())
    }

    fn gives_greeks(&self) -> bool {
        false
    }

    fn open(&self, credential: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection> {
        let talk = Nats {
            address: self.address.clone(),
            desk: self.pass.clone(),
            token: credential.token.clone(),
            pass: None,
            proved: false,
            signed: false,
            heard: Vec::new(),
            last_id: 0,
            asked: BTreeMap::new(),
            ids: HashMap::new(),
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

/// A way in to the socket: the key pair and Groww's pass for it.
struct Pass {
    key: Ed25519KeyPair,
    jwt: AccessToken,
}

/// What Groww's price socket says and hears.
struct Nats {
    address: String,
    desk: String,
    token: AccessToken,
    pass: Option<Pass>,
    /// Whether the server has taken the pass before.
    proved: bool,
    /// Whether this socket's question was answered.
    signed: bool,
    /// What has come of a message that is not whole yet.
    heard: Vec<u8>,
    last_id: u64,
    /// Each topic's number.
    asked: BTreeMap<String, u64>,
    /// The instrument each number is of.
    ids: HashMap<u64, String>,
    last: HashMap<String, Quote>,
    clock: Arc<dyn Clock>,
    times: Times,
}

/// A public key as NATS writes a user's: a `U`, the key and a check, in
/// letters and digits.
fn user_key(public: &[u8]) -> String {
    const LETTERS: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    const USER: u8 = 20 << 3;
    let mut raw = vec![USER];
    raw.extend_from_slice(public);
    let check = raw.iter().fold(0_u16, |check, byte| {
        (0..8).fold(check ^ (u16::from(*byte) << 8), |check, _| {
            let carry = check & 0x8000 != 0;
            (check << 1) ^ if carry { 0x1021 } else { 0 }
        })
    });
    raw.extend_from_slice(&check.to_le_bytes());
    raw.chunks(5)
        .flat_map(|some| {
            let whole = (0..5).fold(0_u64, |whole, at| {
                (whole << 8) | u64::from(some.get(at).copied().unwrap_or(0))
            });
            let letters = (some.len() * 8).div_ceil(5);
            (0..letters).map(move |at| {
                let letter = (whole >> (35 - 5 * at)) & 31;
                LETTERS
                    .get(usize::try_from(letter).unwrap_or(0))
                    .map_or('A', |letter| char::from(*letter))
            })
        })
        .collect()
}

fn topic(named: &Named, kind: &str) -> Option<String> {
    let (what, market) = place(named.instrument.exchange())?;
    let (_, token) = named.key.split_once('|')?;
    // A name that would be two words, or a pattern, is not a topic.
    if token.is_empty() || token.contains(|c: char| c.is_whitespace() || "*>".contains(c)) {
        return None;
    }
    Some(format!("/ld/{what}/{market}/{kind}.{token}"))
}

/// One of NATS's messages.
enum Said {
    Info(Value),
    Message { id: u64, body: Vec<u8> },
    Ping,
    Pong,
    Trouble(String),
}

/// Takes the next whole message off `heard`; `None` until there is one. What
/// means nothing here is passed over.
fn next(heard: &mut Vec<u8>) -> Option<Said> {
    loop {
        let end = heard.windows(2).position(|two| two == b"\r\n")?;
        let line = String::from_utf8_lossy(heard.get(..end)?).into_owned();
        let (verb, rest) = line.split_once([' ', '\t']).unwrap_or((&line, ""));
        let mut used = end + 2;
        let said = match verb.to_ascii_uppercase().as_str() {
            "INFO" => serde_json::from_str(rest).ok().map(Said::Info),
            "PING" => Some(Said::Ping),
            "PONG" => Some(Said::Pong),
            "-ERR" => Some(Said::Trouble(rest.to_ascii_lowercase())),
            // MSG <topic> <number> [<answer to>] <length>, then the body.
            "MSG" => {
                let words: Vec<&str> = rest.split_ascii_whitespace().collect();
                let id = words.get(1).and_then(|id| id.parse().ok());
                let length = words.last().and_then(|length| length.parse().ok());
                let (Some(id), Some(length)) = (id, length) else {
                    heard.clear();
                    return None;
                };
                let length: usize = length;
                if length > MOST_KEPT {
                    heard.clear();
                    return None;
                }
                let body = heard.get(used..used + length)?.to_vec();
                used += length + 2;
                if heard.len() < used {
                    return None;
                }
                Some(Said::Message { id, body })
            }
            _ => None,
        };
        heard.drain(..used);
        if said.is_some() {
            return said;
        }
    }
}

#[derive(Clone, PartialEq, prost::Message)]
struct LivePrice {
    #[prost(double, tag = "1")]
    at: f64,
    #[prost(double, tag = "5")]
    close: f64,
    #[prost(double, tag = "6")]
    volume: f64,
    #[prost(double, tag = "13")]
    last: f64,
    #[prost(double, tag = "14")]
    open_interest: f64,
}

#[derive(Clone, PartialEq, prost::Message)]
struct LiveIndex {
    #[prost(double, tag = "1")]
    at: f64,
    #[prost(double, tag = "2")]
    value: f64,
}

#[derive(Clone, PartialEq, prost::Message)]
struct Row {
    #[prost(double, tag = "1")]
    price: f64,
    #[prost(double, tag = "2")]
    quantity: f64,
}

#[derive(Clone, PartialEq, prost::Message)]
struct LiveDepth {
    #[prost(btree_map = "int32, message", tag = "2")]
    bids: BTreeMap<i32, Row>,
    #[prost(btree_map = "int32, message", tag = "3")]
    asks: BTreeMap<i32, Row>,
}

#[derive(Clone, PartialEq, prost::Message)]
struct Live {
    #[prost(message, optional, tag = "4")]
    price: Option<LivePrice>,
    #[prost(message, optional, tag = "5")]
    depth: Option<LiveDepth>,
    #[prost(message, optional, tag = "6")]
    index: Option<LiveIndex>,
}

/// A count sent as a float; `None` for none, which a message also says of
/// what it does not know.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "checked to be whole, above zero and within what a float counts exactly"
)]
fn count(said: f64) -> Option<u64> {
    const EXACT: f64 = 9_007_199_254_740_992.0;
    (said > 0.0 && said <= EXACT && said.fract() == 0.0).then_some(said as u64)
}

fn rupees(said: f64) -> Option<flinttrade_core::Decimal> {
    (said > 0.0).then(|| price::read(said)).flatten()
}

fn levels(depth: &LiveDepth) -> Vec<DepthLevel> {
    let side = |rows: &BTreeMap<i32, Row>| -> Vec<Row> {
        let traded = rows.values().filter(|row| row.price > 0.0);
        traded.take(LEVELS).cloned().collect()
    };
    let (bids, asks) = (side(&depth.bids), side(&depth.asks));
    let row = |side: &[Row], at: usize| {
        side.get(at).map_or((None, 0), |row| {
            (rupees(row.price), count(row.quantity).unwrap_or(0))
        })
    };
    (0..bids.len().max(asks.len()))
        .map(|at| {
            let (bid_price, bid_quantity) = row(&bids, at);
            let (ask_price, ask_quantity) = row(&asks, at);
            DepthLevel {
                bid_price,
                bid_quantity,
                ask_price,
                ask_quantity,
            }
        })
        .collect()
}

impl Nats {
    fn take(&mut self, id: u64, body: &[u8], book: &Book) -> Option<Quote> {
        let named = book.of(self.ids.get(&id)?)?;
        let live = Live::decode(body).ok()?;
        let known = self.last.entry(named.key.clone()).or_insert_with(|| Quote {
            instrument: named.instrument.clone(),
            detail: Some(named.detail),
            last_price: None,
            last_quantity: None,
            last_traded_at: None,
            previous_close: None,
            volume: None,
            open_interest: None,
            greeks: None,
            depth: Vec::new(),
        });
        let (at, last) = match (&live.price, &live.index) {
            (Some(price), _) => (price.at, price.last),
            (None, Some(index)) => (index.at, index.value),
            (None, None) => (0.0, 0.0),
        };
        if let Some(last) = rupees(last) {
            known.last_price = Some(last);
            let at = count(at.trunc()).and_then(|at| i64::try_from(at).ok());
            known.last_traded_at = at
                .and_then(|at| self.times.read(at, self.clock.now()))
                .or(known.last_traded_at);
        }
        if let Some(price) = live.price {
            known.previous_close = rupees(price.close).or(known.previous_close);
            known.volume = count(price.volume).or(known.volume);
            known.open_interest = count(price.open_interest).or(known.open_interest);
        }
        if let Some(depth) = live.depth {
            known.depth = levels(&depth);
        }
        Some(known.clone())
    }

    /// Answers the server's first question.
    fn sign_in(&self, about: &Value) -> Option<Message> {
        let pass = self.pass.as_ref()?;
        let nonce = about["nonce"].as_str().unwrap_or("");
        let signed = URL_SAFE_NO_PAD.encode(pass.key.sign(nonce.as_bytes()).as_ref());
        let who = json!({
            "verbose": false, "pedantic": false, "echo": true, "protocol": 1,
            "lang": "rust", "version": "1.0", "tls_required": false,
            "jwt": pass.jwt.expose(), "sig": signed,
        });
        Some(Message::binary(
            format!("CONNECT {who}\r\nPING\r\n").into_bytes(),
        ))
    }

    /// What the server's trouble comes to. A pass that worked before may only
    /// have run out, so another is asked for first.
    fn trouble(&mut self, said: &str) -> Option<Heard> {
        if !said.contains("auth") {
            return None;
        }
        self.pass = None;
        if self.proved {
            self.proved = false;
            return Some(Heard::Again);
        }
        Some(Heard::Rejected)
    }
}

impl Talk for Nats {
    const READY_AT_ONCE: bool = false;

    async fn prepare(&mut self) -> Prepared {
        if self.pass.is_some() {
            return Prepared::Yes;
        }
        let Ok(key) = Ed25519KeyPair::generate() else {
            return Prepared::NotNow;
        };
        let Ok(client) = reqwest::Client::builder()
            .timeout(PASS_LIMIT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
        else {
            return Prepared::NotNow;
        };
        let asked = json!({"socketKey": user_key(key.public_key().as_ref())});
        let answer = client
            .post(&self.desk)
            .bearer_auth(self.token.expose())
            .header("X-API-VERSION", "1.0")
            .header("Accept", "application/json")
            .header("Content-Type", "application/json")
            .body(asked.to_string())
            .send()
            .await;
        // Never the error's own words: they may quote what was sent.
        let Ok(answer) = answer else {
            return Prepared::NotNow;
        };
        if matches!(answer.status().as_u16(), 401 | 403) {
            return Prepared::Refused;
        }
        let Ok(text) = answer.text().await else {
            return Prepared::NotNow;
        };
        let said: Value = serde_json::from_str(&text).unwrap_or_default();
        let given = [&said["payload"]["token"], &said["token"]];
        let Some(jwt) = given.into_iter().find_map(Value::as_str) else {
            return Prepared::NotNow;
        };
        let jwt = AccessToken::new(jwt);
        self.pass = Some(Pass { key, jwt });
        Prepared::Yes
    }

    fn request(&self) -> Option<Request> {
        self.address.as_str().into_client_request().ok()
    }

    fn hello(&mut self) -> Vec<Message> {
        self.signed = false;
        self.heard.clear();
        self.asked.clear();
        self.ids.clear();
        self.last.clear();
        Vec::new()
    }

    fn asks(&mut self, stop: &[Named], start: &[Named]) -> Vec<Message> {
        let mut text = String::new();
        for named in stop {
            self.last.remove(&named.key);
            for kind in topics(&named.instrument, named.detail) {
                let number = topic(named, kind).and_then(|topic| self.asked.remove(&topic));
                if let Some(number) = number {
                    self.ids.remove(&number);
                    text.push_str(&format!("UNSUB {number}\r\n"));
                }
            }
        }
        for named in start {
            for kind in topics(&named.instrument, named.detail) {
                let Some(topic) = topic(named, kind) else {
                    continue;
                };
                self.last_id += 1;
                text.push_str(&format!("SUB {topic} {}\r\n", self.last_id));
                self.ids.insert(self.last_id, named.key.clone());
                self.asked.insert(topic, self.last_id);
            }
        }
        if text.is_empty() {
            return Vec::new();
        }
        vec![Message::binary(text.into_bytes())]
    }

    fn hears(&mut self, said: &Message, book: &Book) -> Vec<Heard> {
        match said {
            Message::Binary(said) => self.heard.extend_from_slice(said),
            Message::Text(said) => self.heard.extend_from_slice(said.as_bytes()),
            _ => return Vec::new(),
        }
        let mut all = Vec::new();
        let mut quotes = Vec::new();
        while let Some(said) = next(&mut self.heard) {
            match said {
                Said::Info(about) if !self.signed => {
                    self.signed = true;
                    all.extend(self.sign_in(&about).map(Heard::Say));
                }
                Said::Info(_) => {}
                Said::Ping => all.push(Heard::Say(Message::binary(b"PONG\r\n".to_vec()))),
                Said::Pong => {
                    self.proved = true;
                    all.push(Heard::Ready);
                }
                Said::Trouble(said) => all.extend(self.trouble(&said)),
                Said::Message { id, body } => quotes.extend(self.take(id, &body, book)),
            }
        }
        if self.heard.len() > MOST_KEPT {
            self.heard.clear();
        }
        if !quotes.is_empty() {
            all.push(Heard::Quotes(quotes));
        }
        all
    }

    fn beat(&self) -> Option<(Duration, Message)> {
        Some((BEAT, Message::binary(b"PING\r\n".to_vec())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_key_is_written_as_nats_writes_a_users() {
        // Worked out apart, with Python's own base32 and binascii.crc_hqx.
        let public: Vec<u8> = (0..32).collect();
        assert_eq!(
            user_key(&public),
            "UAAACAQDAQCQMBYIBEFAWDANBYHRAEISCMKBKFQXDAMRUGY4DUPB63NN"
        );
    }

    #[test]
    fn messages_are_read_whole_however_they_are_cut() {
        let all =
            b"INFO {\"nonce\":\"abc\"}\r\n+OK\r\nMSG /ld/eq/nse/price.1 7 5\r\na\r\nbc\r\nPING\r\n";
        let mut heard = Vec::new();
        let mut said = Vec::new();
        for byte in all {
            heard.push(*byte);
            while let Some(one) = next(&mut heard) {
                said.push(match one {
                    Said::Info(about) => format!("info {}", about["nonce"]),
                    Said::Message { id, body } => format!("{id} {}", body.len()),
                    Said::Ping => "ping".to_owned(),
                    Said::Pong => "pong".to_owned(),
                    Said::Trouble(said) => said,
                });
            }
        }
        assert_eq!(said, ["info \"abc\"", "7 5", "ping"]);
        assert!(heard.is_empty());
        // One whose length cannot be read is dropped with all that follows.
        let mut broken = b"MSG a b c\r\nPING\r\n".to_vec();
        assert!(next(&mut broken).is_none() && broken.is_empty());
    }
}
