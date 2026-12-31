//! The crypto exchange's perpetual futures through the running host: a local
//! server stands in for the exchange.

#[path = "support/feed.rs"]
mod feed;
mod support;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use feed::rig;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::practice::crypto_options::OptionName;
use flinttrade_engine::crypto::CryptoPrices as _;
use flinttrade_host::crypto::{CryptoRoutes, Perpetuals};
use flinttrade_host::engine::ticks::HubTicks;
use flinttrade_host::price_alerts::{AlertRoutes, PATH, PriceAlerts, REMOVE_PATH};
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
        "tick_size": "0.5",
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

fn option(symbol: &str, kind: &str) -> Value {
    json!({
        "symbol": symbol, "contract_type": kind, "state": "live",
        "trading_status": "operational", "notional_type": "vanilla", "is_quanto": false,
        "quoting_asset": {"symbol": "USD"}, "contract_value": "0.001", "tick_size": "0.1",
        "initial_margin": "5", "maintenance_margin": "2.5", "settlement_price": null,
    })
}

/// Two days of bitcoin's options, one of ether's and one that has expired.
fn options() -> Value {
    json!({"success": true, "meta": {"after": null}, "result": [
        option("P-BTC-90000-311226", "put_options"),
        option("C-BTC-92000-311226", "call_options"),
        option("C-BTC-90000-311226", "call_options"),
        option("C-BTC-90000-080127", "call_options"),
        option("C-ETH-3000-080127", "call_options"),
        option("C-BTC-90000-301226", "call_options"),
    ]})
}

fn option_tickers() -> Value {
    let ticker = |symbol: &str, mark: &str, bid: &str| {
        json!({"symbol": symbol, "mark_price": mark, "spot_price": "91750.25",
            "quotes": {"best_bid": bid, "best_ask": null}, "greeks": {"delta": "0.61"},
            "turnover_usd": 1200.5, "oi_value_usd": "3000"})
    };
    json!({"success": true, "result": [
        ticker("C-BTC-90000-311226", "1950.5", "1940"),
        ticker("P-BTC-90000-311226", "200", "0"),
    ]})
}

/// What the exchange says of one option: the first has expired and paid, the
/// price of the second is not settled yet.
fn expired(symbol: &str) -> Value {
    let mut product = option(symbol, "call_options");
    product["state"] = json!("expired");
    if symbol == "C-BTC-90000-301226" {
        product["settlement_price"] = json!("1500");
    }
    json!({"success": true, "result": product})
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
            } else if let Some(symbol) = path.strip_prefix("/v2/products/") {
                expired(symbol)
            } else if path.starts_with("/v2/products?contract_types=call_options") {
                options()
            } else if path.starts_with("/v2/products") {
                products(path.ends_with("&after=g3Q"))
            } else if path.starts_with("/v2/tickers?contract_types=call_options") {
                option_tickers()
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
    alerts: PriceAlerts,
    ticks: Arc<HubTicks>,
    _dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    async fn get(&self, query: &str) -> (u16, Value) {
        self.read(&format!("/api/v1/prices/crypto{query}")).await
    }

    async fn read(&self, path: &str) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, "GET", path, &headers, &json!({})).await
    }
}

/// The host on the evening of 30 December, when no Indian exchange is open.
async fn host() -> Running {
    let dir = signed_in_workspace();
    let rig = rig();
    let clock = rig.clock;
    clock.set(IstDateTime::new(date!(2026 - 12 - 30), time!(22:10)));
    let clock: Arc<dyn Clock> = clock;
    let (ticks, _quotes) = HubTicks::new(rig.service);
    let outside = Arc::new(Outside::default());
    let base = format!("http://{}", serve(Arc::clone(&outside)).await);
    let runtime = tokio::runtime::Handle::current();
    let prices = Perpetuals::new(&base, Arc::clone(&clock), runtime).expect("prices");
    let routes = CryptoRoutes::new(prices.clone(), dir.path());
    let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let alerts = PriceAlerts::open(dir.path(), Arc::clone(&clock));
    let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9)))
        .with_crypto(routes)
        .with_price_alerts(AlertRoutes::new(alerts.clone(), dir.path()));
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        outside,
        prices,
        alerts,
        ticks,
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
    assert_eq!(bitcoin["price_step"], "0.5");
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
    assert_eq!(bitcoin.price_step.expect("step").to_string(), "0.5");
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

