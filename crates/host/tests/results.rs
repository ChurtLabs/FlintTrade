//! Companies' result figures through the running host: a local server stands
//! in for Upstox.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use feed::*;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::listed::Listed;
use flinttrade_host::link::{AccessToken, AccountRef, FeedCredential};
use flinttrade_host::listed::ListedBook;
use flinttrade_host::results::ResultsRoutes;
use flinttrade_host::{Host, bind_loopback};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::date;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

/// What the stand-in was asked, and what it answers.
#[derive(Default)]
struct Upstox {
    asked: Mutex<Vec<String>>,
    answer: Mutex<(u16, String)>,
}

async fn upstox() -> (SocketAddr, Arc<Upstox>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let upstox = Arc::new(Upstox::default());
    let serving = Arc::clone(&upstox);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut ask = [0; 4096];
            let count = stream.read(&mut ask).await.unwrap_or(0);
            let ask = String::from_utf8_lossy(&ask[..count]).into_owned();
            serving.asked.lock().expect("asked").push(ask);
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
    _dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn get(&self, query: &str) -> (u16, Value) {
        self.at("results", query).await
    }

    async fn at(&self, what: &str, query: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/prices/{what}?{query}");
        send(
            self.addr,
            "GET",
            &path,
            &[("Authorization", &bearer)],
            &json!({}),
        )
        .await
    }

    fn set(&self, status: u16, body: &Value) {
        *self.upstox.answer.lock().expect("answer") = (status, body.to_string());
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
}

async fn host() -> Running {
    let dir = signed_in_workspace();
    let rig = rig();
    rig.clock.set(trading());
    let (upstox_addr, upstox) = upstox().await;
    let book = Arc::new(ListedBook::default());
    let file = json!([
        {"segment": "NSE_EQ", "isin": "INE154A01025", "name": "ITC LTD", "trading_symbol": "ITC",
         "instrument_key": "NSE_EQ|INE154A01025"},
    ]);
    let listed = Listed::from_upstox(file.to_string().as_bytes()).expect("file");
    book.load(Exchange::Nse, date!(2026 - 12 - 18), listed);
    let routes = ResultsRoutes::new(
        &format!("http://{upstox_addr}"),
        book,
        Arc::clone(&rig.service),
        dir.path(),
    )
    .expect("results");
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_results(routes);
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        upstox,
        rig,
        _dir: dir,
        _shutdown: shutdown,
    }
}

