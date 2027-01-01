//! Each broker's price connection against a pretend server on this computer:
//! no broker, no real credential.

#[path = "support/feed.rs"]
mod feed;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feed::{FakeClock, trading};
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{Detail, Frame, FrameKind, InstrumentId, Quote};
use flinttrade_host::link::{AccessToken, FeedCredential};
use flinttrade_host::prices::delta::DeltaFeed;
use flinttrade_host::prices::dhan::DhanFeed;
use flinttrade_host::prices::groww::GrowwFeed;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::prices::indmoney::IndMoneyFeed;
use flinttrade_host::prices::keys::FeedNames;
use flinttrade_host::prices::kotakneo::KotakNeoFeed;
use flinttrade_host::prices::socket::Pace;
use flinttrade_host::prices::source::{
    EventSink, FeedConnection, FeedConnector, SourceEvent, Unfit, Wants,
};
use flinttrade_host::prices::tradesmart::TradeSmartFeed;
use flinttrade_host::prices::zerodha::ZerodhaFeed;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use time::macros::date;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

const PACE: Pace = Pace {
    interval: Duration::from_millis(20),
    retries: 2,
};

fn id(text: &str) -> InstrumentId {
    text.parse().expect("an id")
}

fn wants(of: &[(&str, Detail)]) -> Wants {
    of.iter()
        .map(|(text, detail)| (id(text), *detail))
        .collect()
}

fn clock() -> Arc<dyn Clock> {
    Arc::new(FakeClock(Mutex::new(trading())))
}

/// Names that can be added to while a connection is open.
#[derive(Clone, Default)]
struct Known(Arc<Mutex<BTreeMap<InstrumentId, String>>>);

impl Known {
    fn of(names: &[(&str, &str)]) -> Self {
        let known = Self::default();
        for (instrument, name) in names {
            known.learn(instrument, name);
        }
        known
    }

    fn learn(&self, instrument: &str, name: &str) {
        let mut names = self.0.lock().expect("names");
        names.insert(id(instrument), name.to_owned());
    }

    fn names(&self) -> FeedNames {
        let known = self.clone();
        Arc::new(move |instrument, _| known.0.lock().expect("names").get(instrument).cloned())
    }
}

fn credential(token: &str, user: &str) -> FeedCredential {
    FeedCredential {
        token: AccessToken::new(token),
        user: user.to_owned(),
        expires_at: 4_102_444_800,
    }
}

/// A connection and what it tells its hub.
struct Line {
    connection: Box<dyn FeedConnection>,
    events: mpsc::UnboundedReceiver<(u64, SourceEvent)>,
}

fn open(feed: &dyn FeedConnector, credential: &FeedCredential) -> Line {
    let (tx, events) = mpsc::unbounded_channel();
    Line {
        connection: feed.open(credential, EventSink::new(1, tx)),
        events,
    }
}

impl Line {
    async fn next(&mut self) -> SourceEvent {
        let next = tokio::time::timeout(Duration::from_secs(10), self.events.recv());
        next.await.expect("in time").expect("an event").1
    }

    async fn frame(&mut self) -> Frame {
        match self.next().await {
            SourceEvent::Frame(frame) => *frame,
            other => panic!("a frame, not {other:?}"),
        }
    }

    async fn quote(&mut self, kind: FrameKind) -> Quote {
        let mut frame = self.frame().await;
        assert_eq!(frame.kind, kind);
        assert_eq!(frame.quotes.len(), 1, "{frame:?}");
        frame.quotes.remove(0)
    }
}

/// What Kite answers a sign-in that is over.
const KITE_REFUSAL: &str = r#"{"status":"error","message":"Authentication failed."}"#;

/// A pretend broker's socket server.
struct Server {
    listener: TcpListener,
}

type Peer = WebSocketStream<TcpStream>;

impl Server {
    async fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("listen");
        Self { listener }
    }

    fn address(&self) -> String {
        format!("ws://{}/", self.listener.local_addr().expect("address"))
    }

    /// Takes the next connection, and gives the address it asked for.
    async fn accept(&self) -> (Peer, String) {
        let (peer, asked, _) = self.take().await;
        (peer, asked)
    }

    /// Takes the next connection, and gives the sign-in it was sent with.
    async fn accept_signed(&self) -> (Peer, String) {
        let (peer, _, signed) = self.take().await;
        (peer, signed)
    }

    #[allow(clippy::result_large_err, reason = "the callback's own type")]
    async fn take(&self) -> (Peer, String, String) {
        let (stream, _) = tokio::time::timeout(Duration::from_secs(10), self.listener.accept())
            .await
            .expect("in time")
            .expect("a connection");
        let (mut asked, mut signed) = (String::new(), String::new());
        let take = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
            asked = request.uri().to_string();
            if let Some(sent) = request.headers().get("authorization") {
                signed = sent.to_str().expect("text").to_owned();
            }
            Ok(response)
        };
        let peer = tokio_tungstenite::accept_hdr_async(stream, take)
            .await
            .expect("a socket");
        (peer, asked, signed)
    }

    /// Refuses the next connection with `status`.
    #[allow(clippy::result_large_err, reason = "the callback's own type")]
    async fn refuse(&self, status: u16) {
        let (stream, _) = self.listener.accept().await.expect("a connection");
        let no = |_: &Request, _: Response| -> Result<Response, ErrorResponse> {
            let mut refusal = ErrorResponse::new(Some(KITE_REFUSAL.to_owned()));
            *refusal.status_mut() = status.try_into().expect("status");
            Err(refusal)
        };
        let _ = tokio_tungstenite::accept_hdr_async(stream, no).await;
    }
}

/// The next thing said that is neither a ping nor a pong.
async fn said(peer: &mut Peer) -> Message {
    loop {
        let next = tokio::time::timeout(Duration::from_secs(10), peer.next());
        let message = next.await.expect("in time").expect("open").expect("read");
        if !message.is_ping() && !message.is_pong() {
            return message;
        }
    }
}

async fn said_json(peer: &mut Peer) -> Value {
    serde_json::from_str(said(peer).await.to_text().expect("text")).expect("json")
}

async fn say(peer: &mut Peer, text: impl ToString) {
    peer.send(Message::text(text.to_string()))
        .await
        .expect("sent");
}

fn price(text: &str) -> Option<flinttrade_core::Decimal> {
    Some(text.parse().expect("a price"))
}

fn at(hour: u8, minute: u8, second: u8) -> IstDateTime {
    let time = time::Time::from_hms(hour, minute, second).expect("a time");
    IstDateTime::new(date!(2026 - 12 - 18), time)
}

// ---- Zerodha ----

/// One of Kite's `full` packets, of the contract `token`.
fn kite_full(token: u32, last: u32, traded: u32) -> Vec<u8> {
    let mut packet = Vec::new();
    for field in [
        token, last, 75, last, 120_000, 900, 800, 24_000, 25_500, 23_900, 24_400, traded, 56_000,
        0, 0, traded,
    ] {
        packet.extend(field.to_be_bytes());
    }
    for level in 0..10_u32 {
        let price = if level < 5 {
            last - 5 * (level + 1)
        } else {
            last + 5 * (level - 4)
        };
        // The last ask is empty.
        let (quantity, price) = if level == 9 {
            (0, 0)
        } else {
            (75 * (level + 1), price)
        };
        packet.extend(quantity.to_be_bytes());
        packet.extend(price.to_be_bytes());
        packet.extend([0, 3, 0, 0]);
    }
    packet
}

