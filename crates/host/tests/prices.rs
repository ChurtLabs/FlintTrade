//! The live price service with a fake engine link, a fake broker connection
//! and a clock set by hand: no network, no Upstox, no credential.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::subscribe::Mode;
use flinttrade_host::link::{
    AccessToken, AccountRef, DeskSession, EngineLink, FeedCredential, LINK_HEADER, LinkFuture,
    LinkRefusal,
};
use flinttrade_host::prices::hub::{Clock, HubConfig};
use flinttrade_host::prices::source::{EventSink, FeedConnection, FeedConnector, SourceEvent};
use flinttrade_host::prices::{PriceService, ServiceConfig};
use flinttrade_host::proxy::{Body, full};
use flinttrade_host::{Host, bind_loopback};
use flinttrade_view::engine::{
    FeedState, PriceEvent, PriceInstruments, SseReader, StopReason, route,
};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use time::macros::{date, time};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use upstox_client::feeder::proto::{
    Feed, FeedResponse, Ltpc, MarketInfo, RequestMode, Type, feed::FeedUnion,
};

const TOKEN: &str = "synthetic-upstox-access-token";
const NEW_TOKEN: &str = "synthetic-upstox-access-token-after-sign-in";
const DESK: &str = "Bearer synthetic-desk-session";
const OUTSIDER: &str = "Bearer synthetic-outsider-session";

/// Friday 18 Dec 2026, 10:30 IST: F&O in session.
fn trading() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 18), time!(10:30))
}

// ---- Fakes ----

struct FakeClock(Mutex<IstDateTime>);

impl FakeClock {
    fn set(&self, at: IstDateTime) {
        *self.0.lock().expect("clock") = at;
    }
}

impl Clock for FakeClock {
    fn now(&self) -> IstDateTime {
        *self.0.lock().expect("clock")
    }
}

/// Flask, as the private link sees it: the desk's session is good for
/// `upstox/main`; the outsider's is refused by the account's ACL.
struct FakeLink {
    token: Mutex<String>,
    calls: Mutex<u32>,
    session_ended: Mutex<bool>,
}

impl FakeLink {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            token: Mutex::new(TOKEN.to_owned()),
            calls: Mutex::new(0),
            session_ended: Mutex::new(false),
        })
    }
}

impl EngineLink for FakeLink {
    fn feed_session<'a>(
        &'a self,
        desk: &'a DeskSession,
        account: &'a AccountRef,
    ) -> LinkFuture<'a, FeedCredential> {
        Box::pin(async move {
            *self.calls.lock().expect("calls") += 1;
            if *self.session_ended.lock().expect("ended") {
                return Err(LinkRefusal::Refused {
                    status: 401,
                    code: None,
                });
            }
            if !desk_is(desk, DESK) {
                return Err(LinkRefusal::Refused {
                    status: 403,
                    code: Some("account_read_unauthorised".to_owned()),
                });
            }
            if account.adapter != "upstox" {
                return Err(LinkRefusal::Refused {
                    status: 409,
                    code: Some("account_read_unsupported".to_owned()),
                });
            }
            Ok(FeedCredential {
                token: AccessToken::new(&self.token.lock().expect("token")),
                expires_at: 4_102_444_800,
            })
        })
    }

    fn feed_instruments<'a>(
        &'a self,
        desk: &'a DeskSession,
        _account: &'a AccountRef,
        _underlying: &'a str,
    ) -> LinkFuture<'a, Bytes> {
        Box::pin(async move {
            if !desk_is(desk, DESK) {
                return Err(LinkRefusal::Refused {
                    status: 403,
                    code: Some("account_read_unauthorised".to_owned()),
                });
            }
            let recorded: serde_json::Value =
                serde_json::from_str(&vector("feed_instruments.json")).expect("vector");
            Ok(Bytes::from(recorded["body"].to_string()))
        })
    }
}

/// Whether `desk` is the session sent as `header`, read back the way Flask
/// would: from its Authorization header.
fn desk_is(desk: &DeskSession, header: &str) -> bool {
    desk.get("authorization")
        .is_some_and(|value| value.as_bytes() == header.as_bytes())
}

#[derive(Default)]
struct Wire {
    held: BTreeMap<String, Mode>,
    open: bool,
    closed: bool,
}

/// One opened connection: the token it was given, its events and its wire.
type Opened = (String, EventSink, Arc<Mutex<Wire>>);

#[derive(Default)]
struct FakeConnector {
    opened: Mutex<Vec<Opened>>,
}

struct FakeConnection(Arc<Mutex<Wire>>);

impl FeedConnection for FakeConnection {
    fn held(&self) -> BTreeMap<String, Mode> {
        self.0.lock().expect("wire").held.clone()
    }

