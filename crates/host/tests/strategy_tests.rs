//! Tests of a strategy through the running host: a local server stands in
//! for Upstox and for the place of the optional download.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use feed::*;
use flinttrade_core::data::bar::Bar;
use flinttrade_core::data::nse_events::{Event, EventKind};
use flinttrade_core::data::time::BarInterval;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::listed::Listed;
use flinttrade_host::history::History;
use flinttrade_host::listed::ListedBook;
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::strategy_tests::{Download, StrategyTests};
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::candles::{Candles, Downloaded, Series};
use flinttrade_store::events::Events;
use flinttrade_store::strategies::StrategiesDb;
use flinttrade_strategy::code;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use support::send;
use support::session::{session, signed_in_workspace};
use time::Time;
use time::macros::date;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

/// Buys when a five-minute candle closes above its opening, and sells when
/// one closes below.
const RULES: &str = r#"strategy("Up", candle="5m", holding="overnight")
units = setting(1, min=1, max=100)

def on_candle():
    if close > open:
        buy(units=units)
    if close < open:
        close_position()
"#;

/// A minute's candles on 17 December 2026 from 09:15, five by five: up,
/// down, up, down, then a last one that is not finished.
fn minutes() -> Value {
    let mut rows = Vec::new();
    for (group, minute) in (0..4)
        .flat_map(|g| (0..5).map(move |m| (g, m)))
        .chain([(4, 0)])
    {
        let at = 15 + group * 5 + minute;
        let step = if group % 2 == 0 { minute } else { 4 - minute };
        let price = 100 + step;
        let close = if group % 2 == 0 { price + 1 } else { price };
        let open = if group % 2 == 0 { price } else { price + 1 };
        rows.push(json!([
            format!("2026-12-17T09:{at:02}:00+05:30"),
            open,
            price + 1,
            price,
            close,
            10,
            0
        ]));
    }
    rows.reverse();
    json!({"status": "success", "data": {"candles": rows}})
}

/// The stand-in. It answers nothing while `silent`.
async fn server(file: Vec<u8>) -> (SocketAddr, Arc<AtomicBool>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let silent = Arc::new(AtomicBool::new(false));
    let quiet = Arc::clone(&silent);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            while quiet.load(Ordering::Relaxed) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let body = if ask.contains("/python") {
                file.clone()
            } else if ask.contains("2026-12-17") {
                minutes().to_string().into_bytes()
            } else {
                br#"{"status":"success","data":{"candles":[]}}"#.to_vec()
            };
            let head = format!(
                "HTTP/1.1 200 X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        }
    });
    (addr, silent)
}

fn wheel() -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in ["python.wasm", "python-stdlib.zip"] {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(format!("wasi_python/artifacts/{name}"), options)
            .expect("member");
        zip.write_all(name.as_bytes()).expect("written");
    }
    zip.finish().expect("zip").into_inner()
}

