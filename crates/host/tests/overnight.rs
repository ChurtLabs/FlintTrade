//! The overnight run through the running host: a local server stands in for
//! Upstox and the clock is set by hand.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::tries::TryHistory as _;
use flinttrade_host::history::History;
use flinttrade_host::listed::ListedBook;
use flinttrade_host::overnight::Overnight;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::strategies::StrategiesDb;
use flinttrade_store::tries::TriesDb;
use flinttrade_strategy::code;
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::format_description::well_known::Iso8601;
use time::macros::{date, time};
use time::{Date, Time, Weekday};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const RULES: &str = r#"strategy("My trend", candle="1d", holding="overnight")
days = setting(20, min=10, max=100, step=5)

average = sma(close, days)

def on_candle():
    if close > average and position == 0:
        buy(equity_percent=95)
    if close < average:
        close_position()
"#;
const DAY: Date = date!(2026 - 12 - 17);

/// Daily candles for the days in the ask, `/…/{to}/{from}`.
fn candles(ask: &str) -> Value {
    let path = ask.split_whitespace().nth(1).unwrap_or_default();
    let mut parts = path.rsplit('/');
    let mut day = || Date::parse(parts.next()?, &Iso8601::DATE).ok();
    let mut rows = Vec::new();
    if let (Some(from), Some(to)) = (day(), day()) {
        let mut at = to;
        while at >= from {
            if !matches!(at.weekday(), Weekday::Saturday | Weekday::Sunday) {
                let n = i64::from(at.to_julian_day());
                let open = 1_000 + (n % 97) - (n % 13);
                let close = 1_000 + ((n + 1) % 97) - ((n + 1) % 13);
                let (high, low) = (open.max(close) + 2, open.min(close) - 2);
                rows.push(json!([
                    format!("{at}T00:00:00+05:30"),
                    open,
                    high,
                    low,
                    close,
                    100_000,
                    0
                ]));
            }
            let Some(before) = at.previous_day() else {
                break;
            };
            at = before;
        }
    }
    json!({"status": "success", "data": {"candles": rows}})
}

#[derive(Default)]
struct Upstox {
    /// It answers nothing.
    silent: AtomicBool,
    /// It answers that it is out of order.
    broken: AtomicBool,
}

async fn server(upstox: Arc<Upstox>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            while upstox.silent.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let body = candles(&String::from_utf8_lossy(&ask[..count])).to_string();
            let status = if upstox.broken.load(Ordering::Relaxed) {
                500
            } else {
                200
            };
            let answer = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    addr
}

struct Running {
    addr: SocketAddr,
    upstox: Arc<Upstox>,
    overnight: Overnight,
    rig: Rig,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/overnight{path}");
        send(
            self.addr,
            method,
            &path,
            &[("Authorization", &bearer)],
            body,
        )
        .await
    }

    async fn set(&self, settings: &Value) {
        let (status, answer) = self.ask("PUT", "", settings).await;
        assert_eq!(status, 200, "{answer}");
    }

    /// One look at a moment.
    async fn look(&self, day: Date, clock: Time) {
        self.rig.clock.set(IstDateTime::new(day, clock));
        self.overnight.look().await;
    }

    async fn reports(&self) -> Vec<Value> {
        let (status, answer) = self.ask("GET", "/reports", &json!({})).await;
        assert_eq!(status, 200, "{answer}");
        answer["data"]["reports"].as_array().expect("list").clone()
    }
}

async fn host(workspace: &Path) -> Running {
    let rig = rig();
    rig.clock.set(IstDateTime::new(DAY, time!(12:00)));
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let upstox = Arc::new(Upstox::default());
    let base = format!("http://{}", server(Arc::clone(&upstox)).await);
    let book = Arc::new(ListedBook::default());
    let history = History::new(&base, book, Arc::clone(&clock), workspace).expect("history");
    let overnight = Overnight::new(Arc::new(history), clock, workspace);
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host =
        Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_overnight(overnight.clone());
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        upstox,
        overnight,
        rig,
        _shutdown: shutdown,
    }
}

fn strategies(workspace: &Path) -> StrategiesDb {
    StrategiesDb::open(&workspace.join("strategies.db")).expect("strategies")
}

/// A workspace with one saved strategy, and its id.
fn workspace() -> (tempfile::TempDir, i64) {
    let dir = signed_in_workspace();
    let file = code::read(RULES).expect("the strategy");
    let id = strategies(dir.path())
        .create(&file, None, 0)
        .expect("saved");
    (dir, id)
}

fn settings(id: i64, more: &Value) -> Value {
    let mut settings = json!({
        "on": true, "start": "18:00", "shares": ["NSE:INE154A01025"],
        "strategies": [id], "forecaster": false, "broker": "zerodha", "money": "100000",
    });
    let into = settings.as_object_mut().expect("object");
    into.extend(more.as_object().expect("object").clone());
    settings
}