/// The JSON a signed-in desk gets for `body` posted to `path`, or for a read.
async fn asked(host: &Running, path: &str, body: Option<Value>) -> (u16, Value) {
    let token = session("practice", false, "desk");
    let bearer = format!("Bearer {token}");
    let headers = [("Authorization", bearer.as_str())];
    let method = if body.is_some() { "POST" } else { "GET" };
    send(
        host.addr,
        method,
        path,
        &headers,
        &body.unwrap_or(json!({})),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_price_alert_is_reached_at_night_and_stays_until_it_is_removed() {
    let host = host().await;
    let bitcoin = |price: &str, rises: bool| json!({"exchange": "CRYPTO", "symbol": "BTCUSD", "price": price, "rises": rises});
    for (price, rises) in [("91000", false), ("91750", true)] {
        let (status, answer) = asked(&host, PATH, Some(bitcoin(price, rises))).await;
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["data"]["alerts"][0]["watched"], Value::Null);
    }
    // A share's needs a broker's prices, and none is signed in.
    let share = json!({"exchange": "NSE", "symbol": "ITC", "instrument": "NSE:1660",
        "price": 410, "rises": true});
    assert_eq!(asked(&host, PATH, Some(share)).await.0, 200);

    host.alerts.look(&host.ticks, &host.prices).await;
    let (_, answer) = asked(&host, PATH, None).await;
    let alerts = answer["data"]["alerts"].as_array().expect("alerts");
    assert_eq!(alerts.len(), 3);
    assert_eq!(
        (&alerts[0]["symbol"], &alerts[0]["watched"]),
        (&json!("ITC"), &json!(false))
    );
    assert_eq!(alerts[1]["reached"]["price"], "91750.25", "{answer}");
    let at = alerts[1]["reached"]["at"].as_str().expect("when");
    assert!(at.starts_with("2026-12-30T22:10"), "{at}");
    assert_eq!(
        (&alerts[2]["reached"], &alerts[2]["watched"]),
        (&Value::Null, &json!(true))
    );

    let gone = json!({"id": alerts[1]["id"]});
    let (status, answer) = asked(&host, REMOVE_PATH, Some(gone)).await;
    assert_eq!(status, 200);
    assert_eq!(
        answer["data"]["alerts"].as_array().expect("alerts").len(),
        2
    );
    let (status, _) = send(host.addr, "GET", PATH, &[], &json!({})).await;
    assert_eq!(status, 401, "nobody signed in");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_options_of_one_day_are_listed_by_strike() {
    let host = host().await;
    let path = "/api/v1/prices/crypto-options";
    let (status, answer) = host.read(path).await;
    assert_eq!(status, 200, "{answer}");
    let data = &answer["data"];
    assert_eq!(data["coins"], json!(["BTC", "ETH"]));
    assert_eq!(data["coin"], "BTC");
    // The one of the 30th settled at 17:30.
    assert_eq!(data["expiries"], json!(["2026-12-31", "2027-01-08"]));
    assert_eq!(data["expiry"], "2026-12-31");
    let settles = data["settles_at"].as_str().expect("settles");
    assert!(settles.starts_with("2026-12-31T17:30:00"), "{settles}");
    assert_eq!(data["index"], "91750.25");
    let contracts = data["contracts"].as_array().expect("contracts");
    let symbols: Vec<_> = contracts.iter().map(|one| &one["symbol"]).collect();
    // The strike at 92,000 has no price.
    assert_eq!(symbols, ["C-BTC-90000-311226", "P-BTC-90000-311226"]);
    assert_eq!(
        (&contracts[0]["bid"], &contracts[0]["ask"]),
        (&json!("1940"), &Value::Null)
    );
    assert_eq!(contracts[1]["bid"], Value::Null, "nobody buys at nothing");
    assert_eq!(contracts[0]["delta"], "0.61");

    host.read(&format!("{path}?coin=BTC&expiry=2026-12-31"))
        .await;
    assert_eq!(
        host.outside
            .times("/v2/products?contract_types=call_options"),
        1
    );
    let asked = "/v2/tickers?contract_types=call_options,put_options&underlying_asset_symbols=BTC\
        &expiry_date=31-12-2026";
    assert_eq!(host.outside.times(asked), 1);
    let (_, answer) = host.read(&format!("{path}?coin=DOGE")).await;
    assert_eq!(answer["data"]["coin"], Value::Null);
    assert_eq!(answer["data"]["contracts"], json!([]));
    for not in ["?coin=BTC&day=1", "?expiry=tomorrow"] {
        let (status, answer) = host.read(&format!("{path}{not}")).await;
        assert_eq!((status, &answer["error"]), (400, &json!("crypto_invalid")));
    }
    *host.outside.away.lock().expect("away") = true;
    let (status, _) = host.read(&format!("{path}?coin=ETH")).await;
    assert_eq!(status, 502);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_order_gets_the_options_quote_and_an_expired_one_what_it_paid() {
    let host = host().await;
    let prices = host.prices.clone();
    let ask = |symbol: &'static str| {
        let prices = prices.clone();
        tokio::task::spawn_blocking(move || prices.option(symbol))
    };
    let call = ask("C-BTC-90000-311226").await.expect("asked");
    let call = call.expect("option");
    assert_eq!(call.mark.to_string(), "1950.5");
    assert_eq!(call.index.to_string(), "91750.25");
    assert_eq!(
        (call.bid.map(|bid| bid.to_string()), call.ask),
        (Some("1940".to_owned()), None)
    );
    assert_eq!(ask("C-BTC-92000-311226").await.expect("asked"), None);
    assert_eq!(ask("BTCUSD").await.expect("asked"), None);

    let paid = async |symbol: &str| {
        let name = OptionName::read(symbol).expect("name");
        host.prices.option_paid(symbol, &name).await
    };
    // $1,500 for a thousandth of a coin, at ₹85.
    let worth = paid("C-BTC-90000-301226").await.expect("paid");
    assert_eq!(worth.to_string(), "127.5");
    assert_eq!(paid("C-BTC-91000-301226").await, None, "not said yet");
    paid("C-BTC-91000-301226").await;
    assert_eq!(
        host.outside.times("/v2/products/C-BTC-91000"),
        1,
        "not asked at once again"
    );
}