    fn subscribe(&self, keys: &[String], mode: Mode) -> bool {
        let mut wire = self.0.lock().expect("wire");
        if !wire.open {
            return false;
        }
        for key in keys {
            wire.held.insert(key.clone(), mode);
        }
        true
    }

    fn change_mode(&self, keys: &[String], mode: Mode) -> bool {
        self.subscribe(keys, mode)
    }

    fn unsubscribe(&self, keys: &[String]) -> bool {
        let mut wire = self.0.lock().expect("wire");
        if !wire.open {
            return false;
        }
        for key in keys {
            wire.held.remove(key);
        }
        true
    }

    fn close(&self) {
        let mut wire = self.0.lock().expect("wire");
        wire.closed = true;
        wire.open = false;
    }
}

impl FeedConnector for FakeConnector {
    fn open(&self, token: &AccessToken, sink: EventSink) -> Box<dyn FeedConnection> {
        let wire = Arc::new(Mutex::new(Wire::default()));
        self.opened.lock().expect("opened").push((
            token.expose().to_owned(),
            sink,
            Arc::clone(&wire),
        ));
        Box::new(FakeConnection(wire))
    }
}

impl FakeConnector {
    fn opens(&self) -> usize {
        self.opened.lock().expect("opened").len()
    }

    fn last(&self) -> Opened {
        let opened = self.opened.lock().expect("opened");
        let (token, sink, wire) = opened.last().expect("a connection");
        (token.clone(), sink.clone(), Arc::clone(wire))
    }

    /// Opens the latest connection's socket, as the SDK would.
    fn connect(&self) {
        let (_, sink, wire) = self.last();
        wire.lock().expect("wire").open = true;
        sink.send(SourceEvent::Open);
    }

    fn send(&self, event: SourceEvent) {
        self.last().1.send(event);
    }

    fn held(&self) -> BTreeMap<String, Mode> {
        self.last().2.lock().expect("wire").held.clone()
    }
}

struct Rig {
    service: Arc<PriceService>,
    connector: Arc<FakeConnector>,
    clock: Arc<FakeClock>,
    link: Arc<FakeLink>,
}

fn rig() -> Rig {
    let connector = Arc::new(FakeConnector::default());
    let clock = Arc::new(FakeClock(Mutex::new(trading())));
    let link = FakeLink::new();
    let service = PriceService::new(
        Arc::clone(&link) as Arc<dyn EngineLink>,
        Arc::clone(&connector) as Arc<dyn FeedConnector>,
        Arc::clone(&clock) as Arc<dyn Clock>,
        ServiceConfig {
            keep_alive: Duration::from_millis(20),
            recheck: Duration::from_secs(3600),
            hub: HubConfig {
                retry_after: Duration::from_secs(30),
                listener_buffer: 256,
                longest_wait: Duration::from_secs(3600),
            },
        },
    );
    Rig {
        service,
        connector,
        clock,
        link,
    }
}

fn headers(session: Option<&str>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Some(session) = session {
        headers.insert("authorization", session.parse().expect("header"));
    }
    headers
}

async fn open(
    rig: &Rig,
    session: Option<&str>,
    instruments: &[&str],
    detail: &str,
) -> Response<Body> {
    let path = route::price_stream("upstox", "main", instruments, detail);
    let (path, query) = path.split_once('?').expect("query");
    rig.service
        .handle(&Method::GET, path, Some(query), &headers(session))
        .await
}

/// Opens a stream with each instrument at its own detail.
async fn open_detailed(
    rig: &Rig,
    instruments: &[&str],
    greeks: &[&str],
    depth: &[&str],
) -> Response<Body> {
    let path = route::price_stream_detailed("upstox", "main", instruments, greeks, depth);
    let (path, query) = path.split_once('?').expect("query");
    rig.service
        .handle(&Method::GET, path, Some(query), &headers(Some(DESK)))
        .await
}

/// Reads a stream until `done` holds for the events read so far, or two
/// seconds pass. Gives the events and the raw text.
async fn read_until(
    body: &mut Body,
    reader: &mut SseReader,
    seen: &mut Vec<PriceEvent>,
    raw: &mut String,
    done: impl Fn(&[PriceEvent]) -> bool,
) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !done(seen) {
        let frame = tokio::time::timeout_at(deadline, body.frame())
            .await
            .expect("in time")
            .expect("a frame")
            .expect("not an error");
        if let Ok(bytes) = frame.into_data() {
            raw.push_str(&String::from_utf8_lossy(&bytes));
            for data in reader.push(&bytes) {
                seen.push(PriceEvent::read(&data).expect("a price event"));
            }
        }
    }
}

struct Stream {
    body: Body,
    reader: SseReader,
    seen: Vec<PriceEvent>,
    raw: String,
}

