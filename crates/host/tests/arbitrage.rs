//! The gap between each share and its future through the running host: a
//! local server stands in for Upstox.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use feed::*;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::Listed;
use flinttrade_host::arbitrage::ArbitrageRoutes;
use flinttrade_host::charges::ChargeRoutes;
use flinttrade_host::link::{AccessToken, AccountRef, FeedCredential};
use flinttrade_host::listed::ListedBook;
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::Workspace;
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::Date;
use time::macros::{date, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

const TODAY: Date = date!(2026 - 12 - 30);
/// The two expiries: 28 days on, and 56.
const NEAR: Date = date!(2027 - 01 - 27);
const FAR: Date = date!(2027 - 02 - 24);

#[derive(Default)]
struct Outside {
    quotes: Mutex<BTreeMap<String, Value>>,
    asked: Mutex<usize>,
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
            let ask = String::from_utf8_lossy(&ask).replace("%7C", "|");
            let path = ask.split(' ').nth(1).unwrap_or_default();
            let keys = path
                .strip_prefix("/v3/market-quote/quotes?instrument_key=")
                .expect("quotes only");
            *outside.asked.lock().expect("asked") += 1;
            let quotes = outside.quotes.lock().expect("quotes").clone();
            let data: serde_json::Map<String, Value> = keys
                .split(',')
                .filter_map(|key| Some((key.to_owned(), quotes.get(key)?.clone())))
                .collect();
            let body = json!({"status": "success", "data": data}).to_string();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(body.as_bytes()).await;
        }
    });
    addr
}