struct Running {
    addr: SocketAddr,
    silent: Arc<AtomicBool>,
    _rig: Rig,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/strategy-tests{path}");
        send(
            self.addr,
            method,
            &path,
            &[("Authorization", &bearer)],
            body,
        )
        .await
    }

    /// Reads `path` until it is in one of `states`.
    async fn until(&self, path: &str, states: &[&str]) -> Value {
        for _ in 0..500 {
            let (status, answer) = self.ask("GET", path, &json!({})).await;
            assert_eq!(status, 200, "{answer}");
            if states.contains(&answer["data"]["state"].as_str().expect("state")) {
                return answer["data"].clone();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("{path} never came to {states:?}");
    }

    /// Runs a test to its end.
    async fn test(&self, body: &Value) -> Value {
        let (status, answer) = self.ask("POST", "", body).await;
        assert_eq!(status, 202, "{answer}");
        let id = answer["data"]["id"].as_u64().expect("id");
        self.until(&format!("/{id}"), &["done", "failed", "stopped"])
            .await
    }
}

/// The host at 10:30 on Friday 18 December 2026. The download it expects is
/// `expected`, and the one it is offered is [`wheel`].
async fn host(workspace: &Path, program: PathBuf, expected: &[u8]) -> Running {
    let rig = rig();
    rig.clock.set(trading());
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let (server, silent) = server(wheel()).await;
    let base = format!("http://{server}");
    let files = DailyRoutes::new(&base, &base, Arc::clone(&clock), workspace).expect("files");
    let book = Arc::new(ListedBook::default());
    let listed = json!([{"segment": "NSE_EQ", "name": "ITC", "isin": "INE154A01025",
        "instrument_key": "NSE_EQ|INE154A01025", "trading_symbol": "ITC", "instrument_type": "EQ",
        "tick_size": 10},
        {"segment": "NSE_EQ", "name": "TCS", "isin": "INE467B01029",
        "instrument_key": "NSE_EQ|INE467B01029", "trading_symbol": "TCS", "instrument_type": "EQ",
        "tick_size": 10}]);
    let listed = Listed::from_upstox(listed.to_string().as_bytes()).expect("a list");
    book.load(
        flinttrade_engine::market::Exchange::Nse,
        date!(2026 - 12 - 18),
        listed,
    );
    let history = History::new(&base, Arc::clone(&book), clock, workspace).expect("history");
    let download = Download {
        url: Box::leak(format!("{base}/python").into_boxed_str()),
        bytes: expected.len() as u64,
        sha256: Sha256::digest(expected).into(),
    };
    let tests = StrategyTests::new(
        Arc::new(history),
        (book, files),
        workspace,
        program,
        [download; 2],
    )
    .expect("tests");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_strategy_tests(tests);
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        silent,
        _rig: rig,
        _shutdown: shutdown,
    }
}

fn body(more: &Value) -> Value {
    let mut body = json!({
        "instrument": "NSE:INE154A01025", "from": "2026-12-16", "to": "2026-12-17",
    });
    let into = body.as_object_mut().expect("object");
    into.extend(more.as_object().expect("object").clone());
    body
}

