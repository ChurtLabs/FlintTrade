//! The crypto exchange's perpetual futures through the running host: a local
//! server stands in for the exchange.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use feed::rig;
use flinttrade_core::ist::IstDateTime;
use flinttrade_engine::crypto::CryptoPrices as _;
use flinttrade_host::crypto::{CryptoRoutes, Perpetuals};
use flinttrade_host::prices::hub::Clock;
use flinttrade_host::{Host, bind_loopback};
use serde_json::{Value, json};
use support::send;
use support::session::{session, signed_in_workspace};
use time::macros::{date, time};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

fn product(symbol: &str, coin: &str, coins: &str) -> Value {
    json!({
        "symbol": symbol, "contract_type": "perpetual_futures", "state": "live",
        "trading_status": "operational", "notional_type": "vanilla", "is_quanto": false,
        "quoting_asset": {"symbol": "USD"}, "underlying_asset": {"name": format!("{coin} coin")},
        "contract_unit_currency": coin, "contract_value": coins,
        "initial_margin": "0.5", "maintenance_margin": "0.25",
        "max_leverage_notional": "100000",
        "product_specs": {"rate_exchange_interval": 28800},
    })
}

fn products(after: bool) -> Value {
    if !after {
        return json!({"success": true, "meta": {"after": "g3Q"},
            "result": [product("BTCUSD", "BTC", "0.001")]});
    }
    let mut paused = product("OLDUSD", "OLD", "1");
    paused["state"] = json!("expired");
    let mut quanto = product("QTOUSD", "QTO", "1");
    quanto["is_quanto"] = json!(true);
    json!({"success": true, "meta": {"after": null},
        "result": [product("ETHUSD", "ETH", "0.01"), paused, quanto]})
}

fn tickers() -> Value {
    let ticker = |symbol: &str, mark: &str, turnover: f64| {
        json!({"symbol": symbol, "mark_price": mark, "open": 90000, "close": 91800,
            "high": 92000, "low": 89000, "turnover_usd": turnover, "oi_value_usd": "5000000.5"})
    };
    let mut ether = ticker("ETHUSD", "3000.5", 900.0);
    ether["funding_rate"] = json!("0.02");
    json!({"success": true, "result": [
        ether, ticker("BTCUSD", "91750.25", 2_000.5),
        ticker("QTOUSD", "1", 1.0), ticker("OLDUSD", "1", 1.0),
    ]})
}

/// The exchange, which keeps the paths it was asked, and is away while told so.
#[derive(Default)]
struct Outside {
    asked: Mutex<Vec<String>>,
    away: Mutex<bool>,
}

impl Outside {
    fn times(&self, start: &str) -> usize {
        let asked = self.asked.lock().expect("asked");
        asked.iter().filter(|path| path.starts_with(start)).count()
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
            let path = ask.split(' ').nth(1).unwrap_or_default().to_owned();
            let away = *outside.away.lock().expect("away");
            let body = if away {
                json!({"success": false})
            } else if path.starts_with("/v2/products") {
                products(path.ends_with("&after=g3Q"))
            } else if path.starts_with("/v2/tickers") {
                tickers()
            } else {
                assert!(path.contains("symbol=FUNDING:BTCUSD"), "{path}");
                json!({"success": true, "result": [
                    {"time": 200, "close": 0.01}, {"time": 100, "close": 0.5},
                ]})
            };
            outside.asked.lock().expect("asked").push(path);
            let body = body.to_string();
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
    prices: Perpetuals,
    _dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn get(&self, query: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let path = format!("/api/v1/prices/crypto{query}");
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, "GET", &path, &headers, &json!({})).await
    }
}

/// The host on the evening of 30 December, when no Indian exchange is open.
async fn host() -> Running {
    let dir = signed_in_workspace();
    let clock = rig().clock;
    clock.set(IstDateTime::new(date!(2026 - 12 - 30), time!(22:10)));
    let outside = Arc::new(Outside::default());
    let base = format!("http://{}", serve(Arc::clone(&outside)).await);
    let runtime = tokio::runtime::Handle::current();
    let prices = Perpetuals::new(&base, clock as Arc<dyn Clock>, runtime).expect("prices");
    let routes = CryptoRoutes::new(prices.clone(), dir.path());
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9))).with_crypto(routes);
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        outside,
        prices,
        _dir: dir,
        _shutdown: shutdown,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_contracts_that_trade_are_listed_most_traded_first() {
    let host = host().await;
    let (status, answer) = host.get("").await;
    assert_eq!(status, 200, "{answer}");
    let data = &answer["data"];
    assert_eq!(data["rupees_per_dollar"], "85");
    let contracts = data["contracts"].as_array().expect("contracts");
    let symbols: Vec<_> = contracts.iter().map(|one| &one["symbol"]).collect();
    assert_eq!(symbols, ["BTCUSD", "ETHUSD"], "no expired or quanto one");
    let bitcoin = &contracts[0];
    assert_eq!(bitcoin["name"], "BTC coin");
    assert_eq!(bitcoin["coins"], "0.001");
    assert_eq!(bitcoin["mark"], "91750.25");
    assert_eq!(bitcoin["change_percent"], "2.00");
    assert_eq!(bitcoin["funding_pct"], Value::Null, "read when looked at");
    assert_eq!(contracts[1]["funding_pct"], "0.02");
    let next = bitcoin["next_funding"].as_str().expect("next");
    assert!(next.starts_with("2026-12-31T05:30:00"), "{next}");

    let (_, answer) = host.get("?on=BTCUSD").await;
    assert_eq!(answer["data"]["contracts"][0]["funding_pct"], "0.01");
    host.get("?on=BTCUSD").await;
    assert_eq!(host.outside.times("/v2/products"), 2, "two pages, once");
    assert_eq!(host.outside.times("/v2/tickers"), 1);
    assert_eq!(host.outside.times("/v2/history"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_gets_the_mark_and_the_terms() {
    let host = host().await;
    let prices = host.prices.clone();
    let (bitcoin, unknown) = tokio::task::spawn_blocking(move || {
        (prices.perpetual("BTCUSD"), prices.perpetual("QTOUSD"))
    })
    .await
    .expect("read");
    let bitcoin = bitcoin.expect("listed");
    assert_eq!(bitcoin.mark.to_string(), "91750.25");
    assert_eq!(bitcoin.maintenance_pct.to_string(), "0.25");
    assert_eq!(bitcoin.funding_every, 28_800);
    assert!(unknown.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn it_says_when_the_exchange_is_away() {
    let host = host().await;
    *host.outside.away.lock().expect("away") = true;
    let (status, answer) = host.get("").await;
    assert_eq!(
        (status, &answer["error"]),
        (502, &json!("crypto_unavailable"))
    );
    let (status, _) = host.get("?symbol=BTCUSD").await;
    assert_eq!(status, 400);
    // And it is read as soon as it is back.
    *host.outside.away.lock().expect("away") = false;
    assert_eq!(host.get("").await.0, 200);

    let (status, _) = send(host.addr, "GET", "/api/v1/prices/crypto", &[], &json!({})).await;
    assert_eq!(status, 401, "nobody signed in");
}