struct Running {
    addr: SocketAddr,
    outside: Arc<Outside>,
    rig: Rig,
    dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

fn millis(day: Date) -> i64 {
    IstDateTime::new(day, time!(10:29)).unix_millis()
}

fn share_key(number: usize) -> String {
    format!("NSE_EQ|INE{number:04}01010")
}

impl Running {
    async fn get(&self, query: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/prices/arbitrage?{query}");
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

    /// Sets a contract's last price and best offers, last traded on `day`.
    fn price(&self, key: &str, last: f64, offers: Option<(f64, f64)>, day: Date) {
        let side = |price: f64| json!([{"price": price, "quantity": 500, "orders": 1}]);
        let (bid, ask) = offers.unwrap_or((0.0, 0.0));
        let quote = json!({
            "instrument_token": key, "last_price": last,
            "last_trade_time": millis(day).to_string(),
            "depth": {"buy": side(bid), "sell": side(ask)},
        });
        let mut quotes = self.outside.quotes.lock().expect("quotes");
        quotes.insert(key.to_owned(), quote);
    }
}

/// The host at 10:30 with shares S0 to S3; all but S3 have futures.
async fn host() -> Running {
    let dir = signed_in_workspace();
    let rig = rig();
    rig.clock.set(IstDateTime::new(TODAY, time!(10:30)));
    let outside = Arc::new(Outside::default());
    let base = format!("http://{}", serve(Arc::clone(&outside)).await);
    let mut file = Vec::new();
    for n in 0..4 {
        let key = share_key(n);
        file.push(json!({
            "segment": "NSE_EQ", "isin": key[7..], "name": format!("Share {n}"),
            "trading_symbol": format!("S{n}"), "instrument_key": key,
        }));
        for (month, expiry) in [NEAR, FAR].into_iter().enumerate().filter(|_| n < 3) {
            file.push(json!({
                "segment": "NSE_FO", "instrument_type": "FUT",
                "instrument_key": format!("NSE_FO|{}{n}", month + 1),
                "underlying_symbol": format!("S{n}"), "underlying_key": key,
                "expiry": millis(expiry), "lot_size": 500, "tick_size": 5,
                "trading_symbol": format!("S{n} FUT"),
            }));
        }
    }
    let book = Arc::new(ListedBook::default());
    let listed = Listed::from_upstox(json!(file).to_string().as_bytes()).expect("file");
    book.load(Exchange::Nse, TODAY, listed);
    let routes = ArbitrageRoutes::new(
        &base,
        (book, Arc::clone(&rig.service)),
        ChargeRoutes::new(&Workspace::at(dir.path()).expect("workspace")),
        Arc::clone(&rig.clock) as Arc<dyn Clock>,
        dir.path(),
    )
    .expect("arbitrage");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_arbitrage(routes);
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        outside,
        rig,
        dir,
        _shutdown: shutdown,
    }
}

fn number(value: &Value) -> f64 {
    value.as_str().expect("text").parse().expect("number")
}

#[tokio::test(flavor = "multi_thread")]
async fn each_gap_is_told_with_what_is_left_of_it() {
    let host = host().await;
    host.sign_in().await;
    let near = |n: usize| format!("NSE_FO|1{n}");
    host.price(&share_key(0), 999.0, Some((999.5, 1000.0)), TODAY);
    host.price(&near(0), 1021.0, Some((1020.0, 1022.0)), TODAY);
    // Nobody offers this future, so its last price stands.
    host.price(&share_key(1), 1000.0, Some((999.5, 1000.5)), TODAY);
    host.price(&near(1), 1030.0, None, TODAY);
    // This one last traded yesterday.
    host.price(&share_key(2), 1000.0, Some((999.5, 1000.0)), TODAY);
    host.price(&near(2), 1100.0, None, date!(2026 - 12 - 29));

    let (status, answer) = host.get("").await;
    assert_eq!(status, 200, "{answer}");
    let data = &answer["data"];
    assert_eq!(data["expiry"], "2027-01-27");
    assert_eq!(data["days"], 28);
    assert_eq!(data["expiries"], json!(["2027-01-27", "2027-02-24"]));
    assert_eq!(data["account"], "practice");
    assert_eq!(
        data["money_rate"],
        json!({"percent": "6.1449", "from": "2026-12-09"})
    );
    assert_eq!(data["left_out"], json!({"untraded": 1, "uncosted": 0}));
    assert_eq!(data["charges_left_out"], json!([]));

    let rows = data["rows"].as_array().expect("rows");
    let order: Vec<&str> = rows
        .iter()
        .filter_map(|row| row["symbol"].as_str())
        .collect();
    assert_eq!(order, ["S1", "S0"], "the most a year first");
    assert_eq!(rows[0]["at_offers"], false);
    assert_eq!(rows[0]["share_price"], "1000");
    let row = &rows[1];
    assert_eq!(row["at_offers"], true);
    assert_eq!(row["share_price"], "1000");
    assert_eq!(row["future_price"], "1020");
    assert_eq!(row["lot_size"], 500);
    assert_eq!(row["money"], "500000");
    assert_eq!(row["gap"], "10000");
    assert_eq!(row["interest"], "2356.95");
    let charges = number(&row["charges"]);
    // STT alone is 0.1% on each side of the shares.
    assert!((1_010.0..2_000.0).contains(&charges), "{charges}");
    let left = 10_000.0 - charges - 2_356.95;
    assert!((number(&row["left"]) - left).abs() < 0.01);
    let yearly = (10_000.0 - charges) / 500_000.0 * 365.0 / 28.0 * 100.0;
    assert!((number(&row["yearly_percent"]) - yearly).abs() < 0.01);

    // Asked again at once, nothing is read again.
    host.get("").await;
    assert_eq!(*host.outside.asked.lock().expect("asked"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_pays_its_own_brokerage() {
    let host = host().await;
    host.sign_in().await;
    host.price(&share_key(0), 1000.0, None, TODAY);
    host.price("NSE_FO|10", 1020.0, None, TODAY);
    let own = json!({"upstox:main": {
        "equity_futures": {"flat": "500", "pct": null, "minimum": null, "per_lot": null}
    }});
    std::fs::write(host.dir.path().join("own-brokerage.json"), own.to_string()).expect("write");
    let charges = async |account: &str| {
        let (status, answer) = host.get(&format!("account={account}")).await;
        assert_eq!(status, 200, "{answer}");
        number(&answer["data"]["rows"][0]["charges"])
    };
    // Two futures orders at 500 rupees and GST on them, at the least.
    let (own, practice) = (charges("upstox:main").await, charges("practice").await);
    assert!(own - practice > 1_180.0, "{own} {practice}");
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_there_is_no_table() {
    let host = host().await;
    let code = async |query: &str| {
        let (status, answer) = host.get(query).await;
        (status, answer["error"].as_str().unwrap_or("").to_owned())
    };
    assert_eq!(code("").await, (409, "scan_sign_in_needed".to_owned()));
    host.sign_in().await;
    assert_eq!(code("").await, (502, "scan_unavailable".to_owned()));
    for wrong in ["expiry=soon", "other=1"] {
        assert_eq!(code(wrong).await, (400, "arbitrage_invalid".to_owned()));
    }
    // Not a day any future expires on, and one that expires today.
    for day in ["2027-01-20", "2026-12-30"] {
        let (status, why) = code(&format!("expiry={day}")).await;
        assert_eq!((status, why.as_str()), (404, "no_such_expiry"));
    }
    assert_eq!(code("account=nobody:main").await.0, 400);
    let (status, _) = send(
        host.addr,
        "GET",
        "/api/v1/prices/arbitrage",
        &[],
        &json!({}),
    )
    .await;
    assert_eq!(status, 401);
}
