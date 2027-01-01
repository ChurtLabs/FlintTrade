//! A price service with a fake engine link, a fake broker connection and a
//! clock set by hand: no network, no Upstox, no credential.
#![allow(dead_code, reason = "each test file uses a part")]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::subscribe::Mode;
use flinttrade_host::link::{
    AccessToken, AccountRef, DeskSession, EngineLink, FeedCredential, KeptSessions, LinkFuture,
    LinkRefusal,
};
use flinttrade_host::prices::hub::{Clock, HubConfig};
use flinttrade_host::prices::source::{EventSink, SourceEvent};
use flinttrade_host::prices::upstox::{KeyConnector, KeySocket, UpstoxFeed, heard};
use flinttrade_host::prices::{PriceService, ServiceConfig};
use flinttrade_host::proxy::Body;
use flinttrade_view::engine::{FeedState, PriceEvent, SseReader, StopReason, route};
use http::{HeaderMap, Method, Response, StatusCode};
use http_body_util::BodyExt;
use time::macros::{date, time};
use upstox_client::feeder::proto::{Feed, FeedResponse, Ltpc, RequestMode, Type, feed::FeedUnion};

pub const TOKEN: &str = "synthetic-upstox-access-token";
pub const NEW_TOKEN: &str = "synthetic-upstox-access-token-after-sign-in";
pub const DESK: &str = "Bearer synthetic-desk-session";
pub const OUTSIDER: &str = "Bearer synthetic-outsider-session";

/// Friday 18 Dec 2026, 10:30 IST: F&O in session.
pub fn trading() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 18), time!(10:30))
}

// ---- Fakes ----

pub struct FakeClock(pub Mutex<IstDateTime>);

impl FakeClock {
    pub fn set(&self, at: IstDateTime) {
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
pub struct FakeLink {
    pub token: Mutex<String>,
    pub calls: Mutex<u32>,
    pub session_ended: Mutex<bool>,
    /// The accounts signed in to here, when the host keeps them.
    pub kept: Mutex<Option<Vec<(AccountRef, FeedCredential)>>>,
}

impl FakeLink {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            token: Mutex::new(TOKEN.to_owned()),
            calls: Mutex::new(0),
            session_ended: Mutex::new(false),
            kept: Mutex::new(None),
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
            if !matches!(account.adapter.as_str(), "upstox" | "zerodha") {
                return Err(LinkRefusal::Refused {
                    status: 409,
                    code: Some("account_read_unsupported".to_owned()),
                });
            }
            Ok(FeedCredential {
                token: AccessToken::new(&self.token.lock().expect("token")),
                user: String::new(),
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

    fn kept_sessions(&self) -> KeptSessions<'_> {
        Box::pin(async { self.kept.lock().expect("kept").clone() })
    }
}

/// Whether `desk` is the session sent as `header`, read back the way Flask
/// would: from its Authorization header.
pub fn desk_is(desk: &DeskSession, header: &str) -> bool {
    desk.get("authorization")
        .is_some_and(|value| value.as_bytes() == header.as_bytes())
}

#[derive(Default)]
pub struct Wire {
    pub held: BTreeMap<String, Mode>,
    pub open: bool,
    pub closed: bool,
}

/// One opened connection: the token it was given, its events and its wire.
pub type Opened = (String, EventSink, Arc<Mutex<Wire>>);

#[derive(Default)]
pub struct FakeConnector {
    pub opened: Mutex<Vec<Opened>>,
}

pub struct FakeConnection(Arc<Mutex<Wire>>);

impl KeySocket for FakeConnection {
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

impl KeyConnector for FakeConnector {
    fn open(&self, token: &AccessToken, sink: EventSink) -> Box<dyn KeySocket> {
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
    pub fn opens(&self) -> usize {
        self.opened.lock().expect("opened").len()
    }

    pub fn last(&self) -> Opened {
        let opened = self.opened.lock().expect("opened");
        let (token, sink, wire) = opened.last().expect("a connection");
        (token.clone(), sink.clone(), Arc::clone(wire))
    }

    /// Opens the latest connection's socket, as the SDK would.
    pub fn connect(&self) {
        let (_, sink, wire) = self.last();
        wire.lock().expect("wire").open = true;
        sink.send(SourceEvent::Open);
    }

    pub fn send(&self, event: SourceEvent) {
        self.last().1.send(event);
    }

    pub fn held(&self) -> BTreeMap<String, Mode> {
        self.last().2.lock().expect("wire").held.clone()
    }
}

pub struct Rig {
    pub service: Arc<PriceService>,
    pub connector: Arc<FakeConnector>,
    pub clock: Arc<FakeClock>,
    pub link: Arc<FakeLink>,
}

pub fn rig() -> Rig {
    let connector = Arc::new(FakeConnector::default());
    let clock = Arc::new(FakeClock(Mutex::new(trading())));
    let link = FakeLink::new();
    let service = PriceService::new(
        Arc::clone(&link) as Arc<dyn EngineLink>,
        UpstoxFeed::only(Arc::clone(&connector)),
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

pub fn headers(session: Option<&str>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    if let Some(session) = session {
        headers.insert("authorization", session.parse().expect("header"));
    }
    headers
}

pub async fn open(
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
pub async fn open_detailed(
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
pub async fn read_until(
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

pub struct Stream {
    pub body: Body,
    pub reader: SseReader,
    pub seen: Vec<PriceEvent>,
    pub raw: String,
}

impl Stream {
    pub fn new(response: Response<Body>) -> Self {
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

    pub async fn until(&mut self, done: impl Fn(&[PriceEvent]) -> bool) {
        read_until(
            &mut self.body,
            &mut self.reader,
            &mut self.seen,
            &mut self.raw,
            done,
        )
        .await;
    }

    pub async fn status(&mut self, state: FeedState, reason: Option<StopReason>) {
        self.until(|seen| {
            seen.iter().any(|event| {
                matches!(event, PriceEvent::Status(s) if s.state == state && s.reason == reason)
            })
        })
        .await;
    }
}

pub fn ltpc(ltp: f64) -> Feed {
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

pub fn frame(kind: Type, feeds: Vec<(&str, Feed)>) -> SourceEvent {
    heard(&FeedResponse {
        r#type: kind as i32,
        feeds: feeds
            .into_iter()
            .map(|(key, feed)| (key.to_owned(), feed))
            .collect(),
        current_ts: 1_797_570_040_000,
        market_info: None,
    })
    .expect("a message FlintTrade reads")
}

pub async fn settle() {
    tokio::time::sleep(Duration::from_millis(60)).await;
}

pub fn quotes(seen: &[PriceEvent]) -> Vec<(String, Option<String>, bool)> {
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

pub fn vector_path(name: &str) -> std::path::PathBuf {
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

pub fn vector(name: &str) -> String {
    std::fs::read_to_string(vector_path(name)).expect("vector file")
}