fn kite_frame(packets: &[Vec<u8>]) -> Message {
    let mut frame = u16::try_from(packets.len())
        .expect("few")
        .to_be_bytes()
        .to_vec();
    for packet in packets {
        frame.extend(u16::try_from(packet.len()).expect("short").to_be_bytes());
        frame.extend(packet);
    }
    Message::binary(frame)
}

fn seconds(at: IstDateTime) -> u32 {
    u32::try_from(at.as_offset().unix_timestamp()).expect("seconds")
}

#[tokio::test]
async fn zerodhas_ticker_gives_a_contracts_price_time_and_depth() {
    let server = Server::new().await;
    let known = Known::of(&[("NFO:35000", "8960002"), ("NSE_INDEX:Nifty 50", "256265")]);
    let feed = ZerodhaFeed::new(known.names(), clock()).at(server.address().parse().expect("url"));
    let mut line = open(&feed, &credential("app-key:day-token", "AB1234"));
    line.connection.hold(&wants(&[
        ("NFO:35000", Detail::Depth),
        ("NSE_INDEX:Nifty 50", Detail::Last),
    ]));

    let (mut peer, asked) = server.accept().await;
    assert!(asked.contains("api_key=app-key") && asked.contains("access_token=day-token"));
    assert_eq!(line.next().await, SourceEvent::Open);
    let mut modes = BTreeMap::new();
    while modes.len() < 2 {
        let ask = said_json(&mut peer).await;
        if ask["a"] == "mode" {
            for token in ask["v"][1].as_array().expect("tokens") {
                modes.insert(token.as_u64(), ask["v"][0].clone());
            }
        }
    }
    assert_eq!(
        modes,
        BTreeMap::from([
            (Some(256_265), json!("full")),
            (Some(8_960_002), json!("full"))
        ])
    );

    let traded = at(10, 29, 58);
    let packet = kite_full(8_960_002, 24_550, seconds(traded));
    peer.send(kite_frame(&[packet])).await.expect("sent");
    let quote = line.quote(FrameKind::Snapshot).await;
    assert_eq!(quote.instrument, id("NFO:35000"));
    assert_eq!(quote.detail, Some(Detail::Depth));
    assert_eq!(quote.last_price, price("245.50"));
    assert_eq!(quote.last_quantity, Some(75));
    assert_eq!(quote.last_traded_at, Some(traded));
    assert_eq!(quote.previous_close, price("244.00"));
    assert_eq!(
        (quote.volume, quote.open_interest),
        (Some(120_000), Some(56_000))
    );
    assert_eq!(quote.depth.len(), 5);
    assert_eq!(quote.depth[0].bid_price, price("245.45"));
    assert_eq!(
        (quote.depth[0].bid_quantity, quote.depth[0].ask_price),
        (75, price("245.55"))
    );
    assert_eq!(
        (quote.depth[4].ask_price, quote.depth[4].ask_quantity),
        (None, 0)
    );

    // The same contract again is a live change; one never asked for is not passed on.
    let other = kite_full(99_842, 100, seconds(traded));
    let packet = kite_full(8_960_002, 24_600, seconds(traded));
    peer.send(kite_frame(&[other, packet])).await.expect("sent");
    assert_eq!(
        line.quote(FrameKind::Live).await.last_price,
        price("246.00")
    );

    let stopped = line.connection.hold(&wants(&[("NFO:35000", Detail::Last)]));
    assert_eq!(stopped, [id("NSE_INDEX:Nifty 50")]);
    loop {
        let ask = said_json(&mut peer).await;
        if ask["a"] == "unsubscribe" {
            assert_eq!(ask["v"], json!([256_265]));
            break;
        }
    }
}

#[tokio::test]
async fn zerodha_is_asked_for_an_instrument_once_its_name_is_known() {
    let server = Server::new().await;
    let known = Known::default();
    let feed = ZerodhaFeed::new(known.names(), clock()).at(server.address().parse().expect("url"));
    let mut line = open(&feed, &credential("app-key:day-token", ""));
    line.connection.hold(&wants(&[("NFO:35000", Detail::Last)]));
    let (mut peer, _) = server.accept().await;
    assert_eq!(line.next().await, SourceEvent::Open);
    known.learn("NFO:35000", "8960002");
    assert_eq!(
        said_json(&mut peer).await,
        json!({"a": "subscribe", "v": [8_960_002]})
    );
}

#[tokio::test]
async fn a_sign_in_zerodha_refuses_ends_the_connection() {
    let server = Server::new().await;
    let feed = ZerodhaFeed::new(Known::default().names(), clock())
        .at(server.address().parse().expect("url"));
    let mut line = open(&feed, &credential("app-key:old-token", ""));
    server.refuse(403).await;
    assert_eq!(line.next().await, SourceEvent::Rejected);
    // One with no app key in it is refused without asking.
    let mut line = open(&feed, &credential("only-a-token", ""));
    assert_eq!(line.next().await, SourceEvent::Rejected);
}

#[test]
fn zerodha_serves_india_up_to_its_own_limit() {
    let feed = ZerodhaFeed::new(Known::default().names(), clock());
    let some = |count: u32| -> Wants {
        (0..count)
            .map(|n| (id(&format!("NFO:{n}")), Detail::Last))
            .collect()
    };
    assert_eq!(feed.fits(&some(3_000)), Ok(()));
    assert_eq!(feed.fits(&some(3_001)), Err(Unfit::OverLimit));
    assert_eq!(feed.fits(&wants(&[("MCX:5", Detail::Last)])), Ok(()));
    let crypto = wants(&[("CRYPTO:BTCUSD", Detail::Last)]);
    assert_eq!(
        feed.fits(&crypto),
        Err(Unfit::Unsupported(id("CRYPTO:BTCUSD")))
    );
}

// ---- TradeSmart ----

fn tradesmart(server: &Server, known: &Known) -> TradeSmartFeed {
    TradeSmartFeed::new(&server.address(), known.names(), clock(), PACE)
}

