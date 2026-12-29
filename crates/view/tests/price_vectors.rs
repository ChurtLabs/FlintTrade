//! Replays the live price stream and the instruments answer recorded from
//! the engine host's own handlers by `crates/host/tests/prices.rs`: every
//! event reads into its type and writes back as the same JSON.

use std::path::PathBuf;

use flinttrade_view::engine::{
    Answer, FeedState, PriceEvent, PriceInstruments, PriceShares, SseReader, StopReason, route,
};

fn vector(name: &str) -> String {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests",
        "vectors",
        "engine",
        name,
    ]
    .iter()
    .collect();
    std::fs::read_to_string(path).expect("vector file")
}

fn events(text: &str) -> Vec<(String, PriceEvent)> {
    let mut reader = SseReader::new();
    reader
        .push(text.as_bytes())
        .into_iter()
        .map(|data| {
            let event = PriceEvent::read(&data).unwrap_or_else(|e| panic!("{data}: {e}"));
            // Writes back as the same JSON.
            let back = serde_json::to_value(&event).expect("serialise");
            let sent: serde_json::Value = serde_json::from_str(&data).expect("json");
            assert_eq!(back, sent, "{data}");
            (data, event)
        })
        .collect()
}

#[test]
fn reads_the_recorded_stream() {
    assert_eq!(
        route::price_stream(
            "upstox",
            "main",
            &["NFO:35000", "NSE_INDEX:Nifty 50"],
            "depth"
        ),
        "/api/v1/prices/stream?account=upstox%2Fmain&instruments=NFO%3A35000,NSE_INDEX%3ANifty%2050&detail=depth"
    );
    // Each instrument at its own detail: all at last, some raised.
    assert_eq!(
        route::price_stream_detailed(
            "upstox",
            "main",
            &["NFO:35000", "NFO:35001", "NSE_INDEX:Nifty 50"],
            &["NFO:35000"],
            &["NFO:35001"],
        ),
        "/api/v1/prices/stream?account=upstox%2Fmain&instruments=NFO%3A35000,NFO%3A35001,NSE_INDEX%3ANifty%2050&detail=last&greeks=NFO%3A35000&depth=NFO%3A35001"
    );
    assert_eq!(
        route::price_stream_detailed("upstox", "main", &["NFO:1"], &[], &[]),
        route::price_stream("upstox", "main", &["NFO:1"], "last")
    );
    let text = vector("price_stream.sse");
    let read = events(&text);
    let kinds: Vec<&str> = read.iter().map(|(_, event)| event.name()).collect();
    assert_eq!(
        kinds,
        [
            "status", "status", "quote", "quote", "market", "status", "status"
        ]
    );

    let PriceEvent::Quote(snapshot) = &read[2].1 else {
        panic!("a quote")
    };
    assert_eq!(snapshot.instrument, "NFO:35000");
    assert!(snapshot.snapshot);
    assert_eq!(snapshot.detail.as_deref(), Some("depth"));
    assert_eq!(
        snapshot.last_price.map(|p| p.to_string()).as_deref(),
        Some("245.35")
    );
    assert_eq!(
        snapshot.previous_close.map(|p| p.to_string()).as_deref(),
        Some("230.00")
    );
    let at = snapshot.last_traded_at.expect("trade time");
    assert_eq!(at.as_offset().offset().whole_minutes(), 330);
    assert_eq!(
        (snapshot.volume, snapshot.open_interest),
        (Some(1_234_500), Some(3_456_750))
    );
    let greeks = snapshot.greeks.expect("greeks");
    assert_eq!((greeks.iv, greeks.delta), (14.25, 0.52));
    assert_eq!(snapshot.depth.len(), 2);
    assert_eq!(snapshot.depth[1].bid_price, None);
    assert_eq!(
        snapshot.depth[1]
            .ask_price
            .map(|p| p.to_string())
            .as_deref(),
        Some("245.60")
    );

    let PriceEvent::Quote(live) = &read[3].1 else {
        panic!("a quote")
    };
    assert!(!live.snapshot);
    assert!(live.depth.is_empty() && live.greeks.is_none());

    let PriceEvent::Status(stopped) = &read[6].1 else {
        panic!("a status")
    };
    assert_eq!(
        (stopped.state, stopped.reason),
        (FeedState::Stopped, Some(StopReason::SignInNeeded))
    );
    let PriceEvent::Status(again) = &read[5].1 else {
        panic!("a status")
    };
    assert_eq!(
        (again.state, again.attempt),
        (FeedState::Reconnecting, Some(1))
    );
    // No credential and no broker key in anything the desk reads.
    assert!(!text.contains("token") && !text.contains('|'));
}