/// Upstox's answer, in its documented shape: the newest period first.
fn statement(unit: &str) -> Value {
    json!({"status": "success", "data": {
        "type": "consolidated", "time_period": "quarterly", "units_in": unit,
        "income_statement": [
            {"category": "revenue", "history": [
                {"value": 20350.25, "period": "Sep 2026", "change": "+2.10%"},
                {"value": 19931, "period": "Jun 2026"},
            ]},
            {"category": "operating_profit", "history": [
                {"value": 6500.1, "period": "Sep 2026", "change": "+1.00%"},
            ]},
            {"category": "net_profit", "history": [
                {"value": -12.5, "period": "Sep 2026", "change": "-100.25%"},
                {"value": 5000, "period": "Jun 2026"},
            ]},
        ],
    }})
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_a_companys_figures_by_period_in_crore() {
    let host = host().await;
    host.sign_in().await;
    host.set(200, &statement("crore"));
    let (status, answer) = host.get("share=NSE%3AITC").await;
    assert_eq!(status, 200, "{answer}");
    assert_eq!(
        answer["data"],
        json!({
            "exchange": "NSE", "symbol": "ITC", "company": "ITC LTD",
            "statement": "consolidated", "every": "quarter", "unit": "crore",
            "results": [
                {"ended": "2026-06", "revenue": "19931", "operating_profit": null, "net_profit": "5000"},
                {"ended": "2026-09", "revenue": "20350.25", "operating_profit": "6500.1", "net_profit": "-12.5"},
            ],
        })
    );
    let asked = std::mem::take(&mut *host.upstox.asked.lock().expect("asked"));
    assert_eq!(asked.len(), 1);
    assert!(
        asked[0].starts_with(
            "GET /v2/fundamentals/INE154A01025/income-statement?type=consolidated&time_period=quarterly "
        ),
        "{asked:?}"
    );
    assert!(asked[0].contains(&format!("Bearer {TOKEN}")));

    host.get("share=NSE:ITC&every=year&statement=standalone")
        .await;
    let asked = host.upstox.asked.lock().expect("asked").pop();
    assert!(
        asked
            .expect("asked")
            .contains("?type=standalone&time_period=yearly ")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_there_are_no_figures() {
    let host = host().await;
    let itc = "share=NSE:ITC";
    let (status, answer) = host.get(itc).await;
    assert_eq!(
        (status, &answer["error"]),
        (409, &json!("results_sign_in_needed"))
    );
    assert!(host.upstox.asked.lock().expect("asked").is_empty());

    host.sign_in().await;
    let empty = json!({"status": "success", "data": {"units_in": "crore", "income_statement": []}});
    let mut unread = statement("crore");
    unread["data"]["income_statement"][0]["history"][0]["period"] = json!("Q2");
    for (upstox, body, status, code) in [
        (401, json!({}), 409, "results_sign_in_needed"),
        (429, json!({}), 429, "results_busy"),
        (500, json!({}), 502, "results_unavailable"),
        (400, json!({}), 404, "no_results"),
        (200, empty, 404, "no_results"),
        // Another unit or an unknown period could show a wrong figure.
        (200, statement("lakh"), 502, "results_unavailable"),
        (200, unread, 502, "results_unavailable"),
        (200, json!({"status": "error"}), 502, "results_unavailable"),
    ] {
        host.set(upstox, &body);
        let (got, answer) = host.get(itc).await;
        assert_eq!(
            (got, &answer["error"]),
            (status, &json!(code)),
            "{upstox} {body}"
        );
    }
    for (query, status, code) in [
        ("share=NSE:GONE", 404, "no_results"),
        ("share=BSE:ITC", 503, "price_shares_unavailable"),
        ("share=ITC", 400, "results_invalid"),
        ("share=NSE:ITC&every=month", 400, "results_invalid"),
        ("share=NSE:ITC&statement=both", 400, "results_invalid"),
        ("", 400, "results_invalid"),
    ] {
        let (got, answer) = host.get(query).await;
        assert_eq!((got, &answer["error"]), (status, &json!(code)), "{query}");
    }
    let path = format!("/api/v1/prices/results?{itc}");
    assert_eq!(send(host.addr, "GET", &path, &[], &json!({})).await.0, 401);
}

#[tokio::test(flavor = "multi_thread")]
async fn gives_who_owns_a_company_by_quarter() {
    let host = host().await;
    assert_eq!(host.at("holders", "share=NSE:ITC").await.0, 409);
    host.sign_in().await;
    let of = |category: &str, values: [f64; 2]| {
        json!({"category": category, "history": [
            {"period": "Sep 2026", "value": values[0]}, {"period": "Jun 2026", "value": values[1]}]})
    };
    host.set(
        200,
        &json!({"status": "success", "data": [
            of("promoters", [50.0, 50.01]), of("fii", [18.67, 19.09]), of("something_new", [1.0, 1.0]),
        ]}),
    );
    let (status, answer) = host.at("holders", "share=NSE:ITC").await;
    assert_eq!(status, 200, "{answer}");
    let quarters = &answer["data"]["quarters"];
    assert_eq!(quarters[1]["ended"], "2026-09");
    assert_eq!(quarters[1]["promoters"], "50");
    assert_eq!(quarters[0]["foreign_funds"], "19.09");
    assert_eq!(quarters[0]["public"], Value::Null);
    let asked = host.upstox.asked.lock().expect("asked").join("");
    assert!(asked.contains("GET /v2/fundamentals/INE154A01025/share-holdings "));
    host.set(200, &json!({"status": "success", "data": []}));
    assert_eq!(host.at("holders", "share=NSE:ITC").await.0, 404);
    assert_eq!(host.at("holders", "share=ITC").await.0, 400);
}