#[tokio::test]
async fn tradesmarts_socket_gives_whole_quotes_from_its_changes() {
    let server = Server::new().await;
    let known = Known::of(&[
        ("NFO:35000", "NFO|35000"),
        ("NSE_INDEX:Nifty 50", "NSE|26000"),
    ]);
    let mut line = open(
        &tradesmart(&server, &known),
        &credential("day-token", "TS1"),
    );
    line.connection.hold(&wants(&[
        ("NFO:35000", Detail::Greeks),
        ("NSE_INDEX:Nifty 50", Detail::Last),
    ]));
    let (mut peer, _) = server.accept().await;
    assert_eq!(
        said_json(&mut peer).await,
        json!({"t": "a", "uid": "TS1", "actid": "TS1", "source": "API", "accesstoken": "day-token"})
    );
    say(&mut peer, json!({"t": "ak", "uid": "TS1", "s": "OK"})).await;
    assert_eq!(line.next().await, SourceEvent::Open);
    assert_eq!(
        said_json(&mut peer).await,
        json!({"t": "t", "k": "NSE|26000"})
    );
    assert_eq!(
        said_json(&mut peer).await,
        json!({"t": "d", "k": "NFO|35000"})
    );

    let sent = seconds(at(10, 30, 1)).to_string();
    say(
        &mut peer,
        json!({"t": "dk", "e": "NFO", "tk": "35000", "lp": "245.50", "c": "244.00", "v": "120000",
            "oi": "56000", "ltt": "10:29:58", "ltq": "75", "ft": sent, "bp1": "245.45", "bq1": "150",
            "sp1": "42949672.95", "sq1": "75", "bp2": "245.40", "bq2": "300"}),
    )
    .await;
    let quote = line.quote(FrameKind::Snapshot).await;
    assert_eq!(quote.instrument, id("NFO:35000"));
    assert_eq!(quote.detail, Some(Detail::Greeks));
    assert_eq!(
        (quote.last_price, quote.previous_close),
        (price("245.50"), price("244.00"))
    );
    assert_eq!(quote.last_traded_at, Some(at(10, 29, 58)));
    assert_eq!(
        (quote.last_quantity, quote.volume),
        (Some(75), Some(120_000))
    );
    assert_eq!(quote.open_interest, Some(56_000));
    assert_eq!(
        (quote.depth[0].bid_price, quote.depth[0].bid_quantity),
        (price("245.45"), 150)
    );
    assert_eq!(
        quote.depth[0].ask_price, None,
        "at the market's opening price"
    );
    assert_eq!(quote.depth[1].bid_quantity, 300);

    // A change says only what changed.
    say(
        &mut peer,
        json!({"t": "df", "e": "NFO", "tk": "35000", "lp": "246.00", "ltt": "10:30:02", "ft": sent}),
    )
    .await;
    let quote = line.quote(FrameKind::Live).await;
    assert_eq!(
        (quote.last_price, quote.volume),
        (price("246.00"), Some(120_000))
    );
    assert_eq!(quote.last_traded_at, Some(at(10, 30, 2)));
    assert_eq!(quote.depth[1].bid_price, price("245.40"));

    say(
        &mut peer,
        json!({"t": "tk", "e": "NSE", "tk": "26000", "lp": "26010.35", "ft": sent}),
    )
    .await;
    let index = line.quote(FrameKind::Snapshot).await;
    assert_eq!(
        (index.last_price, index.last_traded_at),
        (price("26010.35"), Some(at(10, 30, 1)))
    );
    assert!(index.depth.is_empty());

    let stopped = line
        .connection
        .hold(&wants(&[("NSE_INDEX:Nifty 50", Detail::Last)]));
    assert_eq!(stopped, [id("NFO:35000")]);
    assert_eq!(
        said_json(&mut peer).await,
        json!({"t": "ud", "k": "NFO|35000"})
    );
}

#[tokio::test]
async fn a_lost_tradesmart_socket_opens_again_and_asks_again() {
    let server = Server::new().await;
    let known = Known::of(&[("NFO:35000", "NFO|35000")]);
    let mut line = open(
        &tradesmart(&server, &known),
        &credential("day-token", "TS1"),
    );
    line.connection.hold(&wants(&[("NFO:35000", Detail::Last)]));
    for _ in 0..2 {
        let (mut peer, _) = server.accept().await;
        said_json(&mut peer).await;
        say(&mut peer, json!({"t": "ak", "s": "OK"})).await;
        assert_eq!(line.next().await, SourceEvent::Open);
        assert_eq!(
            said_json(&mut peer).await,
            json!({"t": "d", "k": "NFO|35000"})
        );
        drop(peer);
        assert!(matches!(
            line.next().await,
            SourceEvent::Reconnecting { .. }
        ));
    }
    drop(server);
    assert_eq!(line.next().await, SourceEvent::Stopped);
}

#[tokio::test]
async fn a_sign_in_tradesmart_refuses_ends_the_connection() {
    let server = Server::new().await;
    let feed = tradesmart(&server, &Known::default());
    let mut line = open(&feed, &credential("old-token", "TS1"));
    let (mut peer, _) = server.accept().await;
    said_json(&mut peer).await;
    say(&mut peer, json!({"t": "ak", "s": "Not_Ok"})).await;
    assert_eq!(line.next().await, SourceEvent::Rejected);
    // One that does not say whose it is cannot be used.
    let mut line = open(&feed, &credential("day-token", ""));
    assert_eq!(line.next().await, SourceEvent::Rejected);
}

#[tokio::test]
async fn a_closed_connection_leaves_the_broker() {
    let server = Server::new().await;
    let line = open(
        &tradesmart(&server, &Known::default()),
        &credential("day-token", "TS1"),
    );
    let (mut peer, _) = server.accept().await;
    said_json(&mut peer).await;
    line.connection.close();
    let gone = tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(Ok(_)) = peer.next().await {}
    });
    gone.await.expect("closed");
}

// ---- Delta Exchange ----

fn delta(server: &Server) -> DeltaFeed {
    let names: FeedNames = Arc::new(|instrument, _| Some(instrument.token().to_owned()));
    DeltaFeed::new(&server.address(), names, clock(), PACE)
}

fn channel(name: &str, symbols: &[&str]) -> Value {
    json!({"name": name, "symbols": symbols})
}

/// What the real feed sent for an option on 1 January 2027, less its noise.
fn option_ticker() -> Value {
    json!({
        "d": [{
            "g": ["0.00467063", "0.00007677", "0.00003818", "-199.98006353", "0.02739803"],
            "i": 170_851, "m": "0.25630424", "m24hc": "-99.9792",
            "ohlc": [1184.0, 1390.0, 0.1, 0.1],
            "oi": ["533092", "19157124.6000"],
            "pb": ["0.10000000", "99.31819979"],
            "q": ["0.2", "42442", "0.1", "498311", null],
            "qiv": ["0.85636269", "0.80016908", "0.88028095"],
            "s": "C-BTC-50000-010127", "to": [109_525_072.753, 109_525_072.753],
        }],
        "sp": "49519.6", "sy": "C-BTC-50000-010127",
        "ts": 1_798_804_281_578_693_i64, "type": "ticker",
    })
}

