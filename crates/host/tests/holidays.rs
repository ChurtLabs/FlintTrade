//! The exchanges' holidays, read from a local server that stands in for
//! Upstox.

#[path = "support/feed.rs"]
mod feed;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::Market as _;
use flinttrade_engine::market::LoadedMarket;
use flinttrade_host::engine::calendar;
use flinttrade_host::holidays::Holidays;
use flinttrade_host::prices::hub::Clock;
use flinttrade_store::calendars::Calendars;
use flinttrade_view::engine::{FeedState, StopReason};
use serde_json::{Value, json};
use time::macros::{date, datetime, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

type Reply = Arc<Mutex<(u16, String)>>;

async fn upstox(status: u16, body: &Value) -> (String, Reply) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let reply: Reply = Arc::new(Mutex::new((status, body.to_string())));
    let serving = Arc::clone(&reply);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            let (status, body) = if ask.starts_with("GET /v2/market/holidays HTTP") {
                serving.lock().expect("reply").clone()
            } else {
                (404, String::new())
            };
            let text = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(text.as_bytes()).await;
        }
    });
    (base, reply)
}

fn closed(date: &str) -> Value {
    json!({"date": date, "description": "Holiday", "holiday_type": "TRADING_HOLIDAY",
           "closed_exchanges": ["NSE", "NFO", "BSE", "BFO"], "open_exchanges": []})
}

fn year(rows: &[Value]) -> Value {
    json!({"status": "success", "data": rows})
}

async fn soon(what: impl Fn() -> bool) {
    for _ in 0..500 {
        if what() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never happened");
}

#[tokio::test]
async fn the_list_is_read_kept_and_answers_per_exchange() {
    let dir = tempfile::tempdir().expect("dir");
    let rig = rig();
    let (base, _) = upstox(200, &year(&[closed("2026-12-25")])).await;
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let holidays = Holidays::new(&base, clock, dir.path()).expect("holidays");
    assert_eq!(holidays.days("NSE", 2026), None);
    assert!(holidays.refresh().await);
    let days = holidays.days("NSE", 2026).expect("days");
    assert!(days.contains(&date!(2026 - 12 - 25)));
    assert_eq!(holidays.days("NSE", 2027), None, "another year");
    let kept = Calendars::of_workspace(dir.path())
        .known_on(date!(2026 - 12 - 18))
        .expect("read");
    assert!(kept.is_some());
}

#[tokio::test]
async fn a_list_that_runs_into_the_next_year_answers_for_its_own() {
    let dir = tempfile::tempdir().expect("dir");
    let rig = rig();
    let list = year(&[closed("2026-12-25"), closed("2027-01-26")]);
    let (base, _) = upstox(200, &list).await;
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let holidays = Holidays::new(&base, clock, dir.path()).expect("holidays");
    assert!(holidays.refresh().await);
    let days = holidays.days("NSE", 2026).expect("days");
    assert_eq!(
        days.into_iter().collect::<Vec<_>>(),
        [date!(2026 - 12 - 25)]
    );
    assert_eq!(holidays.days("NSE", 2027), None);
}

#[tokio::test]
async fn a_bad_answer_is_refused_and_an_old_list_lasts_a_day() {
    let dir = tempfile::tempdir().expect("dir");
    let rig = rig();
    let (base, reply) = upstox(200, &year(&[closed("2026-12-25")])).await;
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let holidays = Holidays::new(&base, clock, dir.path()).expect("holidays");
    assert!(holidays.refresh().await);
    for (status, body) in [
        (401, json!({"status": "error"}).to_string()),
        (200, "<html>".to_owned()),
        (200, year(&[]).to_string()),
        (200, year(&[closed("2025-12-25")]).to_string()),
    ] {
        *reply.lock().expect("reply") = (status, body.clone());
        assert!(!holidays.refresh().await, "{body}");
    }
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 19), time!(10:00)));
    assert!(holidays.days("NSE", 2026).is_some());
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 19), time!(11:00)));
    assert_eq!(holidays.days("NSE", 2026), None);
}

#[tokio::test]
async fn the_engines_market_follows_the_list() {
    let dir = tempfile::tempdir().expect("dir");
    let rig = rig();
    let (base, _) = upstox(200, &year(&[closed("2026-12-25")])).await;
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let holidays = Arc::new(Holidays::new(&base, Arc::clone(&clock), dir.path()).expect("new"));
    let market = Arc::new(LoadedMarket::new());
    tokio::spawn(calendar::keep_loaded(
        Arc::clone(&holidays),
        Arc::clone(&market),
        clock,
    ));
    assert_eq!(market.trading_day("NSE", date!(2026 - 12 - 24)), None);
    tokio::spawn(Arc::clone(&holidays).keep_loaded(Arc::clone(&rig.service)));
    soon(|| market.trading_day("NSE", date!(2026 - 12 - 24)) == Some(true)).await;
    assert_eq!(
        market.trading_day("NFO", date!(2026 - 12 - 25)),
        Some(false)
    );
}

#[tokio::test]
async fn an_announced_saturday_session_opens_the_feed() {
    let dir = tempfile::tempdir().expect("dir");
    let rig = rig();
    rig.clock
        .set(IstDateTime::new(date!(2026 - 12 - 19), time!(11:00)));
    let mut stream = Stream::new(open(&rig, Some(DESK), &["NFO:35000"], "last").await);
    stream
        .status(FeedState::Stopped, Some(StopReason::MarketClosed))
        .await;
    let ms = |at: time::PrimitiveDateTime| {
        at.assume_offset(time::macros::offset!(+5:30))
            .unix_timestamp()
            * 1000
    };
    let saturday = json!({
        "date": "2026-12-19", "holiday_type": "SPECIAL_TIMING", "closed_exchanges": [],
        "open_exchanges": [{"exchange": "NFO", "start_time": ms(datetime!(2026-12-19 09:15)),
                            "end_time": ms(datetime!(2026-12-19 12:30))}]
    });
    let (base, _) = upstox(200, &year(&[saturday, closed("2026-12-25")])).await;
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let holidays = Arc::new(Holidays::new(&base, clock, dir.path()).expect("holidays"));
    tokio::spawn(holidays.keep_loaded(Arc::clone(&rig.service)));
    soon(|| rig.connector.opens() == 1).await;
}
