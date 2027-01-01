//! How the market stands, the funds and the news, through the running host:
//! local servers stand in for Upstox and NSE's archive.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::collections::BTreeMap;
use std::io::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::Listed;
use flinttrade_host::link::{AccessToken, AccountRef, FeedCredential};
use flinttrade_host::listed::ListedBook;
use flinttrade_host::market::MarketRoutes;
use flinttrade_host::nse_days::DailyRoutes;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::scan::ScanRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::fund_days::{self, Fund, FundDays};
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
    /// Upstox's other answers, by how their path starts.
    answers: Mutex<BTreeMap<&'static str, Value>>,
    asked: Mutex<Vec<String>>,
}

impl Outside {
    fn answer(&self, path: &str) -> (u16, Vec<u8>) {
        if let Some(answer) = self
            .answers
            .lock()
            .expect("answers")
            .iter()
            .find(|(start, _)| path.starts_with(*start))
        {
            return (200, answer.1.to_string().into_bytes());
        }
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
            let key = key.replace("%7C", "|").replace("%20", " ");
            if let Some(quote) = quotes.get(&key) {
                data.insert(key.replace('|', ":"), quote.clone());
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
            if path.starts_with("/v3/") || path.starts_with("/v2/") {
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
    routes: MarketRoutes,
    dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

fn isin(number: usize) -> String {
    format!("INE{number:04}01010")
}

impl Running {
    async fn get(&self, query: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/prices/{query}");
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, "GET", &path, &headers, &json!({})).await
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
    let scan = ScanRoutes::new(
        (&base, &base),
        (Arc::clone(&book), Arc::clone(&rig.service), daily.clone()),
        Arc::clone(&clock),
        dir.path(),
    )
    .expect("scan");
    let routes = MarketRoutes::new(
        &base,
        (scan, daily),
        (book, Arc::clone(&rig.service)),
        clock,
        dir.path(),
    )
    .expect("market");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_market(routes.clone());
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        outside,
        rig,
        routes,
        dir,
        _shutdown: shutdown,
    }
}

const PRICES: &str = "\
MKT,SERIES,SYMBOL,SECURITY,PREV_CL_PR,OPEN_PRICE,HIGH_PRICE,LOW_PRICE,CLOSE_PRICE,NET_TRDVAL,NET_TRDQTY,IND_SEC,CORP_IND,TRADES,HI_52_WK,LO_52_WK
Y, , ,Nifty IT,200,200,200,200,197,0,0,Y, ,0,300,100
Y, , ,India VIX,12,12,13,11,12.6,0,0,Y, ,0,20,8
N,EQ,S0,A,100,100,120,99,110,5,5,Y, ,5,120,50
N,EQ,S1,B,100,100,100,80,90,5,5,Y, ,5,130,80
N,EQ,S4,C,100,20,20,19,20,5,5,Y,Y,5,130,19
";

/// NSE's zip of 29 December, with the day's prices: S4 splits that day.
fn day_file() -> Vec<u8> {
    let actions = "SERIES,SYMBOL,SECURITY,RECORD_DT,BC_STRT_DT,BC_END_DT,EX_DT,ND_STRT_DT,ND_END_DT,PURPOSE\n\
         EQ,S4,Share,2026-12-29,,,2026-12-29,,,FVSPLT FRM RS 10 TO RS 2\n";
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let meetings = "COMPANY NAME    SYMBOL     : BM DATE    : BM PURPOSE\n";
    for (name, text) in [
        ("bc29122026.csv", actions),
        ("bm29122026.txt", meetings),
        ("an29122026.txt", ""),
        ("pd29122026.csv", PRICES),
    ] {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(name, options).expect("start");
        zip.write_all(text.as_bytes()).expect("write");
    }
    zip.finish().expect("finish").into_inner()
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_account_the_last_close_is_shown() {
    let host = host(2).await;
    host.file("PR291226.zip", day_file());
    let (status, answer) = host.get("market").await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({
            "live": false, "why_not_live": "sign_in", "day": "2026-12-29", "as_of": null,
            "breadth": {"up": 1, "down": 1, "same": 0, "year_highs": 1, "year_lows": 1, "left_out": 1},
            "indices": [
                {"name": "India VIX", "of": "vix", "last": "12.6", "change_percent": "5"},
                {"name": "Nifty IT", "of": "sector", "last": "197", "change_percent": "-1.5"},
            ],
            "missing": [],
        })
    );
    // The file is kept, and a day without one is not asked for again at once.
    host.outside.asked("");
    assert_eq!(host.get("market").await.0, 200);
    assert_eq!(host.outside.asked("PR"), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn no_file_and_no_account_is_said() {
    let host = host(2).await;
    let (status, answer) = host.get("market").await;
    assert_eq!(
        (status, &answer["error"]),
        (502, &json!("market_unavailable"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_shares_and_indices_are_counted_live() {
    let host = host(4).await;
    host.sign_in().await;
    host.file("PR291226.zip", day_file());
    host.price(0, 101.0, 100.0, &json!({}));
    host.price(1, 99.0, 100.0, &json!({}));
    host.price(2, 98.0, 100.0, &json!({}));
    // S3 never traded.
    let index = json!({"instrument_token": "NSE_INDEX|Nifty Bank", "last_price": 51_000.0,
        "prev_close_price": 50_000.0});
    {
        let mut quotes = host.outside.quotes.lock().expect("quotes");
        quotes.insert("NSE_INDEX|Nifty Bank".to_owned(), index);
    }
    let (status, answer) = host.get("market").await;
    assert_eq!(status, 200, "{answer}");
    let data = &answer["data"];
    assert_eq!(data["live"], true);
    assert_eq!(data["day"], "2026-12-30");
    assert_eq!(
        data["breadth"],
        json!({"up": 1, "down": 2, "same": 0, "year_highs": 0, "year_lows": 0, "left_out": 1})
    );
    assert_eq!(
        data["indices"],
        json!([{"name": "Nifty Bank", "of": "sector", "last": "51000", "change_percent": "2"}])
    );
    assert_eq!(data["missing"], json!(["year_range"]));
}

fn open_contracts(day: &str, foreign: (u64, u64)) -> String {
    let (long, short) = foreign;
    format!(
        "\"\"Participant wise Open Interest (no. of contracts) in Equity Derivatives as on Dec {day}, 2026\"\",,\n\
        Client Type,Future Index Long,Future Index Short,Future Stock Long,Future Stock Short,Option Index Call Long,Option Index Put Long,Option Index Call Short,Option Index Put Short,Option Stock Call Long,Option Stock Put Long,Option Stock Call Short,Option Stock Put Short,Total Long Contracts,Total Short Contracts\n\
        Client,{short},{long},1,1,1,1,1,1,1,1,1,1,0,0\n\
        DII,0,0,1,1,1,1,1,1,1,1,1,1,0,0\n\
        FII,{long},{short},1,1,1,1,1,1,1,1,1,1,0,0\n\
        Pro,0,0,1,1,1,1,1,1,1,1,1,1,0,0\n"
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_funds_are_given_by_day_with_the_open_contracts() {
    let host = host(1).await;
    host.file(
        "fao_participant_oi_29122026.csv",
        open_contracts("29", (30, 100)),
    );
    host.file(
        "fao_participant_oi_28122026.csv",
        open_contracts("28", (50, 100)),
    );
    let (status, answer) = host.get("funds").await;
    assert_eq!(status, 200, "{answer}");
    let data = &answer["data"];
    assert_eq!(data["days"], Value::Null);
    assert_eq!(data["why_no_days"], "sign_in");
    assert_eq!(
        (&data["open"]["day"], &data["open"]["before"]),
        (&json!("2026-12-29"), &json!("2026-12-28"))
    );
    assert_eq!(
        data["open"]["held"][2]["index_futures"],
        json!({"long": 30, "short": 100, "net": -70, "net_before": -50})
    );

    host.sign_in().await;
    let day = |buy: f64, sell: f64| {
        json!({"status": "success", "data": {"NSE_EQ|CASH": [
            {"time_stamp": IstDateTime::new(date!(2026 - 12 - 29), time!(0:00)).unix_millis(),
             "buy_amount": buy, "sell_amount": sell}]}})
    };
    {
        let mut answers = host.outside.answers.lock().expect("answers");
        answers.insert("/v2/market/fii?", day(100_000_000_000.0, 120_000_000_000.0));
        answers.insert("/v2/market/dii?", day(150_000_000_000.0, 110_000_000_000.0));
    }
    let (_, answer) = host.get("funds").await;
    assert_eq!(
        answer["data"]["days"],
        json!([{
            "day": "2026-12-29",
            "foreign": {"bought": "10000", "sold": "12000", "net": "-2000"},
            "indian": {"bought": "15000", "sold": "11000", "net": "4000"},
        }])
    );
    let asked = host.outside.asked("/v2/market/");
    assert_eq!(asked.len(), 2);
    assert!(asked[0].ends_with("?data_type=NSE_EQ%7CCASH&interval=1D&from=2026-11-15"));
}

impl Running {
    /// What Upstox says the funds did on `day`, in rupees.
    fn funds_did(&self, day: Date, foreign: (f64, f64), indian: (f64, f64)) {
        let mut answers = self.outside.answers.lock().expect("answers");
        for (path, (buy, sell)) in [("/v2/market/fii?", foreign), ("/v2/market/dii?", indian)] {
            let row = json!({"time_stamp": IstDateTime::new(day, time!(0:00)).unix_millis(),
                "buy_amount": buy, "sell_amount": sell});
            let answer = json!({"status": "success", "data": {"NSE_EQ|CASH": [row]}});
            answers.insert(path, answer);
        }
    }

    fn saved(&self) -> FundDays {
        FundDays::open(&self.dir.path().join(fund_days::DB_NAME)).expect("open")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_saved_days_are_given_with_no_account_and_with_the_new_ones() {
    let host = host(1).await;
    let old = fund_days::Traded {
        bought: 9000.into(),
        sold: 8000.into(),
    };
    let seen = IstDateTime::new(date!(2026 - 9 - 1), time!(19:00));
    host.saved()
        .keep(&[(date!(2026 - 9 - 1), Fund::Foreign, old)], seen)
        .expect("keep");
    let old = json!({"day": "2026-09-01",
        "foreign": {"bought": "9000", "sold": "8000", "net": "1000"}, "indian": null});
    let (_, answer) = host.get("funds").await;
    assert_eq!(answer["data"]["days"], json!([old]));
    assert_eq!(answer["data"]["why_no_days"], "sign_in");

    host.sign_in().await;
    host.funds_did(date!(2026 - 12 - 29), (1e11, 1.2e11), (1.5e11, 1.1e11));
    let (_, answer) = host.get("funds").await;
    assert_eq!(answer["data"]["why_no_days"], Value::Null);
    assert_eq!(answer["data"]["days"][0]["day"], "2026-12-29");
    assert_eq!(answer["data"]["days"][1], old);
    // And they were saved.
    let now = IstDateTime::new(TODAY, time!(10:30));
    let saved = host.saved().since(date!(2026 - 12 - 1), now).expect("read");
    assert_eq!(saved.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_evening_saves_the_day_once_with_no_screen_open() {
    let host = host(1).await;
    host.rig.clock.set(IstDateTime::new(TODAY, time!(18:30)));
    // Nobody is signed in: nothing is asked, and nothing breaks.
    host.routes.save_funds().await;
    assert_eq!(host.outside.asked("/v2/"), Vec::<String>::new());

    host.sign_in().await;
    // Upstox has only the day before yet.
    host.funds_did(date!(2026 - 12 - 29), (1e11, 1.2e11), (1.5e11, 1.1e11));
    host.routes.save_funds().await;
    assert_eq!(host.outside.asked("/v2/").len(), 2);
    host.rig.clock.set(IstDateTime::new(TODAY, time!(19:30)));
    host.funds_did(TODAY, (1e11, 1.3e11), (1.5e11, 1.1e11));
    host.routes.save_funds().await;
    assert_eq!(host.outside.asked("/v2/").len(), 2);
    // The day is in, so it is not asked for again.
    host.rig.clock.set(IstDateTime::new(TODAY, time!(20:30)));
    host.routes.save_funds().await;
    assert_eq!(host.outside.asked("/v2/"), Vec::<String>::new());

    let now = IstDateTime::new(TODAY, time!(21:00));
    let saved = host.saved().since(date!(2026 - 12 - 1), now).expect("read");
    let days: Vec<_> = saved.into_keys().collect();
    assert_eq!(days, [date!(2026 - 12 - 29), TODAY]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_news_of_the_shares_asked_for_is_given() {
    let host = host(2).await;
    let (status, answer) = host.get("news?shares=S0").await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("news_sign_in_needed"))
    );
    host.sign_in().await;
    let story = |link: &str| {
        json!({"heading": "Placeholder", "summary": "Text", "article_link": link,
            "published_time": IstDateTime::new(TODAY, time!(9:30)).unix_millis()})
    };
    let news = json!({"status": "success", "data": {
        format!("NSE_EQ|{}", isin(0)): [story("https://example.com/a")],
        format!("NSE_EQ|{}", isin(1)): [story("https://example.com/a")],
    }});
    host.outside
        .answers
        .lock()
        .expect("answers")
        .insert("/v2/news?", news);
    let (status, answer) = host.get("news?shares=S0,S1,GONE").await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"]["stories"],
        json!([{"at": "2026-12-30T09:30:00+05:30", "title": "Placeholder", "text": "Text",
            "link": "https://example.com/a", "symbols": ["S0", "S1"]}])
    );
    for bad in ["news", "news?shares=", "news?shares=%2C"] {
        assert_eq!(host.get(bad).await.0, 400, "{bad}");
    }
}