#[tokio::test]
async fn deltas_feed_gives_an_options_price_greeks_and_last_trade() {
    let server = Server::new().await;
    let mut line = open(&delta(&server), &credential("key:secret", ""));
    line.connection
        .hold(&wants(&[("CRYPTO:C-BTC-50000-010127", Detail::Greeks)]));
    let (mut peer, _) = server.accept().await;
    assert_eq!(line.next().await, SourceEvent::Open);
    assert_eq!(
        said_json(&mut peer).await,
        json!({"type": "enable_heartbeat"})
    );
    // The feed is public: the account's key is never sent to it.
    assert_eq!(
        said_json(&mut peer).await,
        json!({"type": "subscribe", "payload": {"channels": [
            channel("ticker", &["C-BTC-50000-010127"]),
            channel("trades", &["C-BTC-50000-010127"]),
        ]}})
    );
    say(&mut peer, json!({"type": "heartbeat"})).await;
    say(&mut peer, option_ticker()).await;
    let quote = line.quote(FrameKind::Snapshot).await;
    assert_eq!(quote.instrument, id("CRYPTO:C-BTC-50000-010127"));
    assert_eq!(quote.last_price, price("0.10"));
    assert_eq!(quote.previous_close, price("1184.00"));
    assert_eq!(quote.open_interest, Some(533_092));
    assert_eq!(quote.last_traded_at, None, "its ticker does not say");
    let greeks = quote.greeks.expect("greeks");
    assert!((greeks.iv - 0.880_280_95).abs() < 1e-9);
    assert!((greeks.delta - 0.004_670_63).abs() < 1e-9);
    assert!((greeks.gamma - 0.000_076_77).abs() < 1e-9);
    assert!((greeks.theta + 199.980_063_53).abs() < 1e-9);
    assert!((greeks.vega - 0.027_398_03).abs() < 1e-9);
    assert_eq!(quote.depth.len(), 1);
    assert_eq!(
        (quote.depth[0].bid_price, quote.depth[0].bid_quantity),
        (price("0.10"), 498_311)
    );
    assert_eq!(
        (quote.depth[0].ask_price, quote.depth[0].ask_quantity),
        (price("0.20"), 42_442)
    );

    let traded = at(10, 29, 58);
    say(
        &mut peer,
        json!({
            "p": "0.2", "r": "m", "s": 176.0, "sy": "C-BTC-50000-010127",
            "t": traded.as_offset().unix_timestamp() * 1_000_000, "ts": 0, "type": "trades",
        }),
    )
    .await;
    let quote = line.quote(FrameKind::Live).await;
    assert_eq!(quote.last_price, price("0.20"));
    assert_eq!(quote.last_quantity, Some(176));
    assert_eq!(quote.last_traded_at, Some(traded));
    assert_eq!(
        quote.open_interest,
        Some(533_092),
        "what was said before stays"
    );
}

#[tokio::test]
async fn deltas_book_is_asked_for_only_where_depth_is_wanted() {
    let server = Server::new().await;
    let mut line = open(&delta(&server), &credential("key:secret", ""));
    line.connection.hold(&wants(&[
        ("CRYPTO:BTCUSD", Detail::Depth),
        ("CRYPTO:PEPEUSD", Detail::Last),
    ]));
    let (mut peer, _) = server.accept().await;
    assert_eq!(line.next().await, SourceEvent::Open);
    said_json(&mut peer).await;
    assert_eq!(
        said_json(&mut peer).await["payload"]["channels"],
        json!([
            channel("ticker", &["BTCUSD", "PEPEUSD"]),
            channel("trades", &["BTCUSD", "PEPEUSD"]),
            channel("ob_l2", &["BTCUSD"]),
        ])
    );
    say(
        &mut peer,
        json!({
            "a": [["49498.5", "2460"], ["49499.0", "3010"], ["49499.5", "3682"],
                  ["49500.0", "4550"], ["49500.5", "5818"], ["49501.0", "6740"]],
            "b": [["49498.0", "2041"], ["49497.5", "2496"]],
            "lts": 1, "sy": "BTCUSD", "ts": 1, "type": "ob_l2",
        }),
    )
    .await;
    let quote = line.quote(FrameKind::Snapshot).await;
    assert_eq!(quote.depth.len(), 5);
    assert_eq!(quote.depth[1].bid_price, price("49497.50"));
    assert_eq!(
        (quote.depth[2].bid_price, quote.depth[2].bid_quantity),
        (None, 0)
    );
    assert_eq!(quote.depth[4].ask_price, price("49500.50"));
    // A coin worth a tiny part of a dollar keeps every place.
    say(
        &mut peer,
        json!({
            "p": "0.00000412", "r": "t", "s": 1.0, "sy": "PEPEUSD",
            "t": 1_798_804_279_202_177_i64, "ts": 0, "type": "trades",
        }),
    )
    .await;
    assert_eq!(
        line.quote(FrameKind::Snapshot).await.last_price,
        price("0.00000412")
    );

    line.connection
        .hold(&wants(&[("CRYPTO:BTCUSD", Detail::Last)]));
    let left = said_json(&mut peer).await;
    assert_eq!(left["type"], "unsubscribe");
    assert_eq!(
        left["payload"]["channels"],
        json!([
            channel("ticker", &["BTCUSD", "PEPEUSD"]),
            channel("trades", &["BTCUSD", "PEPEUSD"]),
            channel("ob_l2", &["BTCUSD"]),
        ])
    );
}

#[test]
fn delta_holds_crypto_alone_and_a_hundred_books() {
    let names: FeedNames = Arc::new(|_, _| None);
    let feed = DeltaFeed::new("ws://127.0.0.1:9/", names, clock(), PACE);
    let share = id("NFO:35000");
    assert_eq!(
        feed.fits(&wants(&[("NFO:35000", Detail::Last)])),
        Err(Unfit::Unsupported(share))
    );
    let many = |count: usize, detail| -> Wants {
        (0..count)
            .map(|one| (id(&format!("CRYPTO:C{one}USD")), detail))
            .collect()
    };
    assert_eq!(feed.fits(&many(300, Detail::Greeks)), Ok(()));
    assert_eq!(feed.fits(&many(100, Detail::Depth)), Ok(()));
    assert_eq!(feed.fits(&many(101, Detail::Depth)), Err(Unfit::OverLimit));
}

// ---- Dhan ----

/// A server of Dhan's prices and one of its twenty levels.
async fn dhan() -> (Server, Server, DhanFeed, Known) {
    let (server, deep) = (Server::new().await, Server::new().await);
    let known = Known::of(&[
        ("NFO:35000", "NSE_FNO|35000"),
        ("NSE:INE002A01018", "NSE_EQ|2885"),
        ("MCX:466000", "MCX_COMM|466000"),
        ("NSE_INDEX:Nifty 50", "IDX_I|13"),
    ]);
    let (main, twenty) = (server.address(), deep.address());
    let address = |of: &str| of.trim_end_matches('/').to_owned();
    let feed = DhanFeed::new(
        &address(&main),
        &address(&twenty),
        known.names(),
        clock(),
        PACE,
    );
    (server, deep, feed, known)
}

fn dhan_head(code: u8, length: u16, segment: u8, token: u32) -> Vec<u8> {
    let mut packet = vec![code];
    packet.extend(length.to_le_bytes());
    packet.push(segment);
    packet.extend(token.to_le_bytes());
    packet
}

/// What Dhan's feed counts: the seconds to what an Indian clock showed.
fn on_indias_clock(at: IstDateTime) -> u32 {
    seconds(at) + 19_800
}

/// One of Dhan's `Full` packets of an NSE contract.
fn dhan_full(token: u32, last: f32, traded: IstDateTime) -> Message {
    let mut packet = dhan_head(8, 162, 2, token);
    packet.extend(last.to_le_bytes());
    packet.extend(75_u16.to_le_bytes());
    packet.extend(on_indias_clock(traded).to_le_bytes());
    packet.extend(last.to_le_bytes());
    for count in [120_000_u32, 900, 800, 56_000, 57_000, 55_000] {
        packet.extend(count.to_le_bytes());
    }
    for price in [240.0_f32, 245.0, 255.0, 239.0] {
        packet.extend(price.to_le_bytes());
    }
    for level in 0..5_u8 {
        packet.extend((75 * (u32::from(level) + 1)).to_le_bytes());
        packet.extend(150_u32.to_le_bytes());
        packet.extend([3, 0, 4, 0]);
        packet.extend((last - 0.5 - f32::from(level)).to_le_bytes());
        packet.extend((last + 0.5 + f32::from(level)).to_le_bytes());
    }
    Message::binary(packet)
}

