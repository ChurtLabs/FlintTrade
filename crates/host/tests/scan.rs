//! The live scanner through the running host: local servers stand in for
//! Upstox and NSE's archive.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::Listed;
use flinttrade_host::link::{AccessToken, AccountRef, FeedCredential};
use flinttrade_host::listed::ListedBook;
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::scan::ScanRoutes;
use flinttrade_host::{Host, bind_loopback};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::Date;
use time::macros::{date, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const TODAY: Date = date!(2026 - 12 - 30);

/// Both servers: Upstox's quotes by key, NSE's files by name, and what was
/// asked for.
#[derive(Default)]
struct Outside {
    quotes: Mutex<BTreeMap<String, Value>>,
    /// The status Upstox answers with, when not 200.
    fails: Mutex<Option<u16>>,
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    asked: Mutex<Vec<String>>,
}

impl Outside {
    fn answer(&self, path: &str) -> (u16, Vec<u8>) {
        let Some(keys) = path.strip_prefix("/v3/market-quote/quotes?instrument_key=") else {
            let name = path.rsplit('/').next().expect("name");
            let found = self.files.lock().expect("files").get(name).cloned();
            return found.map_or((404, Vec::new()), |file| (200, file));
        };
        if let Some(status) = *self.fails.lock().expect("fails") {
            return (status, Vec::new());
        }
        let quotes = self.quotes.lock().expect("quotes");
        let mut data = serde_json::Map::new();
        for key in keys.split(',') {
            let key = key.replace("%7C", "|");
            if let Some(quote) = quotes.get(&key) {
                data.insert(format!("NSE_EQ:{key}"), quote.clone());
            }
        }
        let answer = json!({"status": "success", "data": data});
        (200, answer.to_string().into_bytes())
    }

    /// The paths asked for that hold `part`, since the last look.
    fn asked(&self, part: &str) -> Vec<String> {
        let asked = std::mem::take(&mut *self.asked.lock().expect("asked"));
        asked
            .into_iter()
            .filter(|path| path.contains(part))
            .collect()
    }
}

async fn serve(outside: Arc<Outside>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = Vec::new();
            while !ask.ends_with(b"\r\n\r\n") {
                if stream.read_buf(&mut ask).await.unwrap_or(0) == 0 {
                    break;
                }
            }
            let ask = String::from_utf8_lossy(&ask).into_owned();
            let path = ask.split(' ').nth(1).unwrap_or_default();
            if path.starts_with("/v3/") {
                assert!(ask.contains(&format!("Bearer {TOKEN}")));
            } else {
                assert!(!ask.contains(TOKEN), "NSE is never sent the token");
            }
            let (status, body) = outside.answer(path);
            outside.asked.lock().expect("asked").push(path.to_owned());
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        }
    });
    addr
}

struct Running {
    addr: SocketAddr,
    outside: Arc<Outside>,
    rig: Rig,
    _dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

fn isin(number: usize) -> String {
    format!("INE{number:04}01010")
}

impl Running {
    async fn get(&self, query: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/prices/scan?{query}");
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, "GET", &path, &headers, &json!({})).await
    }

    /// The codes in a list, each with its figure.
    async fn list(&self, query: &str) -> Vec<(String, String)> {
        let (status, answer) = self.get(query).await;
        assert_eq!(status, 200, "{answer}");
        let rows = answer["data"]["rows"].as_array().expect("rows");
        let text = |row: &Value, name: &str| row[name].as_str().expect("text").to_owned();
        rows.iter()
            .map(|row| (text(row, "symbol"), text(row, "figure")))
            .collect()
    }

    async fn sign_in(&self) {
        let account = AccountRef::parse("upstox/main").expect("account");
        let credential = FeedCredential {
            token: AccessToken::new(TOKEN),
            user: String::new(),
            expires_at: 4_102_444_800,
        };
        *self.rig.link.kept.lock().expect("kept") = Some(vec![(account, credential)]);
        self.rig.service.open_kept().await;
    }