impl Stream {
    fn new(response: Response<Body>) -> Self {
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["content-type"], "text/event-stream");
        assert_eq!(response.headers()["cache-control"], "no-store");
        Self {
            body: response.into_body(),
            reader: SseReader::new(),
            seen: Vec::new(),
            raw: String::new(),
        }
    }

    async fn until(&mut self, done: impl Fn(&[PriceEvent]) -> bool) {
        read_until(
            &mut self.body,
            &mut self.reader,
            &mut self.seen,
            &mut self.raw,
            done,
        )
        .await;
    }

    async fn status(&mut self, state: FeedState, reason: Option<StopReason>) {
        self.until(|seen| {
            seen.iter().any(|event| {
                matches!(event, PriceEvent::Status(s) if s.state == state && s.reason == reason)
            })
        })
        .await;
    }
}

fn ltpc(ltp: f64) -> Feed {
    Feed {
        feed_union: Some(FeedUnion::Ltpc(Ltpc {
            ltp,
            ltt: 1_797_570_012_345,
            ltq: 75,
            cp: 99.5,
            iep: None,
            cts_vwap: None,
        })),
        request_mode: RequestMode::Ltpc as i32,
    }
}

fn frame(kind: Type, feeds: Vec<(&str, Feed)>) -> SourceEvent {
    SourceEvent::Message(Box::new(FeedResponse {
        r#type: kind as i32,
        feeds: feeds
            .into_iter()
            .map(|(key, feed)| (key.to_owned(), feed))
            .collect(),
        current_ts: 1_797_570_040_000,
        market_info: None,
    }))
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(60)).await;
}

fn quotes(seen: &[PriceEvent]) -> Vec<(String, Option<String>, bool)> {
    seen.iter()
        .filter_map(|event| match event {
            PriceEvent::Quote(quote) => Some((
                quote.instrument.clone(),
                quote.last_price.map(|p| p.to_string()),
                quote.snapshot,
            )),
            _ => None,
        })
        .collect()
}

// ---- Tests ----