fn dhan_close(segment: u8, token: u32, close: f32) -> Message {
    let mut packet = dhan_head(6, 16, segment, token);
    packet.extend(close.to_le_bytes());
    packet.extend(0_u32.to_le_bytes());
    Message::binary(packet)
}

/// One side of twenty levels of an NSE contract.
fn dhan_side(code: u8, token: u32, best: f64, step: f64) -> Vec<u8> {
    let mut message = 332_i16.to_le_bytes().to_vec();
    message.extend([code, 2]);
    message.extend(token.to_le_bytes());
    message.extend(1_u32.to_le_bytes());
    for level in 0..20_u32 {
        message.extend((best + step * f64::from(level)).to_le_bytes());
        message.extend((75 * (level + 1)).to_le_bytes());
        message.extend(2_u32.to_le_bytes());
    }
    message
}

fn dhan_asked(code: u8, named: &[(&str, &str)]) -> Value {
    let list: Vec<Value> = named
        .iter()
        .map(|(segment, token)| json!({"ExchangeSegment": segment, "SecurityId": token}))
        .collect();
    json!({"RequestCode": code, "InstrumentCount": list.len(), "InstrumentList": list})
}

#[tokio::test]
async fn dhans_socket_gives_a_contracts_price_previous_close_and_depth() {
    let (server, _deep, feed, _) = dhan().await;
    let mut line = open(&feed, &credential("day/token", "1100"));
    line.connection.hold(&wants(&[
        ("NFO:35000", Detail::Greeks),
        ("NSE_INDEX:Nifty 50", Detail::Last),
    ]));
    let (mut peer, asked) = server.accept().await;
    assert!(
        asked.ends_with("?version=2&token=day%2Ftoken&clientId=1100&authType=2"),
        "{asked}"
    );
    assert_eq!(line.next().await, SourceEvent::Open);
    assert_eq!(
        said_json(&mut peer).await,
        dhan_asked(15, &[("IDX_I", "13")]),
        "an index has its last price alone"
    );
    assert_eq!(
        said_json(&mut peer).await,
        dhan_asked(21, &[("NSE_FNO", "35000")])
    );

    // A close alone is not a price yet.
    peer.send(dhan_close(2, 35_000, 244.0)).await.expect("sent");
    let traded = at(10, 29, 58);
    peer.send(dhan_full(35_000, 245.5, traded))
        .await
        .expect("sent");
    let quote = line.quote(FrameKind::Snapshot).await;
    assert_eq!(quote.instrument, id("NFO:35000"));
    assert_eq!(quote.detail, Some(Detail::Greeks));
    assert_eq!(quote.last_price, price("245.50"));
    assert_eq!(quote.last_quantity, Some(75));
    assert_eq!(quote.last_traded_at, Some(traded));
    assert_eq!(
        quote.previous_close,
        price("244.00"),
        "not the day's own close, which its packet carries"
    );
    assert_eq!(
        (quote.volume, quote.open_interest),
        (Some(120_000), Some(56_000))
    );
    assert_eq!(quote.depth.len(), 5);
    assert_eq!(
        (quote.depth[1].bid_price, quote.depth[1].bid_quantity),
        (price("244.00"), 150)
    );
    assert_eq!(quote.depth[4].ask_price, price("250.00"));

    let mut ticker = dhan_head(2, 16, 0, 13);
    ticker.extend(26_010.35_f32.to_le_bytes());
    ticker.extend(on_indias_clock(traded).to_le_bytes());
    peer.send(Message::binary(ticker)).await.expect("sent");
    let index = line.quote(FrameKind::Snapshot).await;
    assert_eq!(
        (index.instrument, index.last_price, index.last_traded_at),
        (id("NSE_INDEX:Nifty 50"), price("26010.35"), Some(traded))
    );

    line.connection
        .hold(&wants(&[("NSE_INDEX:Nifty 50", Detail::Last)]));
    assert_eq!(
        said_json(&mut peer).await,
        dhan_asked(22, &[("NSE_FNO", "35000")])
    );
}

#[tokio::test]
async fn dhans_second_socket_gives_twenty_levels_where_depth_is_wanted() {
    let (server, deep, feed, _) = dhan().await;
    let mut line = open(&feed, &credential("day-token", "1100"));
    line.connection.hold(&wants(&[
        ("NFO:35000", Detail::Depth),
        ("NSE:INE002A01018", Detail::Last),
        ("MCX:466000", Detail::Depth),
    ]));
    let (mut peer, _) = server.accept().await;
    assert_eq!(line.next().await, SourceEvent::Open);
    let (mut twenty, asked) = deep.accept().await;
    assert!(
        asked.ends_with("?token=day-token&clientId=1100&authType=2"),
        "{asked}"
    );
    assert_eq!(
        said_json(&mut twenty).await,
        dhan_asked(23, &[("NSE_FNO", "35000")]),
        "NSE alone has them, and only what depth is wanted of"
    );
    peer.send(dhan_full(35_000, 245.5, at(10, 29, 58)))
        .await
        .expect("sent");
    assert_eq!(line.quote(FrameKind::Snapshot).await.depth.len(), 5);

    let mut both = dhan_side(41, 35_000, 245.0, -0.05);
    both.extend(dhan_side(51, 35_000, 246.0, 0.05));
    twenty.send(Message::binary(both)).await.expect("sent");
    // The second socket counts its own first message as a snapshot.
    let quote = line.frame().await.quotes.remove(0);
    assert_eq!(quote.last_price, price("245.50"));
    assert_eq!(quote.depth.len(), 20);
    assert_eq!(
        (quote.depth[19].bid_price, quote.depth[19].bid_quantity),
        (price("244.05"), 1_500)
    );
    assert_eq!(quote.depth[1].ask_price, price("246.05"));

    // They stay when the next price comes, and losing them loses no price.
    peer.send(dhan_full(35_000, 246.0, at(10, 29, 59)))
        .await
        .expect("sent");
    assert_eq!(line.quote(FrameKind::Live).await.depth.len(), 20);
    drop((twenty, deep));
    tokio::time::sleep(Duration::from_millis(200)).await;
    peer.send(dhan_full(35_000, 246.5, at(10, 30, 0)))
        .await
        .expect("sent");
    assert_eq!(
        line.quote(FrameKind::Live).await.last_price,
        price("246.50")
    );
}

#[tokio::test]
async fn what_dhan_ends_a_connection_for_is_told_apart() {
    for (reason, comes_to) in [
        (806_u16, SourceEvent::Stopped),
        (807, SourceEvent::Rejected),
        (808, SourceEvent::Rejected),
        (809, SourceEvent::Rejected),
    ] {
        let (server, _deep, feed, _) = dhan().await;
        let mut line = open(&feed, &credential("old-token", "1100"));
        let (mut peer, _) = server.accept().await;
        assert_eq!(line.next().await, SourceEvent::Open);
        let mut end = dhan_head(50, 10, 0, 0);
        end.extend(reason.to_le_bytes());
        peer.send(Message::binary(end)).await.expect("sent");
        assert_eq!(line.next().await, comes_to, "{reason}");
    }
    // One that does not say whose it is cannot be used.
    let (_server, _deep, feed, _) = dhan().await;
    let mut line = open(&feed, &credential("day-token", ""));
    assert_eq!(line.next().await, SourceEvent::Rejected);
}

