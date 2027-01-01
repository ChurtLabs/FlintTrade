//! Each broker's price connection against a pretend server on this computer:
//! no broker, no real credential.

#[path = "support/feed.rs"]
#[allow(dead_code, reason = "each test file uses a part")]
mod feed;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feed::{FakeClock, trading};
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::{Detail, Frame, FrameKind, InstrumentId, Quote};
use flinttrade_host::link::{AccessToken, FeedCredential};
use flinttrade_host::prices::delta::DeltaFeed;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::prices::keys::FeedNames;
use flinttrade_host::prices::socket::Pace;
use flinttrade_host::prices::source::{
    EventSink, FeedConnection, FeedConnector, SourceEvent, Unfit, Wants,
};
use flinttrade_host::prices::tradesmart::TradeSmartFeed;
use flinttrade_host::prices::zerodha::ZerodhaFeed;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use time::macros::date;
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
    #[allow(clippy::result_large_err, reason = "the callback's own type")]
    async fn accept(&self) -> (Peer, String) {
        let (stream, _) = tokio::time::timeout(Duration::from_secs(10), self.listener.accept())
            .await
            .expect("in time")
            .expect("a connection");
        let mut asked = String::new();
        let take = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
            asked = request.uri().to_string();
            Ok(response)
        };
        let peer = tokio_tungstenite::accept_hdr_async(stream, take)
            .await
            .expect("a socket");
        (peer, asked)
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