#[tokio::test]
async fn desks_share_one_connection_holding_the_union() {
    let rig = rig();
    let mut first = Stream::new(
        open(
            &rig,
            Some(DESK),
            &["NFO:35000", "NSE_INDEX:Nifty 50"],
            "last",
        )
        .await,
    );
    first.status(FeedState::Connecting, None).await;
    assert_eq!(rig.connector.opens(), 1);
    assert_eq!(rig.connector.last().0, TOKEN);
    rig.connector.connect();
    first.status(FeedState::Connected, None).await;
    assert_eq!(
        rig.connector.held(),
        BTreeMap::from([
            ("NSE_FO|35000".to_owned(), Mode::Ltpc),
            ("NSE_INDEX|Nifty 50".to_owned(), Mode::Ltpc),
        ])
    );

    // A second desk wants one of them in depth and one more: the same
    // connection, the union, each at the most detail asked.
    let mut second =
        Stream::new(open(&rig, Some(DESK), &["NFO:35000", "NFO:35001"], "depth").await);
    second.status(FeedState::Connected, None).await;
    assert_eq!(rig.connector.opens(), 1);
    assert_eq!(
        rig.connector.held(),
        BTreeMap::from([
            ("NSE_FO|35000".to_owned(), Mode::Full),
            ("NSE_FO|35001".to_owned(), Mode::Full),
            ("NSE_INDEX|Nifty 50".to_owned(), Mode::Ltpc),
        ])
    );
    let account = AccountRef::parse("upstox/main").expect("account");
    let hub = rig.service.hub(&account).expect("hub");
    assert_eq!(hub.streams(), 2);

    // The second desk goes: what only it wanted is dropped, the rest is
    // held at the first desk's detail.
    drop(second);
    tokio::time::timeout(Duration::from_secs(2), async {
        while hub.streams() != 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the stream leaves");
    assert_eq!(
        rig.connector.held(),
        BTreeMap::from([
            ("NSE_FO|35000".to_owned(), Mode::Ltpc),
            ("NSE_INDEX|Nifty 50".to_owned(), Mode::Ltpc),
        ])
    );

    // The last desk goes: the connection closes.
    drop(first);
    tokio::time::timeout(Duration::from_secs(2), async {
        while hub.streams() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the stream leaves");
    assert!(rig.connector.last().2.lock().expect("wire").closed);
    assert_eq!(hub.status(), None);
    assert!(hub.wanted().is_empty());
}

#[tokio::test]
async fn one_stream_holds_each_instrument_at_its_own_detail() {
    let rig = rig();
    // The desk's one stream: the index and the future at last, two chain
    // strikes with their Greeks, and the depth widget's call in full.
    let mut desk = Stream::new(
        open_detailed(
            &rig,
            &["NSE_INDEX:Nifty 50", "NFO:49229", "NFO:50112", "NFO:50113"],
            &["NFO:50112", "NFO:50113"],
            &["NFO:50112"],
        )
        .await,
    );
    desk.status(FeedState::Connecting, None).await;
    rig.connector.connect();
    desk.status(FeedState::Connected, None).await;
    assert_eq!(rig.connector.opens(), 1);
    assert_eq!(
        rig.connector.held(),
        BTreeMap::from([
            ("NSE_FO|49229".to_owned(), Mode::Ltpc),
            ("NSE_FO|50112".to_owned(), Mode::Full),
            ("NSE_FO|50113".to_owned(), Mode::OptionGreeks),
            ("NSE_INDEX|Nifty 50".to_owned(), Mode::Ltpc),
        ])
    );

    // A raised instrument that is not among the instruments is refused,
    // and opens nothing more.
    let stray = open_detailed(&rig, &["NFO:49229"], &["NFO:1"], &[]).await;
    assert_eq!(stray.status(), StatusCode::BAD_REQUEST);
    let body = stray.into_body().collect().await.expect("body").to_bytes();
    assert_eq!(&body[..], br#"{"error":"price_stream_invalid"}"#);
    assert_eq!(rig.connector.opens(), 1);
}

#[tokio::test]
async fn quotes_reach_the_desks_that_want_them_as_exact_decimals_and_never_the_token() {
    let rig = rig();
    let mut index = Stream::new(open(&rig, Some(DESK), &["NSE_INDEX:Nifty 50"], "last").await);
    let mut option = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    rig.connector.connect();
    index.status(FeedState::Connected, None).await;
    option.status(FeedState::Connected, None).await;

    rig.connector.send(frame(
        Type::LiveFeed,
        vec![
            ("NSE_FO|35000", ltpc(101.07)),
            ("NSE_INDEX|Nifty 50", ltpc(24_123.47)),
        ],
    ));
    option.until(|seen| !quotes(seen).is_empty()).await;
    index.until(|seen| !quotes(seen).is_empty()).await;
    // 101.07 is moved to the ₹0.05 tick; an index keeps two places.
    assert_eq!(
        quotes(&option.seen),
        [("NFO:35000".to_owned(), Some("101.05".to_owned()), false)]
    );
    assert_eq!(
        quotes(&index.seen),
        [(
            "NSE_INDEX:Nifty 50".to_owned(),
            Some("24123.47".to_owned()),
            false
        )]
    );
    let PriceEvent::Quote(quote) = option
        .seen
        .iter()
        .find(|event| matches!(event, PriceEvent::Quote(_)))
        .expect("quote")
    else {
        unreachable!()
    };
    let at = quote.last_traded_at.expect("trade time");
    assert_eq!(at.as_offset().offset().whole_minutes(), 330);
    assert!(
        option.raw.contains("\"last_price\":\"101.05\""),
        "{}",
        option.raw
    );
    assert!(option.raw.contains("+05:30"), "{}", option.raw);

    // Neither the token nor any broker key reaches a desk.
    for stream in [&index, &option] {
        assert!(!stream.raw.contains(TOKEN), "{}", stream.raw);
        assert!(!stream.raw.contains("NSE_FO|"), "{}", stream.raw);
        assert!(!stream.raw.contains("NSE_INDEX|"), "{}", stream.raw);
    }
}

#[tokio::test]
async fn a_refused_token_stops_until_a_new_sign_in() {
    let rig = rig();
    let mut stream = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    rig.connector.connect();
    stream.status(FeedState::Connected, None).await;

    // The SDK reports HTTP 401: the feed stops for a sign-in, the
    // connection closes and nothing reconnects.
    rig.connector.send(SourceEvent::Rejected);
    stream
        .status(FeedState::Stopped, Some(StopReason::SignInNeeded))
        .await;
    assert!(rig.connector.last().2.lock().expect("wire").closed);
    let account = AccountRef::parse("upstox/main").expect("account");
    let hub = rig.service.hub(&account).expect("hub");
    hub.reconcile();
    // Its own late "stopped" changes nothing.
    rig.connector.send(SourceEvent::Stopped);
    settle().await;
    assert_eq!(rig.connector.opens(), 1);

    // Another desk with the same (refused) token does not retry either.
    let mut again = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    again
        .status(FeedState::Stopped, Some(StopReason::SignInNeeded))
        .await;
    assert_eq!(rig.connector.opens(), 1);

    // After the operator signs in to the broker again, the next check of a
    // desk's session carries the new token and the feed opens again.
    *rig.link.token.lock().expect("token") = NEW_TOKEN.to_owned();
    let third = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    assert_eq!(rig.connector.opens(), 2);
    assert_eq!(rig.connector.last().0, NEW_TOKEN);
    drop(third);
    assert!(!stream.raw.contains(TOKEN) && !again.raw.contains(TOKEN));
}

#[tokio::test]
async fn an_unreachable_broker_is_tried_again_later() {
    let rig = rig();
    let mut stream = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    rig.connector.connect();
    rig.connector.send(SourceEvent::Reconnecting { attempt: 2 });
    stream
        .until(|seen| {
            seen.iter().any(|event| {
                matches!(event, PriceEvent::Status(s) if s.state == FeedState::Reconnecting && s.attempt == Some(2))
            })
        })
        .await;
    rig.connector.send(SourceEvent::Stopped);
    stream
        .status(FeedState::Stopped, Some(StopReason::Unavailable))
        .await;
    let account = AccountRef::parse("upstox/main").expect("account");
    let hub = rig.service.hub(&account).expect("hub");
    hub.reconcile();
    assert_eq!(rig.connector.opens(), 1, "not before the pause");
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 18), time!(10:31)));
    hub.reconcile();
    assert_eq!(rig.connector.opens(), 2);
}

#[tokio::test]
async fn the_market_closed_keeps_last_values_and_does_not_reconnect_overnight() {
    let rig = rig();
    let mut day = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    rig.connector.connect();
    day.status(FeedState::Connected, None).await;
    rig.connector
        .send(frame(Type::LiveFeed, vec![("NSE_FO|35000", ltpc(101.05))]));
    day.until(|seen| !quotes(seen).is_empty()).await;

    // The session ends: the connection closes and the desks are told when
    // it opens next (Monday).
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 18), time!(18:00)));
    let account = AccountRef::parse("upstox/main").expect("account");
    let hub = rig.service.hub(&account).expect("hub");
    hub.reconcile();
    day.status(FeedState::Stopped, Some(StopReason::MarketClosed))
        .await;
    assert!(rig.connector.last().2.lock().expect("wire").closed);
    let closed = day
        .seen
        .iter()
        .rev()
        .find_map(|event| match event {
            PriceEvent::Status(status) => Some(status.clone()),
            _ => None,
        })
        .expect("status");
    let next = closed.next_open.expect("next open");
    assert_eq!(next.date(), date!(2026 - 12 - 21));

    // A desk that opens in the evening gets the last values and the
    // closed status; nothing reconnects, now or later that night.
    let mut evening = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    evening
        .status(FeedState::Stopped, Some(StopReason::MarketClosed))
        .await;
    evening.until(|seen| !quotes(seen).is_empty()).await;
    assert_eq!(
        quotes(&evening.seen),
        [("NFO:35000".to_owned(), Some("101.05".to_owned()), true)]
    );
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 19), time!(02:00)));
    hub.reconcile();
    assert_eq!(rig.connector.opens(), 1);

    // Monday's open: it connects again.
    rig.clock.set(next);
    hub.reconcile();
    assert_eq!(rig.connector.opens(), 2);
}

