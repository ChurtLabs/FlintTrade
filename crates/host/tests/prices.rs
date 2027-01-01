//! The live price service with a fake engine link, a fake broker connection
//! and a clock set by hand: no network, no Upstox, no credential.

#[path = "support/feed.rs"]
mod feed;

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::TickFeed as _;
use flinttrade_feed::model::{Detail, Frame, FrameKind, InstrumentId, Quote};
use flinttrade_feed::subscribe::Mode;
use flinttrade_host::engine::ticks::HubTicks;
use flinttrade_host::link::{AccessToken, AccountRef, EngineLink, FeedCredential, LINK_HEADER};
use flinttrade_host::prices::greeks::{Chain, Strike};
use flinttrade_host::prices::hub::{Clock, HubConfig};
use flinttrade_host::prices::source::{
    EventSink, FeedConnection, FeedConnector, Feeds, SourceEvent, Unfit, Wants,
};
use flinttrade_host::prices::upstox::{UpstoxFeed, heard};
use flinttrade_host::prices::{PriceService, ServiceConfig};
use flinttrade_host::proxy::full;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_view::engine::{FeedState, PriceEvent, PriceInstruments, StopReason, route};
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
    // Each price as the broker sent it, off its tick or not.
    assert_eq!(
        quotes(&option.seen),
        [("NFO:35000".to_owned(), Some("101.07".to_owned()), false)]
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
        option.raw.contains("\"last_price\":\"101.07\""),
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
        UpstoxFeed::only(Arc::clone(&connector)),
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
    rig.connector.send(
        heard(&FeedResponse {
            r#type: Type::MarketInfo as i32,
            feeds: Default::default(),
            current_ts: 1_797_570_040_000,
            market_info: Some(MarketInfo {
                segment_status: [("NSE_FO".to_owned(), MarketStatus::NormalOpen as i32)].into(),
                ..MarketInfo::default()
            }),
        })
        .expect("a market status"),
    );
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
        Arc::new(UpstoxFeed::new(Arc::clone(&connector))),
        Arc::clone(&clock) as Arc<dyn Clock>,
        HubConfig {
            retry_after: Duration::from_secs(30),
            listener_buffer: 1,
            longest_wait: Duration::from_secs(3600),
        },
    );
    let credential = || FeedCredential {
        token: AccessToken::new(TOKEN),
        user: String::new(),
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

#[tokio::test]
async fn the_hosts_own_accounts_give_prices_with_no_desk_until_they_are_removed() {
    let rig = rig();
    let account = AccountRef::parse("upstox/main").expect("account");
    let other = AccountRef::parse("dhan/main").expect("account");
    let credential = FeedCredential {
        token: AccessToken::new(TOKEN),
        user: String::new(),
        expires_at: 4_102_444_800,
    };
    // Accounts kept elsewhere: a desk's stream brings the sign-in, and only
    // its own checks change it.
    rig.service.open_kept().await;
    assert!(rig.service.hubs().is_empty());
    let desk = open(&rig, Some(DESK), &["NFO:35000"], "last").await;
    rig.service.open_kept().await;
    assert!(rig.service.hub(&account).expect("hub").has_credential());
    drop(desk);

    let rig = self::rig();
    *rig.link.kept.lock().expect("kept") = Some(vec![
        (account.clone(), credential.clone()),
        (other.clone(), credential),
    ]);
    rig.service.open_kept().await;
    assert!(
        rig.service.hub(&other).is_none(),
        "it has no price feed here"
    );
    let hub = rig.service.hub(&account).expect("hub");
    assert!(hub.has_credential());
    assert_eq!(rig.connector.opens(), 0, "nothing wants a price yet");
    let (tap, _quotes) = tokio::sync::mpsc::unbounded_channel();
    hub.hold("NFO:35000".parse().expect("id"), tap)
        .expect("held");
    assert_eq!(rig.connector.opens(), 1);

    *rig.link.kept.lock().expect("kept") = Some(Vec::new());
    rig.service.open_kept().await;
    assert!(!hub.has_credential());
    assert!(rig.connector.last().2.lock().expect("wire").closed);
}

/// A broker's connection that gives prices and no Greeks.
#[derive(Default)]
struct Plain {
    sink: Mutex<Option<EventSink>>,
    wants: Arc<Mutex<Wants>>,
}

struct PlainConnection(Arc<Mutex<Wants>>);

impl FeedConnection for PlainConnection {
    fn hold(&self, wants: &Wants) -> Vec<InstrumentId> {
        *self.0.lock().expect("wants") = wants.clone();
        Vec::new()
    }

    fn close(&self) {}
}

impl FeedConnector for Plain {
    fn fits(&self, _: &Wants) -> Result<(), Unfit> {
        Ok(())
    }

    fn gives_greeks(&self) -> bool {
        false
    }

    fn open(&self, _: &FeedCredential, sink: EventSink) -> Box<dyn FeedConnection> {
        sink.send(SourceEvent::Open);
        *self.sink.lock().expect("sink") = Some(sink);
        Box::new(PlainConnection(Arc::clone(&self.wants)))
    }
}

fn id(text: &str) -> InstrumentId {
    text.parse().expect("an id")
}

fn traded(instrument: &str, detail: Detail, price: f64) -> Quote {
    Quote {
        instrument: id(instrument),
        detail: Some(detail),
        last_price: flinttrade_feed::price::read(price),
        last_quantity: None,
        last_traded_at: Some(trading()),
        previous_close: None,
        volume: None,
        open_interest: None,
        greeks: None,
        depth: Vec::new(),
    }
}

#[tokio::test]
async fn a_broker_that_gives_no_greeks_has_them_worked_out() {
    let plain = Arc::new(Plain::default());
    let upstox = Arc::new(FakeConnector::default());
    let service = PriceService::new(
        FakeLink::new() as Arc<dyn EngineLink>,
        UpstoxFeed::only(Arc::clone(&upstox)).with("zerodha", Arc::clone(&plain) as _),
        Arc::new(FakeClock(Mutex::new(trading()))) as Arc<dyn Clock>,
        ServiceConfig::default(),
    );
    let expires = IstDateTime::new(date!(2026 - 12 - 29), time!(15:30));
    service.work_out_greeks(Arc::new(move |instrument: &InstrumentId| {
        let chain = Chain {
            on: id("NSE_INDEX:Nifty 50"),
            expires,
            strikes: vec![Strike {
                strike: 26_000.0,
                call: Some(id("NFO:1")),
                put: Some(id("NFO:2")),
            }],
        };
        chain.holds(instrument).then(|| Arc::new(chain))
    }));
    let path = route::price_stream("zerodha", "main", &["NFO:1"], "greeks");
    let (path, query) = path.split_once('?').expect("query");
    let answer = service
        .handle(&Method::GET, path, Some(query), &headers(Some(DESK)))
        .await;
    let mut stream = Stream::new(answer);
    stream.status(FeedState::Connected, None).await;
    // A Zerodha account's prices come from Zerodha alone.
    assert_eq!(upstox.opens(), 0);
    assert_eq!(
        *plain.wants.lock().expect("wants"),
        Wants::from([
            (id("NFO:1"), Detail::Greeks),
            (id("NSE_INDEX:Nifty 50"), Detail::Last),
        ]),
        "what the option is on is streamed too"
    );

    let years = flinttrade_core::options::expiry::years_to_expiry(trading(), expires);
    let rate = flinttrade_core::options::RiskFreeRate::new(0.0, trading().date()).expect("rate");
    let option = flinttrade_core::options::black76::Black76::new(
        flinttrade_core::options::OptionKind::Call,
        26_050.0,
        26_000.0,
        years,
        rate,
    )
    .expect("an option");
    let sink = plain.sink.lock().expect("sink").clone().expect("open");
    sink.send(SourceEvent::Frame(Box::new(Frame {
        kind: FrameKind::Live,
        sent_at: None,
        quotes: vec![
            traded("NFO:1", Detail::Greeks, option.price(0.12).expect("price")),
            traded("NSE_INDEX:Nifty 50", Detail::Last, 26_050.0),
        ],
        segments: Vec::new(),
        refused: Vec::new(),
    })));
    stream.until(|seen| !quotes(seen).is_empty()).await;
    let Some(PriceEvent::Quote(quote)) = stream.seen.last() else {
        panic!("a quote");
    };
    assert_eq!(quote.instrument, "NFO:1");
    let (greeks, right) = (
        quote.greeks.expect("greeks"),
        option.greeks(0.12).expect("greeks"),
    );
    for (got, want) in [
        (greeks.iv, 0.12),
        (greeks.delta, right.delta),
        (greeks.gamma, right.gamma),
        (greeks.theta, right.theta),
        (greeks.vega, right.vega),
    ] {
        assert!((got - want).abs() < 1e-3, "{got} {want}");
    }
    assert_eq!(
        quotes(&stream.seen).len(),
        1,
        "only what the desk asked for"
    );
}

/// A broker that serves no instrument asked of it.
struct Elsewhere;

impl FeedConnector for Elsewhere {
    fn fits(&self, wants: &Wants) -> Result<(), Unfit> {
        wants
            .keys()
            .next()
            .map_or(Ok(()), |other| Err(Unfit::Unsupported(other.clone())))
    }

    fn open(&self, _: &FeedCredential, _: EventSink) -> Box<dyn FeedConnection> {
        panic!("nothing to open it for")
    }
}

#[tokio::test]
async fn a_resting_orders_contract_is_held_where_a_broker_serves_it() {
    let plain = Arc::new(Plain::default());
    let link = FakeLink::new();
    let account = |name: &str| {
        let credential = FeedCredential {
            token: AccessToken::new(TOKEN),
            user: String::new(),
            expires_at: 4_102_444_800,
        };
        (AccountRef::parse(name).expect("account"), credential)
    };
    *link.kept.lock().expect("kept") =
        Some(vec![account("deltaexchange/main"), account("zerodha/main")]);
    let service = PriceService::new(
        link as Arc<dyn EngineLink>,
        Feeds::default()
            .with("deltaexchange", Arc::new(Elsewhere))
            .with("zerodha", Arc::clone(&plain) as _),
        Arc::new(FakeClock(Mutex::new(trading()))) as Arc<dyn Clock>,
        ServiceConfig::default(),
    );
    service.open_kept().await;
    let (ticks, _quotes) = HubTicks::new(Arc::clone(&service));
    assert!(ticks.subscribe("NFO", "NIFTY29DEC2626000CE", Some("NFO:1")));
    settle().await;
    assert_eq!(
        *plain.wants.lock().expect("wants"),
        Wants::from([(id("NFO:1"), Detail::Last)])
    );
}