#[tokio::test(flavor = "multi_thread")]
async fn a_night_tests_the_saved_strategy_and_changes_nothing() {
    let (dir, id) = workspace();
    let host = host(dir.path()).await;
    host.look(DAY, time!(23:00)).await;
    assert!(host.reports().await.is_empty(), "off until turned on");
    host.set(&settings(id, &json!({}))).await;
    host.look(DAY, time!(17:59)).await;
    assert!(host.reports().await.is_empty(), "the day is not over");

    host.look(DAY, time!(18:00)).await;
    let reports = host.reports().await;
    let [report] = &reports[..] else {
        panic!("{reports:?}")
    };
    let idea = format!("saved strategy {id}");
    assert_eq!(report["finished"], true);
    assert_eq!(report["sealed_from"], "2026-04-01");
    assert_eq!(report["names"][&idea], "My trend");
    let tested = &report["tested"][0];
    assert_eq!(tested["idea"], idea);
    let versions = tested["versions"].as_array().expect("versions");
    assert_eq!(versions.len(), 3, "itself, one step down and one up");
    assert!(versions[0].as_str().expect("name").starts_with("as saved"));
    let checks = tested["ending"]["failed"]["checks"].as_array();
    assert_eq!(checks.expect("made-up prices fail").len(), 9, "{tested}");

    // Nothing was put to use, and the sealed dates are still shut.
    let db = strategies(dir.path());
    assert_eq!(db.versions(id).expect("versions").len(), 1);
    let mut tries = TriesDb::open(&dir.path().join("backtest_tries.db")).expect("tries");
    let mut record = tries.at(0);
    assert_eq!(record.first_tries(&idea).expect("tries").len(), 3);
    flinttrade_core::tries::TryRecord::open_sealed(&mut record, &idea, "x", DAY)
        .expect("never opened before");

    // Once a night, and nothing again until something is new.
    host.look(DAY, time!(23:00)).await;
    assert_eq!(host.reports().await.len(), 1);
    host.look(date!(2026 - 12 - 18), time!(18:00)).await;
    let reports = host.reports().await;
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[0]["left"], json!([[idea, "nothing_new"]]));
    // Other money is another test.
    host.set(&settings(id, &json!({"money": "50000"}))).await;
    host.look(date!(2026 - 12 - 19), time!(18:00)).await;
    assert_eq!(host.reports().await[0]["tested"][0]["idea"], idea);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_night_without_prices_says_so() {
    let (dir, id) = workspace();
    let host = host(dir.path()).await;
    host.set(&settings(id, &json!({}))).await;
    host.look(DAY, time!(18:00)).await;
    // The versions are known now, and another share has no prices.
    let other = json!({"shares": ["NSE:INE002A01018"], "forecaster": true});
    host.set(&settings(id, &other)).await;
    host.upstox.broken.store(true, Ordering::Relaxed);
    host.look(date!(2026 - 12 - 18), time!(18:00)).await;
    let reports = host.reports().await;
    let tested = reports[0]["tested"].as_array().expect("tests");
    assert_eq!(tested.len(), 2);
    for test in tested {
        let why = test["ending"]["broken"].as_str().expect("a reason");
        assert!(why.contains("history_unavailable"), "{why}");
    }
    // It counts for nothing, so the next night tests again.
    host.upstox.broken.store(false, Ordering::Relaxed);
    let other = json!({"shares": ["NSE:INE002A01018"]});
    host.set(&settings(id, &other)).await;
    host.look(date!(2026 - 12 - 19), time!(18:00)).await;
    let latest = &host.reports().await[0];
    assert!(
        latest["tested"][0]["ending"]["failed"].is_object(),
        "{latest}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_ends_the_night() {
    let (dir, id) = workspace();
    let host = Arc::new(host(dir.path()).await);
    host.set(&settings(id, &json!({}))).await;
    let (status, answer) = host.ask("POST", "/stop", &json!({})).await;
    assert_eq!((status, &answer["error"]), (409, &json!("not_running")));

    host.upstox.silent.store(true, Ordering::Relaxed);
    let night = tokio::spawn({
        let host = Arc::clone(&host);
        async move { host.look(DAY, time!(18:00)).await }
    });
    while host.ask("GET", "", &json!({})).await.1["data"]["state"] != "prices" {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let (status, answer) = host.ask("POST", "/stop", &json!({})).await;
    assert_eq!((status, &answer["data"]["stopping"]), (200, &json!(true)));
    host.upstox.silent.store(false, Ordering::Relaxed);
    night.await.expect("ended");
    let left = json!([[format!("saved strategy {id}"), "stopped"]]);
    assert_eq!(host.reports().await[0]["left"], left);
    host.look(DAY, time!(19:00)).await;
    assert_eq!(host.reports().await.len(), 1, "stopped for the night");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_settings_that_can_run_are_kept() {
    let (dir, id) = workspace();
    let host = host(dir.path()).await;
    let (status, answer) = host.ask("GET", "", &json!({})).await;
    assert_eq!(
        (status, &answer["data"]["settings"]["on"]),
        (200, &json!(false))
    );
    for wrong in [
        json!({"start": "15:00"}),
        json!({"shares": []}),
        json!({"shares": ["NFO:12345"]}),
        json!({"shares": ["NSE:INE154A01025", "NSE:INE154A01025"]}),
        json!({"strategies": []}),
        json!({"strategies": [id + 1]}),
        json!({"broker": null}),
        json!({"broker": "nobody"}),
        json!({"money": "0"}),
        json!({"own_percent": 19}),
        json!({"own_percent": 101}),
        json!({"own_percent": 25, "broker": "kotakneo"}),
        json!({"live": true}),
    ] {
        let (status, answer) = host.ask("PUT", "", &settings(id, &wrong)).await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("overnight_invalid")),
            "{wrong}"
        );
    }
    let path = "/api/v1/overnight";
    let (status, _) = send(host.addr, "PUT", path, &[], &settings(id, &json!({}))).await;
    assert_eq!(status, 401);
    let (_, answer) = host.ask("GET", "", &json!({})).await;
    assert_eq!(answer["data"]["settings"]["on"], false);
    assert_eq!(answer["data"]["settings"]["own_percent"], 100);
    host.set(&settings(id, &json!({"own_percent": 25}))).await;
    let (_, answer) = host.ask("GET", "", &json!({})).await;
    assert_eq!(answer["data"]["settings"]["own_percent"], 25);
}