    /// Sets a share's price: its last and previous close, and changes to the
    /// rest of the quote.
    fn price(&self, number: usize, last: f64, close: f64, rest: &Value) {
        let key = format!("NSE_EQ|{}", isin(number));
        let mut quote = json!({
            "instrument_token": key, "last_price": last, "prev_close_price": close,
            "ohlc": {"open": close, "high": last.max(close), "low": last.min(close)},
            "volume": 1000, "last_trade_time": millis(TODAY),
            "lower_circuit_limit": 1.0, "upper_circuit_limit": 100_000.0,
        });
        for (name, value) in rest.as_object().expect("object") {
            quote[name] = value.clone();
        }
        let mut quotes = self.outside.quotes.lock().expect("quotes");
        quotes.insert(key, quote);
    }

    fn file(&self, name: &str, body: impl Into<Vec<u8>>) {
        let mut files = self.outside.files.lock().expect("files");
        files.insert(name.to_owned(), body.into());
    }

    fn later(&self, seconds: i64) {
        let mut clock = self.rig.clock.0.lock().expect("clock");
        let at = clock.as_offset() + time::Duration::seconds(seconds);
        *clock = IstDateTime::new(at.date(), at.time());
    }
}

fn millis(day: Date) -> String {
    IstDateTime::new(day, time!(10:29))
        .unix_millis()
        .to_string()
}

/// The host at 10:30 on Wednesday 30 December 2026, with shares S0, S1 and so
/// on. S0 has a future.
async fn host(shares: usize) -> Running {
    let dir = signed_in_workspace();
    let rig = rig();
    rig.clock.set(IstDateTime::new(TODAY, time!(10:30)));
    let outside = Arc::new(Outside::default());
    let base = format!("http://{}", serve(Arc::clone(&outside)).await);
    let mut file: Vec<Value> = (0..shares)
        .map(|n| {
            json!({"segment": "NSE_EQ", "isin": isin(n), "name": format!("Share {n}"),
                "trading_symbol": format!("S{n}"), "instrument_key": format!("NSE_EQ|{}", isin(n))})
        })
        .collect();
    file.push(json!({
        "segment": "NSE_FO", "instrument_type": "FUT", "instrument_key": "NSE_FO|1",
        "underlying_symbol": "S0", "underlying_key": format!("NSE_EQ|{}", isin(0)),
        "expiry": 1_800_000_000_000_i64, "lot_size": 10, "tick_size": 5, "trading_symbol": "S0 FUT",
    }));
    let book = Arc::new(ListedBook::default());
    let listed = Listed::from_upstox(json!(file).to_string().as_bytes()).expect("file");
    assert_eq!(listed.shares().count(), shares);
    book.load(Exchange::Nse, TODAY, listed);
    let clock = Arc::clone(&rig.clock) as Arc<dyn Clock>;
    let daily = DailyRoutes::new(&base, &base, Arc::clone(&clock), dir.path()).expect("daily");
    let routes = ScanRoutes::new(
        (&base, &base),
        (book, Arc::clone(&rig.service), daily),
        clock,
        dir.path(),
    )
    .expect("scan");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_scan(routes);
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        outside,
        rig,
        _dir: dir,
        _shutdown: shutdown,
    }
}

fn pairs(rows: &[(&str, &str)]) -> Vec<(String, String)> {
    let own = |(symbol, figure): &(&str, &str)| ((*symbol).to_owned(), (*figure).to_owned());
    rows.iter().map(own).collect()
}