// ---- INDmoney ----

fn indmoney(server: &Server, known: &Known) -> IndMoneyFeed {
    IndMoneyFeed::new(&server.address(), known.names(), clock(), PACE)
}

#[tokio::test]
async fn indmoneys_socket_gives_prices_depth_and_an_indexs_level() {
    let server = Server::new().await;
    let known = Known::of(&[
        ("NFO:35000", "NFO:35000"),
        ("NSE_INDEX:Nifty 50", "NIDX:26000"),
    ]);
    let mut line = open(&indmoney(&server, &known), &credential("day-token", ""));
    line.connection.hold(&wants(&[
        ("NFO:35000", Detail::Depth),
        ("NSE_INDEX:Nifty 50", Detail::Last),
    ]));
    let (mut peer, signed) = server.accept_signed().await;
    assert_eq!(signed, "day-token");
    assert_eq!(line.next().await, SourceEvent::Open);
    for asked in [
        json!({"action": "subscribe", "mode": "quote", "instruments": ["NIDX:26000"]}),
        json!({"action": "subscribe", "mode": "full", "instruments": ["NFO:35000"]}),
        json!({"action": "subscribe", "mode": "depth", "level": 5, "instruments": ["NFO:35000"]}),
    ] {
        assert_eq!(said_json(&mut peer).await, asked);
    }

    let traded = at(10, 29, 58);
    let millis = i64::from(seconds(traded)) * 1_000;
    say(
        &mut peer,
        json!({"mode": "full", "instrument": "35000", "timestamp": millis + 9, "data": {
            "ltp": 245.5, "ltt": millis, "ltq": 75, "volume": 120_000, "oi": 56_000,
            "close": 245.5, "prev_close": 244.0,
        }}),
    )
    .await;
    let quote = line.quote(FrameKind::Snapshot).await;
    assert_eq!(quote.instrument, id("NFO:35000"));
    assert_eq!(
        (quote.last_price, quote.previous_close),
        (price("245.50"), price("244.00"))
    );
    assert_eq!(
        (quote.last_quantity, quote.volume, quote.open_interest),
        (Some(75), Some(120_000), Some(56_000))
    );
    assert_eq!(quote.last_traded_at, Some(traded));

    // A message may be written as text inside text.
    let depth = json!({"mode": "depth", "instrument": "35000", "data": {
        "bids": [{"price": 245.45, "quantity": 150}, {"price": 245.4, "quantity": 300}],
        "asks": [{"price": 245.55, "quantity": 75}],
    }});
    say(&mut peer, json!(depth.to_string())).await;
    let quote = line.quote(FrameKind::Live).await;
    assert_eq!(quote.last_price, price("245.50"));
    assert_eq!(quote.depth.len(), 2);
    assert_eq!(
        (quote.depth[1].bid_price, quote.depth[1].ask_price),
        (price("245.40"), None)
    );

    say(
        &mut peer,
        json!({"mode": "quote", "instrument": "26000", "timestamp": millis, "data": {
            "open": 25_900.0, "close": 26_010.35, "prev_close": 25_950.1,
        }}),
    )
    .await;
    let index = line.quote(FrameKind::Snapshot).await;
    assert_eq!(
        (index.last_price, index.previous_close, index.last_traded_at),
        (price("26010.35"), price("25950.10"), Some(traded))
    );
}

#[tokio::test]
async fn a_price_indmoney_sends_of_either_of_two_instruments_is_of_neither() {
    let server = Server::new().await;
    let known = Known::of(&[
        ("NSE:A", "NSE:500"),
        ("BSE:B", "BSE:500"),
        ("NSE:C", "NSE:7"),
    ]);
    let mut line = open(&indmoney(&server, &known), &credential("day-token", ""));
    line.connection.hold(&wants(&[
        ("NSE:A", Detail::Last),
        ("BSE:B", Detail::Last),
        ("NSE:C", Detail::Last),
    ]));
    let (mut peer, _) = server.accept().await;
    assert_eq!(line.next().await, SourceEvent::Open);
    said_json(&mut peer).await;
    for (token, last) in [("500", 10.0), ("7", 20.0)] {
        say(
            &mut peer,
            json!({"mode": "full", "instrument": token, "data": {"ltp": last}}),
        )
        .await;
    }
    let quote = line.quote(FrameKind::Snapshot).await;
    assert_eq!(
        (quote.instrument, quote.last_price),
        (id("NSE:C"), price("20.00"))
    );
    // With one of them left, the token is its own again.
    line.connection
        .hold(&wants(&[("BSE:B", Detail::Last), ("NSE:C", Detail::Last)]));
    said_json(&mut peer).await;
    say(
        &mut peer,
        json!({"mode": "full", "instrument": "500", "data": {"ltp": 11.0}}),
    )
    .await;
    assert_eq!(
        line.quote(FrameKind::Snapshot).await.instrument,
        id("BSE:B")
    );
}

#[tokio::test]
async fn a_sign_in_indmoney_refuses_ends_the_connection() {
    let server = Server::new().await;
    let feed = indmoney(&server, &Known::default());
    let mut line = open(&feed, &credential("old-token", ""));
    server.refuse(401).await;
    assert_eq!(line.next().await, SourceEvent::Rejected);
}

// ---- Kotak Neo ----

/// A Kotak session: its site, session id, app key and token, and where its
/// prices are.
fn kotak_session(server: &Server) -> String {
    format!(
        "https://e22.kotaksecurities.com trade-sid app-key day-token {}",
        server.address()
    )
}

fn kotak(known: &Known) -> KotakNeoFeed {
    KotakNeoFeed::new("ws://127.0.0.1:9/", known.names(), clock(), PACE)
}

fn kotak_packet(code: u16, exchange: u8, level: u8, body: &[u8]) -> Vec<u8> {
    let length = u16::try_from(9 + body.len()).expect("short");
    let mut packet = length.to_le_bytes().to_vec();
    packet.extend(code.to_le_bytes());
    packet.extend([exchange, level, 0, 0, 0]);
    packet.extend(body);
    packet
}

/// One of Kotak's whole packets of an NSE contract, with two bids and an
/// offer.
fn kotak_picture(token: u32, last: i32, traded: IstDateTime) -> Vec<u8> {
    let mut body = token.to_le_bytes().to_vec();
    for count in [
        900_i64,
        800,
        120_000,
        i64::from(seconds(traded)),
        -2_209_008_600,
    ] {
        body.extend(count.to_le_bytes());
    }
    for price in [24_000, 24_400, 25_500, 23_900, last] {
        body.extend(price.to_le_bytes());
    }
    body.extend(75_i64.to_le_bytes());
    for field in [last, 0, 2, 1] {
        body.extend(field.to_le_bytes());
    }
    body.extend(0_i16.to_le_bytes());
    body.extend(61_i32.to_le_bytes());
    body.extend(56_000_u32.to_le_bytes());
    body.extend(0_f64.to_le_bytes());
    body.extend([0; 24]);
    body.push(2);
    body.extend([0; 4]);
    for (quantity, price) in [(150_i64, last - 5), (300, last - 10), (75, last + 5)] {
        body.extend(quantity.to_le_bytes());
        body.extend(price.to_le_bytes());
        body.extend(3_i32.to_le_bytes());
    }
    kotak_packet(7208, 2, 8, &body)
}