#[tokio::test]
async fn a_saturday_stream_opens_nothing() {
    let rig = rig();
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 19), time!(11:00)));
    let mut stream = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    stream
        .status(FeedState::Stopped, Some(StopReason::MarketClosed))
        .await;
    assert_eq!(rig.connector.opens(), 0);
}

#[tokio::test]
async fn refuses_without_a_session_or_the_account_and_opens_nothing() {
    let rig = rig();
    let none = open(&rig, None, &["NFO:35000"], "last").await;
    assert_eq!(none.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(*rig.link.calls.lock().expect("calls"), 0);

    let outsider = open(&rig, Some(OUTSIDER), &["NFO:35000"], "last").await;
    assert_eq!(outsider.status(), StatusCode::FORBIDDEN);
    let body = outsider
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    assert_eq!(&body[..], br#"{"error":"account_read_unauthorised"}"#);

    let account = AccountRef::parse("upstox/main").expect("account");
    assert!(rig.service.hub(&account).is_none());
    assert_eq!(rig.connector.opens(), 0);

    // An unreadable ask is refused before anything is asked of the engine.
    let calls = *rig.link.calls.lock().expect("calls");
    let bad = rig
        .service
        .handle(
            &Method::GET,
            route::PRICE_STREAM,
            Some("account=upstox%2Fmain&instruments=NFO:1&detail=full"),
            &headers(Some(DESK)),
        )
        .await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    assert_eq!(*rig.link.calls.lock().expect("calls"), calls);

    // An exchange Upstox does not serve.
    let unsupported = open(&rig, Some(DESK), &["NCDEX:1"], "last").await;
    assert_eq!(unsupported.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn more_than_one_connection_holds_is_refused() {
    let rig = rig();
    let many: Vec<String> = (0..1500).map(|i| format!("NFO:{i}")).collect();
    let ids: Vec<&str> = many[..500].iter().map(String::as_str).collect();
    let _a = open(&rig, Some(DESK), &ids, "depth").await;
    let ids: Vec<&str> = many[500..1000].iter().map(String::as_str).collect();
    let _b = open(&rig, Some(DESK), &ids, "depth").await;
    let ids: Vec<&str> = many[1000..1500].iter().map(String::as_str).collect();
    let _c = open(&rig, Some(DESK), &ids, "depth").await;
    // 1500 in full mode beside nothing else is within 2000; 500 more in
    // ltpc makes two modes in use, where full may hold only 1500.
    let more: Vec<String> = (0..500).map(|i| format!("NSE_INDEX:I{i}")).collect();
    let ids: Vec<&str> = more.iter().map(String::as_str).collect();
    let index = open(&rig, Some(DESK), &ids, "last").await;
    assert_eq!(index.status(), StatusCode::OK);
    let extra = open(&rig, Some(DESK), &["NFO:99999"], "depth").await;
    assert_eq!(extra.status(), StatusCode::CONFLICT);
    let body = extra.into_body().collect().await.expect("body").to_bytes();
    assert_eq!(&body[..], br#"{"error":"price_stream_over_limit"}"#);
}

#[tokio::test]
async fn a_stream_ends_when_the_desks_session_does() {
    let connector = Arc::new(FakeConnector::default());
    let clock = Arc::new(FakeClock(Mutex::new(trading())));
    let link = FakeLink::new();
    let service = PriceService::new(
        Arc::clone(&link) as Arc<dyn EngineLink>,
        Arc::clone(&connector) as Arc<dyn FeedConnector>,
        clock as Arc<dyn Clock>,
        ServiceConfig {
            keep_alive: Duration::from_millis(20),
            recheck: Duration::from_millis(50),
            hub: HubConfig::default(),
        },
    );
    let path = route::price_stream("upstox", "main", &["NFO:35000"], "last");
    let (path, query) = path.split_once('?').expect("query");
    let response = service
        .handle(&Method::GET, path, Some(query), &headers(Some(DESK)))
        .await;
    let mut stream = Stream::new(response);
    stream.status(FeedState::Connecting, None).await;
    *link.session_ended.lock().expect("ended") = true;
    stream
        .status(FeedState::Stopped, Some(StopReason::SessionEnded))
        .await;
    // And the stream's body ends.
    let end = tokio::time::timeout(Duration::from_secs(2), async {
        while stream.body.frame().await.is_some() {}
    })
    .await;
    assert!(end.is_ok());
}

#[tokio::test]
async fn names_an_index_by_flinttrades_ids() {
    let rig = rig();
    let path = route::price_instruments("upstox", "main", "NIFTY");
    let (path, query) = path.split_once('?').expect("query");
    let response = rig
        .service
        .handle(&Method::GET, path, Some(query), &headers(Some(DESK)))
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let answer: serde_json::Value = serde_json::from_slice(&body).expect("json");
    let book: PriceInstruments =
        serde_json::from_value(answer["data"].clone()).expect("instruments");
    assert_eq!(book.index.instrument, "NSE_INDEX:Nifty 50");
    assert_eq!(book.future.instrument, "NFO:49229");
    assert_eq!((book.future.lot_size, book.options.lot_size), (65, 65));
    assert_eq!(book.options.contracts[0].instrument, "NFO:50110");
    assert!(!String::from_utf8_lossy(&body).contains('|'));
    check_vector(
        "price_instruments.json",
        &serde_json::to_string_pretty(&serde_json::json!({"body": answer, "status": 200}))
            .expect("json"),
    );

    let outsider = rig
        .service
        .handle(&Method::GET, path, Some(query), &headers(Some(OUTSIDER)))
        .await;
    assert_eq!(outsider.status(), StatusCode::FORBIDDEN);
}

/// The events one stream reads, as the desk will: recorded in
/// `crates/view/tests/vectors/engine/price_stream.sse`, which
/// `crates/view/tests/price_vectors.rs` replays.
#[tokio::test]
async fn records_the_stream_the_desk_reads() {
    let rig = rig();
    let mut stream = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "depth").await);
    rig.connector.connect();
    stream.status(FeedState::Connected, None).await;
    use upstox_client::feeder::proto::{
        FullFeed, MarketFullFeed, MarketLevel, MarketStatus, OptionGreeks, Quote,
        full_feed::FullFeedUnion,
    };
    let market = MarketFullFeed {
        ltpc: Some(Ltpc {
            ltp: 245.35,
            ltt: 1_797_570_012_345,
            ltq: 50,
            cp: 230.0,
            iep: None,
            cts_vwap: None,
        }),
        market_level: Some(MarketLevel {
            bid_ask_quote: vec![
                Quote {
                    bid_q: 1500,
                    bid_p: 245.3,
                    ask_q: 900,
                    ask_p: 245.4,
                },
                Quote {
                    bid_q: 0,
                    bid_p: 0.0,
                    ask_q: 150,
                    ask_p: 245.6,
                },
            ],
        }),
        option_greeks: Some(OptionGreeks {
            delta: 0.52,
            theta: -11.4,
            gamma: 0.0012,
            vega: 18.7,
            rho: 0.9,
        }),
        vtt: 1_234_500,
        oi: 3_456_750.0,
        iv: 14.25,
        ..MarketFullFeed::default()
    };
    rig.connector.send(frame(
        Type::InitialFeed,
        vec![(
            "NSE_FO|35000",
            Feed {
                feed_union: Some(FeedUnion::FullFeed(FullFeed {
                    full_feed_union: Some(FullFeedUnion::MarketFf(market)),
                })),
                request_mode: RequestMode::FullD5 as i32,
            },
        )],
    ));
    rig.connector
        .send(frame(Type::LiveFeed, vec![("NSE_FO|35000", ltpc(246.0))]));
    rig.connector
        .send(SourceEvent::Message(Box::new(FeedResponse {
            r#type: Type::MarketInfo as i32,
            feeds: Default::default(),
            current_ts: 1_797_570_040_000,
            market_info: Some(MarketInfo {
                segment_status: [("NSE_FO".to_owned(), MarketStatus::NormalOpen as i32)].into(),
                ..MarketInfo::default()
            }),
        })));
    rig.connector.send(SourceEvent::Reconnecting { attempt: 1 });
    rig.connector.send(SourceEvent::Rejected);
    stream
        .status(FeedState::Stopped, Some(StopReason::SignInNeeded))
        .await;
    // Without the keep-alive comments, which come and go with timing.
    let recorded: String = stream
        .raw
        .split("\n\n")
        .filter(|event| !event.is_empty() && !event.starts_with(':'))
        .map(|event| format!("{event}\n\n"))
        .collect();
    check_vector("price_stream.sse", &recorded);
}

// ---- The host itself: the private route is never reachable ----

/// A stand-in for Flask that records every request it gets.
async fn recording_backend() -> (SocketAddr, Arc<Mutex<Vec<(String, HeaderMap)>>>) {
    let seen: Arc<Mutex<Vec<(String, HeaderMap)>>> = Arc::default();
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let record = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let record = Arc::clone(&record);
            tokio::spawn(async move {
                let service = service_fn(move |request: Request<Incoming>| {
                    let record = Arc::clone(&record);
                    async move {
                        record
                            .lock()
                            .expect("seen")
                            .push((request.uri().to_string(), request.headers().clone()));
                        Ok::<_, Infallible>(Response::new(full(Bytes::from_static(b"{}"))))
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    (addr, seen)
}

async fn raw_get(addr: SocketAddr, path: &str, extra: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: {DESK}\r\n{extra}Connection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut answer = String::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_string(&mut answer)).await;
    answer
}

#[tokio::test]
async fn the_private_route_is_refused_from_any_client_and_its_header_dropped() {
    let (backend, seen) = recording_backend().await;
    let rig = rig();
    let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (_stop, stopped) = watch::channel(false);
    tokio::spawn(
        Host::new(None, backend)
            .with_prices(Arc::clone(&rig.service))
            .serve(listener, stopped),
    );

    for path in [
        "/api/v1/native/accounts/upstox/main/host-feed-session",
        "/api/v1/native/accounts/upstox/main/Host-Feed-Session",
        "/api/v1/native/accounts/upstox/main/host%2Dfeed%2Dsession",
        "/api/v1/native/accounts/upstox/main/host-feed-session?x=1",
        "/api/v1/native/accounts/upstox/main/host%252dfeed-session",
    ] {
        let answer = raw_get(addr, path, &format!("{LINK_HEADER}: guessed\r\n")).await;
        assert!(answer.starts_with("HTTP/1.1 404"), "{path}: {answer}");
    }
    assert!(
        seen.lock().expect("seen").is_empty(),
        "nothing reached Flask"
    );

    // Any other request is passed on, without the link header.
    let answer = raw_get(
        addr,
        "/api/v1/native/accounts/upstox/main/feed-instruments",
        &format!("{LINK_HEADER}: guessed\r\n"),
    )
    .await;
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let seen = seen.lock().expect("seen");
    let [(path, headers)] = seen.as_slice() else {
        panic!("one request: {seen:?}")
    };
    assert!(path.ends_with("/feed-instruments"));
    assert!(!headers.contains_key(LINK_HEADER));
    assert_eq!(headers["authorization"], DESK);
}

// ---- Recorded vectors ----

fn vector_path(name: &str) -> std::path::PathBuf {
    [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "view",
        "tests",
        "vectors",
        "engine",
        name,
    ]
    .iter()
    .collect()
}

fn vector(name: &str) -> String {
    std::fs::read_to_string(vector_path(name)).expect("vector file")
}

/// Compares `text` with the recorded vector; `FLINTTRADE_RECORD_VECTORS=1`
/// writes it instead.
fn check_vector(name: &str, text: &str) {
    let text = if text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    };
    if std::env::var_os("FLINTTRADE_RECORD_VECTORS").is_some() {
        std::fs::write(vector_path(name), &text).expect("write vector");
        return;
    }
    assert_eq!(
        vector(name),
        text,
        "{name} changed; record it again if meant"
    );
}

#[tokio::test]
async fn a_stream_too_slow_for_a_status_is_dropped_and_its_instruments_with_it() {
    use flinttrade_feed::model::{Detail, InstrumentId};
    use flinttrade_host::prices::hub::Hub;

    let connector = Arc::new(FakeConnector::default());
    let clock = Arc::new(FakeClock(Mutex::new(trading())));
    let hub = Hub::new(
        Arc::clone(&connector) as Arc<dyn FeedConnector>,
        Arc::clone(&clock) as Arc<dyn Clock>,
        HubConfig {
            retry_after: Duration::from_secs(30),
            listener_buffer: 1,
            longest_wait: Duration::from_secs(3600),
        },
    );
    let credential = || FeedCredential {
        token: AccessToken::new(TOKEN),
        expires_at: 4_102_444_800,
    };
    let wants =
        |id: &str| BTreeMap::from([(id.parse::<InstrumentId>().expect("an id"), Detail::Last)]);

    // Each stream's one slot takes "connecting" and is never read.
    let slow = hub
        .attach(wants("NFO:35000"), credential())
        .expect("attached");
    let mut other = hub
        .attach(wants("NFO:35001"), credential())
        .expect("attached");
    assert_eq!(connector.opens(), 1);
    let _ = other.messages.recv().await.expect("connecting");

    // "Connected" finds the first stream full: it ends, and the connection
    // holds only what the second wants.
    connector.connect();
    settle().await;
    assert_eq!(hub.streams(), 1);
    assert_eq!(
        connector.held().keys().cloned().collect::<Vec<_>>(),
        vec!["NSE_FO|35001".to_owned()]
    );

    // "Reconnecting" finds the second full too: with no stream left the
    // connection closes and the hub forgets its status.
    connector.send(SourceEvent::Reconnecting { attempt: 1 });
    settle().await;
    assert_eq!(hub.streams(), 0);
    assert!(connector.last().2.lock().expect("wire").closed);
    assert!(hub.status().is_none());
    drop((slow, other));
}

#[tokio::test]
async fn the_engine_holds_a_resting_orders_contract_beside_the_desks_and_taps_its_quotes() {
    let rig = rig();
    let mut desk = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    desk.status(FeedState::Connecting, None).await;
    rig.connector.connect();
    desk.status(FeedState::Connected, None).await;
    let account = AccountRef::parse("upstox/main").expect("account");
    let hub = rig.service.hub(&account).expect("hub");
    assert!(hub.has_credential());

    let (tap, mut tapped) = tokio::sync::mpsc::unbounded_channel();
    hub.hold("NFO:50110".parse().expect("id"), tap.clone())
        .expect("held");
    settle().await;
    assert_eq!(
        rig.connector.held(),
        BTreeMap::from([
            ("NSE_FO|35000".to_owned(), Mode::Ltpc),
            ("NSE_FO|50110".to_owned(), Mode::Ltpc),
        ])
    );
    assert_eq!(rig.service.hubs().len(), 1);

    // Only the held instrument's quotes reach the tap.
    rig.connector.send(frame(
        Type::LiveFeed,
        vec![("NSE_FO|50110", ltpc(101.5)), ("NSE_FO|35000", ltpc(99.0))],
    ));
    let quote = tokio::time::timeout(Duration::from_secs(2), tapped.recv())
        .await
        .expect("in time")
        .expect("a quote");
    assert_eq!(quote.instrument.to_string(), "NFO:50110");
    assert_eq!(
        quote.last_price.map(|p| p.to_string()),
        Some("101.50".to_owned()),
        "tick-rounded"
    );
    settle().await;
    assert!(
        tapped.try_recv().is_err(),
        "the desk's own instrument is not tapped"
    );

    // The desk goes; the hold keeps the connection and its contract.
    drop(desk);
    tokio::time::timeout(Duration::from_secs(2), async {
        while hub.streams() != 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the stream leaves");
    assert!(!rig.connector.last().2.lock().expect("wire").closed);
    assert_eq!(
        rig.connector.held(),
        BTreeMap::from([("NSE_FO|50110".to_owned(), Mode::Ltpc)])
    );
    assert_eq!(hub.held().len(), 1);

    // An instrument the broker does not serve is refused.
    assert!(hub.hold("NCDEX:1".parse().expect("id"), tap).is_err());
}