/// NSE's zip of 29 December: `symbol` splits on `day`.
fn split(symbol: &str, day: &str) -> Vec<u8> {
    let actions = format!(
        "SERIES,SYMBOL,SECURITY,RECORD_DT,BC_STRT_DT,BC_END_DT,EX_DT,ND_STRT_DT,ND_END_DT,PURPOSE\n\
         EQ,{symbol},Share,{day},,,{day},,,FVSPLT FRM RS 10 TO RS 2\n\
         EQ,S1,Share,{day},,,{day},,,INT DIV - RS 1 PER SH\n"
    );
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let meetings = "COMPANY NAME    SYMBOL     : BM DATE    : BM PURPOSE\n";
    for (name, text) in [
        ("bc29122026.csv", actions.as_str()),
        ("bm29122026.txt", meetings),
        ("an29122026.txt", ""),
    ] {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(name, options).expect("start");
        zip.write_all(text.as_bytes()).expect("write");
    }
    zip.finish().expect("finish").into_inner()
}

#[tokio::test(flavor = "multi_thread")]
async fn ranks_the_shares_and_says_which_could_not_be() {
    let host = host(7).await;
    host.sign_in().await;
    host.file("PR291226.zip", split("S4", "2026-12-30"));
    host.price(0, 97.0, 100.0, &json!({}));
    host.price(1, 76.589_996_337_890_62, 75.0, &json!({}));
    host.price(
        2,
        104.0,
        100.0,
        &json!({"ohlc": {"open": 101, "high": 105, "low": 99}}),
    );
    // Last traded yesterday, never, splitting today, and with a close from
    // before a split nobody told of.
    host.price(
        3,
        150.0,
        100.0,
        &json!({"last_trade_time": millis(date!(2026 - 12 - 29))}),
    );
    host.price(4, 20.0, 100.0, &json!({}));
    let limits = json!({"lower_circuit_limit": 18, "upper_circuit_limit": 22});
    host.price(5, 20.0, 100.0, &limits);
    host.price(6, 0.0, 0.0, &json!({"last_trade_time": "0"}));

    let (status, answer) = host.get("list=gainers").await;
    assert_eq!(status, 200, "{answer}");
    let data = &answer["data"];
    assert_eq!(data["day"], "2026-12-30");
    assert_eq!(data["shares"], 7);
    assert_eq!(data["missing"], json!([]));
    assert_eq!(
        data["left_out"],
        json!({"untraded": 2, "unknown": 2, "filtered": 0})
    );
    assert_eq!(
        data["rows"][0],
        json!({
            "exchange": "NSE", "symbol": "S2", "company": "Share 2",
            "instrument": data["rows"][0]["instrument"], "figure": "4", "last": "104",
            "change_percent": "4", "previous_close": "100", "open": "101", "high": "105",
            "low": "99", "volume": 1000, "lower_limit": "1", "upper_limit": "100000",
        })
    );
    assert_eq!(data["rows"][1]["last"], "76.59");
    assert_eq!(
        host.list("list=gainers").await,
        pairs(&[("S2", "4"), ("S1", "2.12")])
    );
    assert_eq!(host.list("list=losers").await, pairs(&[("S0", "-3")]));
    assert_eq!(host.list("list=gap_up").await, pairs(&[("S2", "1")]));
    assert_eq!(
        host.list("list=near_day_high").await[0],
        pairs(&[("S1", "0")])[0]
    );
    // Only shares with futures and options, by price and by count.
    assert_eq!(host.list("list=gainers&among=derivatives").await, []);
    assert_eq!(
        host.list("list=losers&among=derivatives").await,
        pairs(&[("S0", "-3")])
    );
    assert_eq!(
        host.list("list=gainers&highest_price=100").await,
        pairs(&[("S1", "2.12")])
    );
    assert_eq!(
        host.list("list=gainers&least_turnover=100000").await,
        pairs(&[("S2", "4")])
    );
    assert_eq!(
        host.list("list=gainers&rows=1").await,
        pairs(&[("S2", "4")])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn prices_are_shared_for_a_while_and_asked_for_in_parts() {
    let host = host(501).await;
    host.sign_in().await;
    host.price(0, 101.0, 100.0, &json!({}));
    host.price(500, 102.0, 100.0, &json!({}));
    // A trade dated tomorrow does not make today's old.
    host.price(
        1,
        500.0,
        100.0,
        &json!({"last_trade_time": millis(date!(2026 - 12 - 31))}),
    );
    let both = pairs(&[("S500", "2"), ("S0", "1")]);
    assert_eq!(host.list("list=gainers").await, both);
    let (_, answer) = host.get("list=gainers").await;
    assert_eq!(answer["data"]["missing"], json!(["corporate_actions"]));
    let asked = host.outside.asked("/v3/");
    let sizes: Vec<_> = asked.iter().map(|path| path.split(',').count()).collect();
    assert_eq!(sizes, [500, 1]);

    host.price(0, 103.0, 100.0, &json!({}));
    host.later(14);
    let (one, two) = tokio::join!(host.list("list=gainers"), host.list("list=turnover"));
    assert_eq!((one, two.len()), (both, 2));
    assert!(host.outside.asked("/v3/").is_empty());
    host.later(1);
    assert_eq!(host.list("list=gainers").await[0].0, "S0");
    assert_eq!(host.outside.asked("/v3/").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_there_is_no_list() {
    let host = host(1).await;
    let gainers = "list=gainers";
    let (status, answer) = host.get(gainers).await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("scan_sign_in_needed"))
    );
    assert!(host.outside.asked("/v3/").is_empty());
    host.sign_in().await;
    for (fails, status, error) in [
        (429, 429, "scan_busy"),
        (401, 409, "scan_sign_in_needed"),
        (500, 502, "scan_unavailable"),
        (400, 502, "scan_unavailable"),
    ] {
        *host.outside.fails.lock().expect("fails") = Some(fails);
        let (found, answer) = host.get(gainers).await;
        assert_eq!((found, &answer["error"]), (status, &json!(error)));
    }
    *host.outside.fails.lock().expect("fails") = None;
    // An answer without a single price is no quiet market.
    let (status, answer) = host.get(gainers).await;
    assert_eq!(
        (status, &answer["error"]),
        (502, &json!("scan_unavailable"))
    );
    for bad in [
        "",
        "list=best",
        "list=gainers&among=some",
        "list=gainers&rows=0",
        "list=gainers&rows=201",
        "list=gainers&lowest_price=-1",
        "list=gainers&least_turnover=x",
        "list=gainers&other=1",
    ] {
        let (status, answer) = host.get(bad).await;
        assert_eq!(
            (status, &answer["error"]),
            (400, &json!("scan_invalid")),
            "{bad}"
        );
    }
    let path = "/api/v1/prices/scan?list=gainers";
    let (status, _) = send(host.addr, "GET", path, &[], &json!({})).await;
    assert_eq!(status, 401);
}

fn year(day: &str, rows: &[(&str, &str, &str)]) -> String {
    let mut text = format!(
        "\"Disclaimer\"\n\"Effective for {day}\"\n\"SYMBOL\",\"SERIES\",\"Adjusted_52_Week_High\",\
         \"52_Week_High_Date\",\"Adjusted_52_Week_Low\",\"52_Week_Low_DT\"\n"
    );
    for (symbol, high, low) in rows {
        text += &format!(
            "\"{symbol}\",\"EQ\",\"  {high}\",\"01-JUL-2026\",\"  {low}\",\"01-JAN-2026\"\n"
        );
    }
    text
}

#[tokio::test(flavor = "multi_thread")]
async fn a_years_high_and_low_come_from_nses_file_and_today() {
    let host = host(5).await;
    host.sign_in().await;
    host.file("PR291226.zip", split("S3", "2026-12-30"));
    host.price(0, 99.0, 98.0, &json!({}));
    host.price(
        1,
        118.0,
        110.0,
        &json!({"ohlc": {"open": 110, "high": 120, "low": 110}}),
    );
    host.price(2, 135.0, 134.0, &json!({}));
    host.price(3, 100.0, 100.0, &json!({}));
    host.price(4, 100.0, 100.0, &json!({}));
    let (_, answer) = host.get("list=near_year_high").await;
    assert_eq!(answer["data"]["missing"], json!(["year_range"]));
    assert_eq!(answer["data"]["left_out"]["unknown"], 5);
    let asked = host.outside.asked("52_wk");
    assert_eq!(asked.len(), 7);
    assert_eq!(asked[0], "/content/CM_52_wk_High_low_30122026.csv");

    // S2's is wrong, S3 splits today and S4 has none.
    let rows = [
        ("S0", "100", "50"),
        ("S1", "119", "90"),
        ("S2", "1356.50", "900"),
        ("S3", "110", "90"),
    ];
    host.file("CM_52_wk_High_low_29122026.csv", year("29-Dec-2026", &rows));
    host.get("list=near_year_high").await;
    assert!(
        host.outside.asked("52_wk").is_empty(),
        "looked for once an hour"
    );
    host.later(3600);
    let near = pairs(&[("S0", "1"), ("S1", "1.67")]);
    assert_eq!(host.list("list=near_year_high").await, near);
    let (_, answer) = host.get("list=near_year_low").await;
    let data = &answer["data"];
    assert_eq!(data["year_range_for"], "2026-12-29");
    assert_eq!(data["left_out"]["unknown"], 3);
    assert_eq!(data["rows"][0]["symbol"], "S1");
    assert_eq!(data["rows"][0]["year_high"], "120");
    assert_eq!(data["rows"][0]["year_low"], "90");

    // Today's file, once there, is used from then on.
    host.file(
        "CM_52_wk_High_low_30122026.csv",
        year("30-Dec-2026", &[("S0", "99", "50")]),
    );
    host.later(3600);
    assert_eq!(
        host.list("list=near_year_high").await,
        pairs(&[("S0", "0")])
    );
    host.outside.asked("");
    host.later(3600);
    host.list("list=near_year_high").await;
    assert!(host.outside.asked("52_wk").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn unusual_volume_is_against_the_last_month_once_its_files_are_in() {
    let host = host(4).await;
    host.sign_in().await;
    // S1 split a week ago; S2 traded on too few days.
    host.file("PR291226.zip", split("S1", "2026-12-23"));
    for day in 1..=29 {
        let mut text = "SYMBOL, SERIES, DATE1, PREV_CLOSE, OPEN_PRICE, HIGH_PRICE, LOW_PRICE, \
            LAST_PRICE, CLOSE_PRICE, AVG_PRICE, TTL_TRD_QNTY, TURNOVER_LACS, NO_OF_TRADES, DELIV_QTY, DELIV_PER\n"
            .to_owned();
        for symbol in ["S0", "S1", "S2"].iter().take(if day < 6 { 3 } else { 2 }) {
            text +=
                &format!("{symbol}, EQ, {day:02}-Dec-2026, 1, 1, 1, 1, 1, 1, 1, 400, 1, 1, 1, 1\n");
        }
        host.file(&format!("sec_bhavdata_full_{day:02}122026.csv"), text);
    }
    for share in 0..4 {
        host.price(share, 10.0, 10.0, &json!({}));
    }
    let ask = "list=unusual_volume";
    let (status, answer) = host.get(ask).await;
    assert_eq!((status, &answer["error"]), (503, &json!("scan_preparing")));
    // The other lists do not wait for it.
    assert_eq!(host.list("list=turnover").await.len(), 4);
    for _ in 0..400 {
        let (status, answer) = host.get(ask).await;
        if status == 200 {
            let data = &answer["data"];
            assert_eq!(data["missing"], json!([]));
            assert_eq!(data["left_out"]["unknown"], 3);
            assert_eq!(data["rows"].as_array().expect("rows").len(), 1);
            assert_eq!(data["rows"][0]["symbol"], "S0");
            assert_eq!(data["rows"][0]["figure"], "2.5");
            assert_eq!(data["rows"][0]["usual_volume"], "400");
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never ready");
}