fn kotak_index(name: &str, value: i32, at: IstDateTime) -> Vec<u8> {
    let mut body = 26_000_u32.to_le_bytes().to_vec();
    for price in [2_590_000, 2_595_010, 2_605_000, 2_588_000, value] {
        body.extend(price.to_le_bytes());
    }
    body.extend(u64::from(seconds(at)).to_le_bytes());
    body.extend([0; 12]);
    body.extend(0_f64.to_le_bytes());
    body.push(2);
    body.extend([0; 4]);
    let mut text = name.as_bytes().to_vec();
    text.resize(21, 0);
    body.extend(text);
    kotak_packet(7207, 1, 0, &body)
}

fn kotak_welcome() -> Value {
    json!({"message_code": 1117, "format": "native_batch",
        "exchanges": {"nse_cm": {"value": 1, "divider": 100},
                      "nse_fo": {"value": 2, "divider": 100}}})
}

#[tokio::test]
async fn kotaks_socket_gives_prices_depth_and_an_indexs_level() {
    let server = Server::new().await;
    let known = Known::of(&[
        ("NFO:35000", "nse_fo|35000"),
        ("NSE:INE002A01018", "nse_cm|2885"),
        ("NSE_INDEX:Nifty 50", "nse_cm|Nifty 50"),
    ]);
    let session = kotak_session(&server);
    let mut line = open(&kotak(&known), &credential(&session, "AB123"));
    line.connection.hold(&wants(&[
        ("NFO:35000", Detail::Depth),
        ("NSE:INE002A01018", Detail::Last),
        ("NSE_INDEX:Nifty 50", Detail::Last),
    ]));
    let (mut peer, _) = server.accept().await;
    let hello = said_json(&mut peer).await;
    for (name, value) in [
        ("user", "AB123"),
        ("auth", "trade-sid"),
        ("token", "day-token"),
        ("format", "native_batch"),
    ] {
        assert_eq!(hello[name], value, "{name}");
    }
    say(&mut peer, kotak_welcome()).await;
    assert_eq!(line.next().await, SourceEvent::Open);
    for asked in [
        json!({"event": "subscribeIndices", "inputtoken": "nse_cm|Nifty 50", "auction": false}),
        json!({"event": "subscribeScrips", "inputtoken": "nse_cm|2885"}),
        json!({"event": "subscribeDepth", "inputtoken": "nse_fo|35000"}),
    ] {
        assert_eq!(said_json(&mut peer).await, asked);
    }

    let traded = at(10, 29, 58);
    let mut batch = kotak_picture(35_000, 24_550, traded);
    batch.extend(kotak_index("NIFTY 50", 2_601_035, traded));
    // The last is cut short, and is left out.
    batch.extend(&kotak_picture(35_000, 1, traded)[..40]);
    peer.send(Message::binary(batch)).await.expect("sent");
    let frame = line.frame().await;
    let [quote, index] = &frame.quotes[..] else {
        panic!("two quotes, not {frame:?}");
    };
    assert_eq!(quote.instrument, id("NFO:35000"));
    assert_eq!(
        (quote.last_price, quote.previous_close),
        (price("245.50"), price("244.00"))
    );
    assert_eq!(
        (quote.last_quantity, quote.volume, quote.open_interest),
        (Some(75), Some(120_000), Some(56_000))
    );
    assert_eq!(quote.last_traded_at, Some(traded));
    assert_eq!(quote.depth.len(), 2);
    assert_eq!(
        (quote.depth[1].bid_price, quote.depth[1].bid_quantity),
        (price("245.40"), 300)
    );
    assert_eq!(
        (quote.depth[0].ask_price, quote.depth[1].ask_price),
        (price("245.55"), None)
    );
    assert_eq!(
        (&index.instrument, index.last_price, index.previous_close),
        (
            &id("NSE_INDEX:Nifty 50"),
            price("26010.35"),
            price("25950.10")
        )
    );

    line.connection
        .hold(&wants(&[("NSE:INE002A01018", Detail::Last)]));
    assert_eq!(
        said_json(&mut peer).await,
        json!({"event": "unsubscribeIndices", "inputtoken": "nse_cm|Nifty 50"})
    );
}

#[tokio::test]
async fn kotaks_refusal_and_another_layout_end_the_connection() {
    for (answer, comes_to) in [
        (json!({"message_code": 1120}), SourceEvent::Rejected),
        (
            json!({"message_code": 1119, "format": "native_fallback"}),
            SourceEvent::Stopped,
        ),
    ] {
        let server = Server::new().await;
        let session = kotak_session(&server);
        let mut line = open(&kotak(&Known::default()), &credential(&session, "AB123"));
        let (mut peer, _) = server.accept().await;
        said_json(&mut peer).await;
        say(&mut peer, answer).await;
        assert_eq!(line.next().await, comes_to);
    }
    // A session that is not one of Kotak's is refused without asking.
    let mut line = open(&kotak(&Known::default()), &credential("a-token", "AB123"));
    assert_eq!(line.next().await, SourceEvent::Rejected);
}

// ---- Groww ----

/// Answers one call for a pass, and gives what was sent.
async fn pass(desk: &TcpListener, status: &str, answer: Value) -> String {
    let (mut stream, _) = desk.accept().await.expect("a call");
    let mut asked = Vec::new();
    let mut some = [0; 4_096];
    while !String::from_utf8_lossy(&asked).contains("socketKey\":\"") || !asked.ends_with(b"}") {
        let read = stream.read(&mut some).await.expect("read");
        assert!(read > 0, "the call was cut");
        asked.extend(&some[..read]);
    }
    let body = answer.to_string();
    let length = body.len();
    let answer = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {length}\r\n\
         connection: close\r\n\r\n{body}"
    );
    stream.write_all(answer.as_bytes()).await.expect("sent");
    String::from_utf8(asked).expect("text")
}

/// What the socket was sent, as NATS's lines.
async fn said_lines(peer: &mut Peer) -> Vec<String> {
    let said = said(peer).await.into_data();
    let text = String::from_utf8(said.to_vec()).expect("text");
    text.split_terminator("\r\n").map(str::to_owned).collect()
}

fn double(tag: u8, value: f64) -> Vec<u8> {
    let mut field = vec![tag << 3 | 1];
    field.extend(value.to_le_bytes());
    field
}

fn inside(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut field = vec![tag << 3 | 2];
    let mut length = body.len();
    while length > 127 {
        field.push(u8::try_from(length & 127).expect("small") | 128);
        length >>= 7;
    }
    field.push(u8::try_from(length).expect("small"));
    field.extend(body);
    field
}

fn nats(topic: &str, number: &str, body: &[u8]) -> Message {
    let mut said = format!("MSG {topic} {number} {}\r\n", body.len()).into_bytes();
    said.extend(body);
    said.extend(b"\r\n");
    Message::binary(said)
}