#[test]
fn reads_events_in_pieces_and_unknown_ones() {
    let text = vector("price_stream.sse");
    let mut reader = SseReader::new();
    let mut whole = Vec::new();
    for piece in text.as_bytes().chunks(7) {
        whole.extend(reader.push(piece));
    }
    assert_eq!(whole.len(), 7);
    // CRLF line ends, comments and several data lines.
    let mut reader = SseReader::new();
    let data = reader
        .push(b": keep-alive\r\n\r\nevent: x\r\ndata: {\"type\":\r\ndata: \"later\"}\r\n\r\n");
    assert_eq!(data, ["{\"type\":\n\"later\"}"]);
    assert_eq!(
        PriceEvent::read(&data[0]).expect("read"),
        PriceEvent::Unknown
    );
    let status =
        PriceEvent::read(r#"{"type":"status","state":"paused","reason":"tea"}"#).expect("read");
    let PriceEvent::Status(status) = status else {
        panic!("status")
    };
    assert_eq!(
        (status.state, status.reason),
        (FeedState::Unknown, Some(StopReason::Unknown))
    );
    // A line past the limit breaks the stream rather than growing for ever.
    let mut reader = SseReader::new();
    assert!(reader.push(&vec![b'a'; SseReader::MOST + 1]).is_empty());
    assert!(reader.is_broken());
}

#[test]
fn reads_the_instruments_by_flinttrades_ids() {
    assert_eq!(
        route::price_instruments("upstox", "main", "NIFTY"),
        "/api/v1/prices/instruments?account=upstox%2Fmain&underlying=NIFTY"
    );
    let recorded: serde_json::Value =
        serde_json::from_str(&vector("price_instruments.json")).expect("json");
    assert_eq!(recorded["status"], 200);
    let answer: Answer<PriceInstruments> =
        serde_json::from_value(recorded["body"].clone()).expect("instruments");
    assert_eq!(
        serde_json::to_value(&answer).expect("json"),
        recorded["body"]
    );
    let book = answer.data;
    assert_eq!(book.underlying, "NIFTY");
    assert_eq!(book.index.instrument, "NSE_INDEX:Nifty 50");
    assert_eq!(book.future.instrument, "NFO:49229");
    assert_eq!((book.future.lot_size, book.options.lot_size), (65, 65));
    assert_eq!(
        book.options
            .contracts
            .iter()
            .map(|c| (c.strike.as_str(), c.kind.as_str(), c.instrument.as_str()))
            .collect::<Vec<_>>(),
        [
            ("25950", "CE", "NFO:50110"),
            ("25950", "PE", "NFO:50111"),
            ("26000", "CE", "NFO:50112"),
            ("26000", "PE", "NFO:50113"),
        ]
    );
}

#[test]
fn reads_listed_shares_by_flinttrades_ids() {
    assert_eq!(
        route::price_shares(&["NSE:RELIANCE".to_owned(), "NSE:M&M".to_owned()]),
        "/api/v1/prices/shares?symbols=NSE%3ARELIANCE,NSE%3AM%26M"
    );
    assert_eq!(
        route::find_shares("tata mo"),
        "/api/v1/prices/shares?find=tata%20mo"
    );
    let body = serde_json::json!({ "status": "ok", "data": { "shares": [{
        "exchange": "NSE",
        "symbol": "RELIANCE",
        "company": "RELIANCE INDUSTRIES LTD",
        "instrument": "NSE:INE002A01018",
    }] } });
    let answer: Answer<PriceShares> = serde_json::from_value(body.clone()).expect("shares");
    assert_eq!(answer.data.shares[0].instrument, "NSE:INE002A01018");
    assert_eq!(serde_json::to_value(&answer).expect("json"), body);
}
