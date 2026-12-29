//! Past candles through the running host: a local server stands in for
//! Upstox.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::listed::Listed;
use flinttrade_host::history::{History, HistoryRoutes};
use flinttrade_host::listed::ListedBook;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::{Host, bind_loopback};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, datetime, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

/// The stand-in: what it was asked, and what it answers.
struct Upstox {
    asked: Mutex<Vec<String>>,
    answer: Mutex<(u16, String)>,
}

impl Upstox {
    fn set(&self, status: u16, candles: &Value) {
        let body = json!({"status": "success", "data": {"candles": candles}});
        *self.answer.lock().expect("answer") = (status, body.to_string());
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().expect("asked"))
    }
}

async fn upstox() -> (SocketAddr, Arc<Upstox>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let upstox = Arc::new(Upstox {
        asked: Mutex::default(),
        answer: Mutex::new((200, String::new())),
    });
    let serving = Arc::clone(&upstox);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            let path = ask.split(' ').nth(1).unwrap_or_default().to_owned();
            serving.asked.lock().expect("asked").push(path);
            let (status, body) = serving.answer.lock().expect("answer").clone();
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    (addr, upstox)
}

struct Running {
    addr: SocketAddr,
    upstox: Arc<Upstox>,
    rig: Rig,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn get(&self, query: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/prices/history?{query}");
        send(
            self.addr,
            "GET",
            &path,
            &[("Authorization", &bearer)],
            &json!({}),
        )
        .await
    }
}

/// The host at 10:30 on Friday 18 December 2026, with one ITC future listed.
async fn host(workspace: &Path) -> Running {
    let rig = rig();
    rig.clock.set(trading());
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let (addr, upstox) = upstox().await;
    let book = Arc::new(ListedBook::default());
    let file = json!([
        {"segment": "NSE_EQ", "isin": "INE154A01025", "name": "ITC LTD", "trading_symbol": "ITC",
         "instrument_key": "NSE_EQ|INE154A01025"},
        {"segment": "NSE_FO", "instrument_type": "FUT", "instrument_key": "NSE_FO|1",
         "underlying_symbol": "ITC", "underlying_key": "NSE_EQ|INE154A01025", "lot_size": 20,
         "expiry": datetime!(2026-12-24 23:59:59 +5:30).unix_timestamp() * 1000},
    ]);
    let listed = Listed::from_upstox(file.to_string().as_bytes()).expect("file");
    book.load(
        flinttrade_engine::market::Exchange::Nse,
        date!(2026 - 12 - 18),
        listed,
    );
    let history = History::new(&format!("http://{addr}"), book, clock, workspace).expect("history");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9)))
        .with_history(HistoryRoutes::new(Arc::new(history), workspace));
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        upstox,
        rig,
        _shutdown: shutdown,
    }
}

const ITC: &str = "instrument=NSE:INE154A01025";

#[tokio::test(flavor = "multi_thread")]
async fn downloads_a_day_once_and_answers_from_disk_after() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.upstox.set(
        200,
        &json!([
            ["2026-12-17T09:16:00+05:30", 7.43, 7.5, 7.4, 7.4525, 10, 0],
            ["2026-12-17T09:15:00+05:30", 7.4, 7.5, 7.4, 7.43, 20, 0],
        ]),
    );
    let days = format!("{ITC}&interval=1m&from=2026-12-16&to=2026-12-17");
    let (status, answer) = host.get(&days).await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({
            "instrument": "NSE:INE154A01025",
            "candles": [
                ["2026-12-17T09:15:00+05:30", "7.4", "7.5", "7.4", "7.43", "20", "0"],
                ["2026-12-17T09:16:00+05:30", "7.43", "7.5", "7.4", "7.4525", "10", "0"],
            ],
        })
    );
    assert_eq!(
        host.upstox.asked(),
        ["/v3/historical-candle/NSE_EQ%7CINE154A01025/minutes/1/2026-12-17/2026-12-16"]
    );
    // No internet now, and not needed.
    host.upstox.set(500, &json!([]));
    assert_eq!(host.get(&days).await.1, answer);
    assert!(host.upstox.asked().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn todays_finished_minutes_come_too_and_are_asked_for_again() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    host.upstox.set(
        200,
        &json!([
            ["2026-12-18T10:30:00+05:30", 7.43, 7.5, 7.4, 7.45, 10, 0],
            ["2026-12-18T10:29:00+05:30", 7.4, 7.5, 7.4, 7.43, 20, 0],
        ]),
    );
    let today = "instrument=NFO:1&interval=1m&from=2026-12-18&to=2026-12-18";
    let count = |answer: &Value| answer["data"]["candles"].as_array().map(Vec::len);
    assert_eq!(count(&host.get(today).await.1), Some(1));
    assert_eq!(
        host.upstox.asked(),
        ["/v3/historical-candle/intraday/NSE_FO%7C1/minutes/1"]
    );
    host.rig
        .clock
        .set(IstDateTime::new(date!(2026 - 12 - 18), time!(10:31)));
    assert_eq!(count(&host.get(today).await.1), Some(2));
    // Today's daily candle is not known today.
    host.upstox.asked();
    let daily = format!("{ITC}&interval=1d&from=2026-12-18&to=2026-12-18");
    assert_eq!(count(&host.get(&daily).await.1), Some(0));
    assert!(host.upstox.asked().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_there_is_none_and_asks_again() {
    let dir = signed_in_workspace();
    let host = host(dir.path()).await;
    let day = format!("{ITC}&interval=1d&from=2026-12-17&to=2026-12-17");
    for (upstox, status, code) in [
        (500, 502, "history_unavailable"),
        (401, 409, "history_sign_in_needed"),
        (429, 429, "history_busy"),
        (400, 404, "no_history"),
    ] {
        host.upstox.set(upstox, &json!([]));
        let (got, answer) = host.get(&day).await;
        assert_eq!((got, &answer["error"]), (status, &json!(code)));
    }
    host.upstox.set(
        200,
        &json!([["2026-12-17T00:00:00+05:30", 7, 8, 6, 7.5, 1, 0]]),
    );
    assert_eq!(host.get(&day).await.0, 200);
    // A token the lists do not name could be any contract.
    let gone = "instrument=NFO:9&interval=1d&from=2026-12-17&to=2026-12-17";
    assert_eq!(host.get(gone).await.1["error"], "no_history");
    for bad in [
        "interval=1m&from=2026-12-17&to=2026-12-17".to_owned(),
        format!("{ITC}&interval=5m&from=2026-12-17&to=2026-12-17"),
        format!("{ITC}&interval=1m&from=2026-12-18&to=2026-12-17"),
        format!("{ITC}&interval=1m&from=2026-12-18&to=2026-12-19"),
        format!("{ITC}&interval=1m&from=2026-10-01&to=2026-12-17"),
    ] {
        let (status, answer) = host.get(&bad).await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("history_invalid")),
            "{bad}"
        );
    }
    let path = format!("/api/v1/prices/history?{day}");
    assert_eq!(send(host.addr, "GET", &path, &[], &json!({})).await.0, 401);
}