#[tokio::test]
async fn growws_socket_gives_prices_volume_depth_and_an_indexs_level() {
    let server = Server::new().await;
    let desk = TcpListener::bind("127.0.0.1:0").await.expect("listen");
    let known = Known::of(&[
        ("NFO:35000", "NSE_FNO|35000"),
        ("NSE_INDEX:Nifty 50", "NSE_CASH|NIFTY"),
    ]);
    let feed = GrowwFeed::new(
        &server.address(),
        &format!("http://{}/pass", desk.local_addr().expect("address")),
        known.names(),
        clock(),
        PACE,
    );
    let mut line = open(&feed, &credential("day-token", ""));
    line.connection.hold(&wants(&[
        ("NFO:35000", Detail::Greeks),
        ("NSE_INDEX:Nifty 50", Detail::Last),
    ]));
    let given = json!({"status": "SUCCESS", "payload": {"token": "a.pass", "subscriptionId": "s"}});
    let asked = pass(&desk, "200 OK", given).await;
    assert!(
        asked
            .to_ascii_lowercase()
            .contains("authorization: bearer day-token"),
        "{asked}"
    );
    let (mut peer, _) = server.accept().await;
    say(&mut peer, "INFO {\"nonce\":\"a-question\"}\r\n").await;
    let lines = said_lines(&mut peer).await;
    let signed: Value =
        serde_json::from_str(lines[0].strip_prefix("CONNECT ").expect("a sign-in")).expect("json");
    assert_eq!(signed["jwt"], "a.pass");
    assert_eq!(signed["sig"].as_str().expect("signed").len(), 86);
    assert_eq!(lines[1], "PING");
    say(&mut peer, "PONG\r\n").await;
    assert_eq!(line.next().await, SourceEvent::Open);
    let lines = said_lines(&mut peer).await;
    let number = |topic: &str| {
        let asked = lines.iter().find_map(|line| {
            let rest = line.strip_prefix("SUB ")?.strip_prefix(topic)?;
            Some(rest.trim().to_owned())
        });
        asked.unwrap_or_else(|| panic!("{topic} is not in {lines:?}"))
    };
    assert_eq!(lines.len(), 4);
    let topics = [
        "/ld/fo/nse/price.35000",
        "/ld/fo/nse/price_detailed.35000",
        "/ld/fo/nse/book.35000",
        "/ld/indices/nse/price.NIFTY",
    ];
    let [short, whole, book, index] = topics.map(number);

    let traded = at(10, 29, 58);
    let millis = f64::from(seconds(traded)) * 1_000.0;
    let fields = [
        double(1, millis),
        double(5, 244.0),
        double(6, 120_000.0),
        double(13, 245.5),
        double(14, 56_000.0),
    ];
    peer.send(nats(topics[1], &whole, &inside(4, &fields.concat())))
        .await
        .expect("sent");
    let quote = line.quote(FrameKind::Snapshot).await;
    assert_eq!(quote.instrument, id("NFO:35000"));
    assert_eq!(
        (quote.last_price, quote.previous_close),
        (price("245.50"), price("244.00"))
    );
    assert_eq!(
        (quote.volume, quote.open_interest),
        (Some(120_000), Some(56_000))
    );
    assert_eq!(quote.last_traded_at, Some(traded));

    // A shorter message leaves what it does not say as it was.
    let fields = [double(1, millis + 1_000.0), double(13, 246.0)].concat();
    peer.send(nats(topics[0], &short, &inside(4, &fields)))
        .await
        .expect("sent");
    let quote = line.quote(FrameKind::Live).await;
    assert_eq!(
        (quote.last_price, quote.volume, quote.last_traded_at),
        (price("246.00"), Some(120_000), Some(at(10, 29, 59)))
    );

    let row = |at: u8, price: f64, quantity: f64| {
        let row = [double(1, price), double(2, quantity)].concat();
        [vec![1 << 3, at], inside(2, &row)].concat()
    };
    let depth = [
        inside(2, &row(2, 245.4, 300.0)),
        inside(2, &row(1, 245.45, 150.0)),
        inside(3, &row(1, 245.55, 75.0)),
    ]
    .concat();
    peer.send(nats(topics[2], &book, &inside(5, &depth)))
        .await
        .expect("sent");
    let quote = line.quote(FrameKind::Live).await;
    assert_eq!(quote.last_price, price("246.00"));
    assert_eq!(
        (quote.depth[0].bid_price, quote.depth[0].bid_quantity),
        (price("245.45"), 150)
    );
    assert_eq!(
        (quote.depth[0].ask_price, quote.depth[1].bid_price),
        (price("245.55"), price("245.40"))
    );

    let level = [double(1, millis), double(2, 26_010.35)].concat();
    peer.send(nats(topics[3], &index, &inside(6, &level)))
        .await
        .expect("sent");
    assert_eq!(
        line.quote(FrameKind::Snapshot).await.last_price,
        price("26010.35")
    );

    say(&mut peer, "PING\r\n").await;
    assert_eq!(said_lines(&mut peer).await, ["PONG"]);
    line.connection
        .hold(&wants(&[("NFO:35000", Detail::Greeks)]));
    assert_eq!(said_lines(&mut peer).await, [format!("UNSUB {index}")]);
}

#[tokio::test]
async fn a_sign_in_groww_refuses_ends_the_connection() {
    let server = Server::new().await;
    let desk = TcpListener::bind("127.0.0.1:0").await.expect("listen");
    let at = format!("http://{}/pass", desk.local_addr().expect("address"));
    let feed = GrowwFeed::new(
        &server.address(),
        &at,
        Known::default().names(),
        clock(),
        PACE,
    );
    let mut line = open(&feed, &credential("old-token", ""));
    pass(&desk, "401 Unauthorized", json!({})).await;
    assert_eq!(line.next().await, SourceEvent::Rejected);

    // And so does a pass the socket will not take.
    let mut line = open(&feed, &credential("day-token", ""));
    pass(&desk, "200 OK", json!({"payload": {"token": "a.pass"}})).await;
    let (mut peer, _) = server.accept().await;
    say(&mut peer, "INFO {\"nonce\":\"a-question\"}\r\n").await;
    said_lines(&mut peer).await;
    say(&mut peer, "-ERR 'Authorization Violation'\r\n").await;
    assert_eq!(line.next().await, SourceEvent::Rejected);
}

#[test]
fn what_each_of_the_others_serves_and_how_much() {
    let names = || Known::default().names();
    let anywhere = "ws://127.0.0.1:9/";
    let feeds: [(Box<dyn FeedConnector>, usize); 4] = [
        (
            Box::new(DhanFeed::new(anywhere, anywhere, names(), clock(), PACE)),
            5_000,
        ),
        (
            Box::new(IndMoneyFeed::new(anywhere, names(), clock(), PACE)),
            1_500,
        ),
        (
            Box::new(KotakNeoFeed::new(anywhere, names(), clock(), PACE)),
            3_000,
        ),
        (
            Box::new(GrowwFeed::new(anywhere, anywhere, names(), clock(), PACE)),
            1_000,
        ),
    ];
    for (feed, most) in feeds {
        let some = |count: usize| -> Wants {
            (0..count)
                .map(|n| (id(&format!("NFO:{n}")), Detail::Last))
                .collect()
        };
        assert_eq!(feed.fits(&some(most)), Ok(()));
        assert_eq!(feed.fits(&some(most + 1)), Err(Unfit::OverLimit));
        assert_eq!(
            feed.fits(&wants(&[("CRYPTO:BTCUSD", Detail::Last)])),
            Err(Unfit::Unsupported(id("CRYPTO:BTCUSD")))
        );
        assert!(!feed.gives_greeks());
    }
}