fn rules() -> Value {
    json!(code::read(RULES).expect("the strategy"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_strategy_trades_the_stored_candles_and_is_compared() {
    let dir = signed_in_workspace();
    let id = StrategiesDb::open(&dir.path().join("strategies.db"))
        .and_then(|mut db| db.create(&code::read(RULES).expect("the strategy"), None, 1))
        .expect("saved");
    let host = host(dir.path(), PathBuf::from("none"), b"").await;
    // Bought at the opening after the first candle, sold at the one after
    // the second; the entry after the third stays open.
    let list = "Trade #,Type,Signal,Date/Time,Price INR,Contracts\n\
        1,Exit long,x,2026-12-17 09:25,100,3\n1,Entry long,x,2026-12-17 09:20,105,3\n";
    let ask = body(&json!({"id": id, "settings": {"units": 3}, "list": {"text": list}}));
    let shown = host.test(&ask).await;
    let result = &shown["result"];
    assert_eq!(shown["state"], "done", "{shown}");
    assert_eq!(
        result["trades"],
        json!([
            {"side": "buy", "units": "3", "exit_reason": "close",
             "entry_time": "2026-12-17T09:20:00+05:30", "entry_price": "105",
             "exit_time": "2026-12-17T09:25:00+05:30", "exit_price": "100"},
        ])
    );
    // Four candles of five minutes; the fifth is not finished.
    assert_eq!(
        (&result["candles"], &result["candle"]),
        (&json!(4), &json!("5m"))
    );
    assert_eq!(result["comparison"]["label"], "matches", "{result}");
    assert_eq!(result["refused"], json!({}));
    let (_, all) = host.ask("GET", "", &json!({})).await;
    assert_eq!(all["data"]["tests"], json!([{"id": 1, "state": "done"}]));
}

/// A price corrected later was not the one a trader saw.
/// The stand-in gives every instrument the same prices, so a rule that
/// compares the two holds on no candle, and one that asks for the same does.
#[tokio::test(flavor = "multi_thread")]
async fn a_strategy_reads_another_instruments_prices() {
    let workspace = signed_in_workspace();
    let host = host(workspace.path(), PathBuf::from("none"), b"").await;
    let asks = |of: &str, rule: &str| {
        let text = format!(
            "strategy(\"Two\", candle=\"5m\", holding=\"overnight\")\n\nit = other(\"{of}\", \"5m\", close)\n\ndef on_candle():\n    if {rule}:\n        buy(units=1)\n"
        );
        body(&json!({"strategy": code::read(&text).expect("the strategy")}))
    };
    let same = host
        .test(&asks("NSE:TCS", "it == close and close > open"))
        .await;
    assert_eq!(same["state"], "done", "{same}");
    assert_eq!(same["result"]["open_units"], "1", "{same}");
    let none = host.test(&asks("NSE:TCS", "it != close")).await;
    assert_eq!(none["state"], "done", "{none}");
    assert_eq!(none["result"]["open_units"], "0", "{none}");
    let unknown = host.test(&asks("NSE:NOBODY", "it == close")).await;
    assert_eq!(unknown["error"], "no_other_prices", "{unknown}");
    assert_eq!(
        unknown["message"], "It reads the prices of NSE:NOBODY.",
        "{unknown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_corrected_candle_is_used_as_first_known() {
    let dir = signed_in_workspace();
    let day = date!(2026 - 12 - 17);
    let row = |minute: u8, close: i64| Downloaded {
        open_at: IstDateTime::new(day, Time::from_hms(9, minute, 0).expect("time")),
        end_at: IstDateTime::new(day, Time::from_hms(9, minute + 1, 0).expect("time")),
        bar: Bar {
            open: 100.into(),
            high: 109.into(),
            low: 100.into(),
            close: close.into(),
            volume: None,
            oi: None,
        },
    };
    let mut store = Candles::open(dir.path()).expect("store");
    for (hour, close) in [(8, 105), (9, 100)] {
        let rows: Vec<_> = (15..26).map(|m| row(m, close)).collect();
        let at = IstDateTime::new(
            date!(2026 - 12 - 18),
            Time::from_hms(hour, 0, 0).expect("time"),
        );
        let series = Series {
            contract: "NSE_INDEX:Nifty 50",
            interval: BarInterval::from_code("1m").expect("a minute"),
            source: "upstox",
        };
        store.save(series, (day, day), at, &rows).expect("saved");
    }
    drop(store);
    let host = host(dir.path(), PathBuf::from("none"), b"").await;
    let ask =
        json!({"strategy": rules(), "from": "2026-12-17", "instrument": "NSE_INDEX:Nifty 50"});
    let shown = host.test(&body(&ask)).await;
    let result = &shown["result"];
    assert_eq!(result["open_units"], "1", "a rising candle: {shown}");
    assert_eq!(
        result["prices"],
        json!({"as_of": "2026-12-18T10:30:00+05:30", "rescaled": 0, "corrected": 11, "stretched": 0,
            "breaks": {"found": [], "not_checked": []}})
    );
}

/// A platform's script rarely says the price step of what it ran on. The
/// day's list does.
#[tokio::test(flavor = "multi_thread")]
async fn a_stop_fills_on_the_price_step_of_the_share() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), PathBuf::from("none"), b"").await;
    let rules = RULES.replace("buy(units=units)", "buy(units=units, stop=3.37)");
    let rules = json!(code::read(&rules).expect("the strategy"));
    let result = host.test(&body(&json!({"strategy": rules}))).await["result"].clone();
    // 3.37 below 105 is 101.63, in steps of 0.10.
    assert_eq!(result["trades"][0]["exit_price"], "101.6", "{result}");
    assert_eq!(result["trades"][0]["exit_reason"], "stop");
}

/// From August to December 2026 the last quarter of an hour before the closing
/// auction had candles in which nothing was traded.
#[tokio::test(flavor = "multi_thread")]
async fn a_fill_when_nothing_was_traded_is_named() {
    let day = date!(2026 - 12 - 16);
    // Up and down in turn, as [`minutes`], the second five of them empty.
    let row = |n: u8, volume: u8| {
        let (open, close) = if n / 5 % 2 == 0 {
            (100, 101)
        } else {
            (101, 100)
        };
        Downloaded {
            open_at: IstDateTime::new(day, Time::from_hms(9, 15 + n, 0).expect("time")),
            end_at: IstDateTime::new(day, Time::from_hms(9, 16 + n, 0).expect("time")),
            bar: Bar {
                open: open.into(),
                high: 101.into(),
                low: 100.into(),
                close: close.into(),
                volume: Some(volume.into()),
                oi: None,
            },
        }
    };
    let test = async |contract: &str| {
        let dir = signed_in_workspace();
        let rows: Vec<_> = (0..20)
            .map(|n| row(n, if n / 5 == 1 { 0 } else { 10 }))
            .collect();
        let at = IstDateTime::new(
            date!(2026 - 12 - 18),
            Time::from_hms(8, 0, 0).expect("time"),
        );
        let series = Series {
            contract,
            interval: BarInterval::from_code("1m").expect("a minute"),
            source: "upstox",
        };
        Candles::open(dir.path())
            .expect("store")
            .save(series, (day, day), at, &rows)
            .expect("saved");
        let host = host(dir.path(), PathBuf::from("none"), b"").await;
        let ask = json!({"strategy": rules(), "instrument": contract, "from": "2026-12-16",
            "to": "2026-12-16"});
        host.test(&body(&ask)).await["result"].clone()
    };
    // Bought at 09:20, when nothing was traded, and sold at 09:25.
    let result = test("NSE:INE154A01025").await;
    assert_eq!(result["prices"]["without_trading"], 1, "{result}");
    assert_eq!(result["trades"][0]["without_trading"], true, "{result}");
    // An index is never traded itself.
    let result = test("NSE_INDEX:Nifty 50").await;
    assert_eq!(result["prices"]["without_trading"], Value::Null, "{result}");
    assert_eq!(result["trades"][0]["without_trading"], Value::Null);
}

/// A share held into its demerger shows a loss no holder had, so the day is
/// named. A far opening whose file can't be had is named as not looked up,
/// and one with nothing held into it is not mentioned.
#[tokio::test(flavor = "multi_thread")]
async fn a_fall_that_is_no_loss_is_named() {
    let dir = signed_in_workspace();
    let days = [
        (date!(2026 - 12 - 08), 100, 101),
        (date!(2026 - 12 - 09), 120, 121),
        (date!(2026 - 12 - 10), 121, 122),
        (date!(2026 - 12 - 11), 90, 91),
        (date!(2026 - 12 - 14), 70, 71),
    ];
    let rows: Vec<_> = days
        .iter()
        .map(|&(day, open, close)| Downloaded {
            open_at: IstDateTime::new(day, Time::MIDNIGHT),
            end_at: IstDateTime::new(day.next_day().expect("day"), Time::MIDNIGHT),
            bar: Bar {
                open: open.into(),
                high: close.into(),
                low: open.into(),
                close: close.into(),
                volume: None,
                oi: None,
            },
        })
        .collect();
    let at = IstDateTime::new(
        date!(2026 - 12 - 18),
        Time::from_hms(8, 0, 0).expect("time"),
    );
    let series = Series {
        contract: "NSE:INE154A01025",
        interval: BarInterval::DAY,
        source: "upstox",
    };
    let covered = (date!(2026 - 12 - 01), date!(2026 - 12 - 17));
    Candles::open(dir.path())
        .and_then(|mut store| store.save(series, covered, at, &rows))
        .expect("saved");
    let told = Event {
        symbol: "ITC".to_owned(),
        kind: EventKind::Action,
        day: Some(date!(2026 - 12 - 11)),
        record_day: None,
        moved_from: None,
        purpose: "DEMERGER".to_owned(),
    };
    Events::open(dir.path())
        .and_then(|mut events| events.save(date!(2026 - 12 - 11), at, &[told]))
        .expect("saved");

    let host = host(dir.path(), PathBuf::from("none"), b"").await;
    let buys = r#"strategy("Hold", candle="1d", holding="overnight")

def on_candle():
    if close > open and position == 0:
        buy(units=1)
"#;
    let ask = json!({"strategy": code::read(buys).expect("the strategy"), "from": "2026-12-08"});
    let shown = host.test(&body(&ask)).await;
    assert_eq!(
        shown["result"]["prices"]["breaks"],
        json!({"found": [{"day": "2026-12-11", "causes": ["DEMERGER"]}], "not_checked": ["2026-12-14"]}),
        "{shown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn one_test_runs_at_a_time_and_can_be_stopped() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), PathBuf::from("none"), b"").await;
    let ask = body(&json!({"strategy": rules(), "from": "2026-10-01"}));
    host.silent.store(true, Ordering::Relaxed);
    let (status, answer) = host.ask("POST", "", &ask).await;
    assert_eq!((status, &answer["data"]["state"]), (202, &json!("prices")));
    let (status, answer) = host.ask("POST", "", &ask).await;
    assert_eq!((status, &answer["error"]), (409, &json!("test_running")));
    assert_eq!(host.ask("DELETE", "/1", &json!({})).await.0, 200);
    host.silent.store(false, Ordering::Relaxed);
    let shown = host.until("/1", &["done", "failed", "stopped"]).await;
    assert_eq!(shown, json!({"id": 1, "state": "stopped"}));
    assert_eq!(host.test(&ask).await["state"], "done");
}

#[tokio::test(flavor = "multi_thread")]
async fn says_what_is_wrong_before_anything_runs() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), PathBuf::from("none"), b"").await;
    let script = json!({"text": "x = 1", "symbol": "ITC", "exchange": "NSE", "candle": "5m"});
    for (status, code, more) in [
        (400, "test_invalid", json!({})),
        (
            400,
            "test_invalid",
            json!({"strategy": rules(), "script": script}),
        ),
        (
            400,
            "test_invalid",
            json!({"strategy": rules(), "lot_size": "0"}),
        ),
        (400, "test_invalid", json!({"strategy": rules(), "lots": 1})),
        (400, "strategy_mistakes", json!({"strategy": {}})),
        (
            400,
            "bad_setting",
            json!({"strategy": rules(), "settings": {"units": 0}}),
        ),
        (
            400,
            "bad_setting",
            json!({"strategy": rules(), "settings": {"none": 1}}),
        ),
        (
            400,
            "bad_days",
            json!({"strategy": rules(), "to": "2026-12-19"}),
        ),
        (
            400,
            "bad_days",
            json!({"strategy": rules(), "from": "2021-12-01"}),
        ),
        (
            400,
            "bad_list",
            json!({"strategy": rules(), "list": {"text": "nothing"}}),
        ),
        (
            400,
            "lot_size_needed",
            json!({"strategy": rules(), "instrument": "NFO:1"}),
        ),
        (404, "strategy_not_found", json!({"id": 7})),
        (409, "python_not_installed", json!({"script": script})),
    ] {
        let (got, answer) = host.ask("POST", "", &body(&more)).await;
        assert_eq!(
            (got, &answer["error"]),
            (status, &json!(code)),
            "{more} {answer}"
        );
    }
    let nothing = body(&json!({"strategy": rules(), "to": "2026-12-16"}));
    assert_eq!(host.test(&nothing).await["error"], "no_history");
    assert_eq!(host.ask("GET", "/9", &json!({})).await.0, 404);
    assert_eq!(host.ask("PUT", "/1", &json!({})).await.0, 405);
    let path = "/api/v1/strategy-tests";
    assert_eq!(send(host.addr, "GET", path, &[], &json!({})).await.0, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_download_that_is_another_file_is_not_kept() {
    let dir = signed_in_workspace();
    let mut other = wheel();
    other[40] ^= 1;
    let host = host(dir.path(), PathBuf::from("none"), &other).await;
    assert_eq!(host.ask("POST", "/python", &json!({})).await.0, 202);
    let shown = host.until("/python", &["absent", "installed"]).await;
    assert_eq!(
        (&shown["state"], &shown["error"]),
        (&json!("absent"), &json!("python_different"))
    );
    assert!(!dir.path().join("python-box").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn ready_strategies_come_with_their_results() {
    let dir = signed_in_workspace();
    let host = host(dir.path(), PathBuf::from("none"), &wheel()).await;
    let (status, answer) = host.ask("GET", "/ready", &json!({})).await;
    assert_eq!(status, 200, "{answer}");
    let all = answer["data"]["strategies"].as_array().expect("strategies");
    assert!(all.len() > 50);
    for one in all {
        let text = one["text"].as_str().expect("text");
        let file = flinttrade_strategy::code::read(text).expect("it can be saved");
        assert_eq!(one["name"], file.name.as_str());
        assert!(one["result"]["net"].is_i64(), "{one}");
        let failed = one["result"]["failed"].as_array().expect("failed");
        assert_eq!(one["result"]["passed"], failed.is_empty());
    }
    assert_eq!(answer["data"]["tested_on"]["from"], "2023-01-11");
}

/// A small program stands in for the one that runs scripts. It keeps what it
/// is told, and says that one share was bought and sold.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_script_is_tested_in_its_own_program_once_python_is_there() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = signed_in_workspace();
    let bin = tempfile::tempdir().expect("dir");
    let told = bin.path().join("told");
    let fill = |time: &str, side: &str, price: &str, reason: &str| {
        json!({"number": 1, "state": {"filled": {
            "time": time, "side": side, "price": price, "units": "1", "reason": reason,
            "entry": 1, "slippage": "0", "charges": "0"}}})
    };
    let order = |number: u64, symbol: &str| {
        json!({"number": number, "symbol": symbol, "exchange": "NSE", "product": "MIS",
            "time": "2026-12-17T09:20:00+05:30", "side": "buy", "kind": "market", "units": "1",
            "price": "0", "trigger": "0", "status": "open"})
    };
    let answer = json!({"Ok": {
    "how": "finished", "orders": [order(1, "ITC")], "notes": ["a note"], "said": "hello", "errors": "",
    "needed": null, "updates": [
        fill("2026-12-17T09:20:00+05:30", "buy", "105", "entry"),
        fill("2026-12-17T09:25:00+05:30", "sell", "100", "close"),
    ]}});
    let program = bin.path().join("program");
    let text = format!(
        "#!/bin/sh\n/bin/cat > '{}'\n/bin/cat <<'E'\n{answer}\nE\n",
        told.display()
    );
    std::fs::write(&program, text).expect("program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");

    let host = host(dir.path(), program, &wheel()).await;
    let (_, before) = host.ask("GET", "/python", &json!({})).await;
    assert_eq!(
        before["data"],
        json!({"state": "absent", "bytes": wheel().len() * 2})
    );
    assert_eq!(host.ask("POST", "/python", &json!({})).await.0, 202);
    host.until("/python", &["installed"]).await;

    let script =
        json!({"text": "print('hello')", "symbol": "ITC", "exchange": "NSE", "candle": "5m"});
    let shown = host
        .test(&body(&json!({"script": script, "from": "2026-12-17"})))
        .await;
    let result = &shown["result"];
    assert_eq!(shown["state"], "done", "{shown}");
    assert_eq!(
        (&result["ended"], &result["printed"]),
        (&json!("finished"), &json!("hello"))
    );
    assert_eq!(result["trades"][0]["exit_price"], "100");
    let told: Value = serde_json::from_slice(&std::fs::read(told).expect("told")).expect("a job");
    assert_eq!(
        (&told["symbol"], &told["minutes"], &told["from"]),
        (&json!("ITC"), &json!(5), &json!(0))
    );
    assert_eq!(told["candles"].as_array().map(Vec::len), Some(4));

    assert_eq!(host.ask("DELETE", "/python", &json!({})).await.0, 200);
    assert!(!dir.path().join("python-box").exists());
}

/// The stand-in asks for another symbol until it is given it.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_script_gets_the_prices_of_every_symbol_it_asks_for() {
    use std::os::unix::fs::PermissionsExt as _;

    let dir = signed_in_workspace();
    let bin = tempfile::tempdir().expect("dir");
    let asks = |symbol: &str| {
        json!({"Ok": {
            "how": {"not_possible": format!("no {symbol}")}, "orders": [], "updates": [],
            "needed": [symbol, "NSE"], "notes": [], "said": "", "errors": ""}})
    };
    let order = |number: u64, symbol: &str| {
        json!({"number": number, "symbol": symbol, "exchange": "NSE", "product": "MIS",
            "time": "2026-12-17T09:20:00+05:30", "side": "buy", "kind": "market", "units": "1",
            "price": "0", "trigger": "0", "status": "open"})
    };
    let fill = |number: u64, entry: u64, minute: u64, reason: &str| {
        json!({"number": number, "state": {"filled": {
            "time": format!("2026-12-17T09:{minute}:00+05:30"), "price": "100", "units": "1",
            "side": if reason == "entry" { "buy" } else { "sell" }, "reason": reason,
            "entry": entry, "slippage": "0", "charges": "0"}}})
    };
    let trades = json!({"Ok": {
        "how": "finished", "needed": null, "notes": [], "said": "", "errors": "",
        "orders": [order(1, "ITC"), order(2, "TCS"), order(3, "TCS"), order(4, "ITC")],
        "updates": [fill(1, 1, 20, "entry"), fill(2, 2, 20, "entry"), fill(3, 2, 25, "close"),
            fill(4, 1, 30, "close")]}});
    let program = bin.path().join("program");
    let text = |last: &Value| {
        format!(
            "#!/bin/sh\nif /bin/grep -q '\"symbol\":\"TCS\"'; then /bin/cat <<'E'\n{last}\nE\nelse /bin/cat <<'E'\n{}\nE\nfi\n",
            asks("TCS")
        )
    };
    std::fs::write(&program, text(&trades)).expect("program");
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");

    let host = host(dir.path(), program.clone(), &wheel()).await;
    host.ask("POST", "/python", &json!({})).await;
    host.until("/python", &["installed"]).await;
    let script = json!({"text": "x", "symbol": "ITC", "exchange": "NSE", "candle": "5m"});
    let ask = body(&json!({"script": script, "from": "2026-12-17"}));
    let result = host.test(&ask).await["result"].clone();
    assert_eq!(result["ended"], "finished", "{result}");
    let symbols: Vec<_> = result["trades"]
        .as_array()
        .expect("trades")
        .iter()
        .map(|trade| trade["symbol"].as_str().expect("a symbol"))
        .collect();
    assert_eq!(symbols, ["TCS", "ITC"], "as they were closed");
    assert_eq!(result["open_units"], "0");

    // One that is on no list ends the test with the script's own reason.
    std::fs::write(&program, text(&asks("NOSUCH"))).expect("program");
    let result = host.test(&ask).await["result"].clone();
    assert_eq!(result["ended"], json!({"not_possible": "no NOSUCH"}));
}
