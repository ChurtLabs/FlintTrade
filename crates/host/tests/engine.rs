//! The engine's Rust order routes in the host, against a stand-in Flask:
//! off by default, and when on, what the host answers itself and what it
//! hands on.

mod support;

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use flinttrade_engine::market::Exchange;
use flinttrade_feed::subscribe::Mode;
use flinttrade_host::engine::calendar::HolidayLink;
use flinttrade_host::engine::{self, Wiring};
use flinttrade_host::link::{
    AccessToken, AccountRef, DeskSession, EngineLink, FeedCredential, FlaskLink, LinkFuture,
    LinkSecret,
};
use flinttrade_host::prices::hub::SystemClock;
use flinttrade_host::prices::source::{EventSink, FeedConnection, FeedConnector, UpstoxConnector};
use flinttrade_host::prices::{PriceService, ServiceConfig};
use flinttrade_host::proxy::full;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::{AuditChain, EmergencyJournal};
use hmac::{Hmac, KeyInit as _, Mac as _};
use http::{Request, Response};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use sha2::Sha256;
use support::{Seen, flask, random_secret, send};
use tokio::net::TcpListener;
use tokio::sync::watch;

/// The engine's session secret for this test run, fresh each run so no key
/// is written into the tests.
fn secret() -> &'static str {
    static SECRET: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SECRET.get_or_init(random_secret)
}

fn workspace() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(dir.path().join("jwt_secret"), secret()).expect("secret");
    rusqlite::Connection::open(dir.path().join("auth_state.sqlite"))
        .expect("state")
        .execute_batch(
            "CREATE TABLE revoked_jtis (jti TEXT PRIMARY KEY, exp REAL NOT NULL);
             INSERT INTO revoked_jtis VALUES ('revoked', 1.0);",
        )
        .expect("state schema");
    rusqlite::Connection::open(dir.path().join("auth.db"))
        .expect("account")
        .execute_batch(
            "CREATE TABLE account (id INTEGER PRIMARY KEY, password_changed_at REAL);
             INSERT INTO account VALUES (1, 0);
             CREATE TABLE account_session (id INTEGER PRIMARY KEY, operator_id TEXT NOT NULL, epoch INTEGER NOT NULL);
             INSERT INTO account_session VALUES (1, 'op-1', 1);",
        )
        .expect("account schema");
    // The Practice account as Flask leaves it.
    let folder = dir.path().join("sandbox");
    std::fs::create_dir_all(&folder).expect("folder");
    let recorded = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../store/tests/fixtures/practice/state.sqlite");
    std::fs::copy(recorded, folder.join("state.sqlite")).expect("copy");
    dir
}

fn mint(claims: &Value, secret: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(json!({"alg": "HS256", "typ": "JWT"}).to_string());
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("key");
    mac.update(format!("{header}.{payload}").as_bytes());
    let signature = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{header}.{payload}.{signature}")
}

fn session(mode: &str, unlocked: bool, jti: &str) -> String {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    mint(
        &json!({
            "sub": "owner", "iat": now - 10, "exp": now + 3600, "type": "session",
            "jti": jti, "mode": mode, "live_mode_unlocked": unlocked,
            "oid": "op-1", "epoch": 1,
        }),
        secret(),
    )
}

struct Running {
    addr: SocketAddr,
    flask: SocketAddr,
    seen: Seen,
    dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

/// Flask's side of the private link: an Upstox account that is signed in.
struct SignedIn;

impl EngineLink for SignedIn {
    fn feed_session<'a>(
        &'a self,
        _desk: &'a DeskSession,
        _account: &'a AccountRef,
    ) -> LinkFuture<'a, FeedCredential> {
        Box::pin(async {
            Ok(FeedCredential {
                token: AccessToken::new("synthetic-upstox-token"),
                expires_at: 4_102_444_800,
            })
        })
    }

    fn feed_instruments<'a>(
        &'a self,
        _desk: &'a DeskSession,
        _account: &'a AccountRef,
        _underlying: &'a str,
    ) -> LinkFuture<'a, Bytes> {
        Box::pin(async { Ok(Bytes::new()) })
    }
}

/// A price feed that never connects.
struct NoFeed;

impl FeedConnector for NoFeed {
    fn open(&self, _token: &AccessToken, _sink: EventSink) -> Box<dyn FeedConnection> {
        Box::new(Self)
    }
}

impl FeedConnection for NoFeed {
    fn held(&self) -> BTreeMap<String, Mode> {
        BTreeMap::new()
    }

    fn subscribe(&self, _keys: &[String], _mode: Mode) -> bool {
        false
    }

    fn change_mode(&self, _keys: &[String], _mode: Mode) -> bool {
        false
    }

    fn unsubscribe(&self, _keys: &[String]) -> bool {
        false
    }

    fn close(&self) {}
}

async fn host(rust_routes: bool) -> Running {
    host_with(rust_routes, None).await
}

/// The host, with its price feed over `link` when one is given.
async fn host_with(rust_routes: bool, link: Option<Arc<dyn EngineLink>>) -> Running {
    let seen: Seen = Arc::default();
    let flask_addr = flask(Arc::clone(&seen)).await;
    let dir = workspace();
    let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("addr");
    let connector: Arc<dyn FeedConnector> = if link.is_some() {
        Arc::new(NoFeed)
    } else {
        Arc::new(UpstoxConnector::default())
    };
    let link = link.unwrap_or_else(|| {
        Arc::new(FlaskLink::new(
            flask_addr,
            LinkSecret::generate().expect("secret"),
        ))
    });
    let prices = PriceService::new(
        link,
        connector,
        Arc::new(SystemClock),
        ServiceConfig::default(),
    );
    let mut host = Host::new(None, flask_addr).with_prices(Arc::clone(&prices));
    if rust_routes {
        let wiring = Wiring {
            workspace: dir.path().to_path_buf(),
            flask: flask_addr,
            prices,
            contract_files: format!("http://{flask_addr}/files"),
            ban_list: format!("http://{flask_addr}/files/fo_secban.csv"),
            margins: format!("http://{flask_addr}/margin"),
            candles: format!("http://{flask_addr}/candles"),
            settle_every: Duration::from_millis(100),
            accounts: None,
        };
        let routes = engine::start(&wiring, host.upstream()).expect("engine");
        host = host.with_engine(routes);
    }
    let (shutdown, receiver) = watch::channel(false);
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        flask: flask_addr,
        seen,
        dir,
        _shutdown: shutdown,
    }
}

fn flask_saw(running: &Running, method: &str, path: &str) -> usize {
    running
        .seen
        .lock()
        .expect("seen")
        .iter()
        .filter(|(m, p, _)| m == method && p == path)
        .count()
}

fn practice_buy() -> Value {
    json!({
        "symbol": "RELIANCE", "exchange": "NSE", "action": "BUY", "quantity": 1,
        "product": "MIS", "order_type": "LIMIT", "price": "2500"
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_off_every_order_route_goes_to_flask() {
    let running = host(false).await;
    let bearer = format!("Bearer {}", session("practice", false, "j1"));
    let (status, body) = send(
        running.addr,
        "POST",
        "/api/v1/orders/place",
        &[("Authorization", &bearer)],
        &practice_buy(),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["from"], "flask");
    let (_, body) = send(
        running.addr,
        "POST",
        "/api/v1/safety/kill-switch",
        &[],
        &json!({}),
    )
    .await;
    assert_eq!(body["data"]["is_active"], true, "Flask's own kill switch");
    assert_eq!(flask_saw(&running, "POST", "/api/v1/orders/place"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_on_the_rust_routes_answer_and_flask_never_sees_an_order() {
    let running = host(true).await;
    let practice = format!("Bearer {}", session("practice", false, "j1"));

    // No session, a forged one and a revoked one: 401 from the Rust route.
    let (status, _) = send(
        running.addr,
        "POST",
        "/api/v1/orders/place",
        &[],
        &practice_buy(),
    )
    .await;
    assert_eq!(status, 401);
    let forged = {
        let now = time::OffsetDateTime::now_utc().unix_timestamp();
        mint(
            &json!({"sub": "owner", "iat": now, "exp": now + 60, "jti": "x", "mode": "practice",
                    "oid": "op-1", "epoch": 1}),
            &random_secret(),
        )
    };
    for bearer in [
        format!("Bearer {forged}"),
        format!("Bearer {}", session("practice", false, "revoked")),
    ] {
        let (status, _) = send(
            running.addr,
            "POST",
            "/api/v1/orders/place",
            &[("Authorization", &bearer)],
            &practice_buy(),
        )
        .await;
        assert_eq!(status, 401);
    }

    // A valid Practice entry is answered by the Rust route: with no decision
    // model bound, automation's is refused and nothing reaches Flask.
    let (status, body) = send(
        running.addr,
        "POST",
        "/api/v1/orders/place",
        &[("Authorization", &practice), ("X-API-Key", "k")],
        &practice_buy(),
    )
    .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["code"], "decision_model_denied");

    // Live runs its admission and stops before any broker: nothing reaches
    // Flask either.
    let live = format!("Bearer {}", session("live", true, "j2"));
    let (status, _) = send(
        running.addr,
        "POST",
        "/api/v1/orders/place",
        &[("Authorization", &live)],
        &json!({"symbol": "RELIANCE", "exchange": "NSE", "action": "BUY", "quantity": 1,
                "product": "MIS", "order_type": "LIMIT", "price": "2500",
                "broker": "upstox", "account_id": "A1"}),
    )
    .await;
    assert!(status == 403 || status == 503, "{status}");
    assert_eq!(flask_saw(&running, "POST", "/api/v1/orders/place"), 0);

    // What the Rust engine does not answer still goes to Flask.
    let (status, body) = send(
        running.addr,
        "GET",
        "/api/v1/orders/brackets",
        &[("Authorization", &practice)],
        &json!({}),
    )
    .await;
    assert_eq!((status, body["from"].as_str()), (200, Some("flask")));
    let (_, body) = send(
        running.addr,
        "POST",
        "/api/v1/orders/basket",
        &[],
        &json!({}),
    )
    .await;
    assert_eq!(body["from"], "flask");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_lot_size_comes_from_the_brokers_file() {
    let running = host(true).await;
    let practice = format!("Bearer {}", session("practice", false, "j1"));
    let order = |symbol: &str, exchange: &str, quantity: u32| {
        json!({
            "symbol": symbol, "exchange": exchange, "action": "BUY", "quantity": quantity,
            "product": "NRML", "order_type": "LIMIT", "price": "100", "lot_size": quantity
        })
    };
    let call = "NIFTY30DEC3624500CE";
    let mut last = Value::Null;
    for _ in 0..100 {
        let (_, body) = send(
            running.addr,
            "POST",
            "/api/v1/orders/place",
            &[("Authorization", &practice)],
            &order(call, "NFO", 70),
        )
        .await;
        last = body["message"].clone();
        if last != "Not placed. The lot size for NIFTY isn't verified." {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(last, "Quantity must be a multiple of the lot size (65).");
    // The BSE file did not read, so its contracts stay unknown.
    let (status, body) = send(
        running.addr,
        "POST",
        "/api/v1/orders/place",
        &[("Authorization", &practice)],
        &order("SENSEX30DEC3680000CE", "BFO", 20),
    )
    .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(
        body["message"],
        "Not placed. The lot size for SENSEX isn't verified."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_order_limits_are_kept_in_the_workspace() {
    let running = host(true).await;
    let practice = format!("Bearer {}", session("practice", false, "j1"));
    let limits = "/api/v1/safety/limits";
    let ask = |method: &'static str, body: Value| {
        let bearer = practice.clone();
        async move {
            send(
                running.addr,
                method,
                limits,
                &[("Authorization", &bearer)],
                &body,
            )
            .await
        }
    };
    let (status, body) = ask("GET", json!({})).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["data"]["limits"]["lots_per_order"], 5);
    assert!(running.dir.path().join("order_limits.sqlite").is_file());

    // This account's file has no PIN to check: nothing changes.
    let change = json!({"pin": "4821", "limits": {"lots_per_order": 9}});
    let (status, body) = ask("PUT", change).await;
    assert_eq!(status, 503, "{body}");
    assert_eq!(body["code"], "pin_unavailable");
    let (_, body) = ask("GET", json!({})).await;
    assert_eq!(body["data"]["limits"]["lots_per_order"], 5);
    for method in ["GET", "PUT"] {
        assert_eq!(flask_saw(&running, method, limits), 0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_saved_practice_account_is_read_here_for_a_signed_in_session() {
    let running = host(true).await;
    let practice = format!("Bearer {}", session("practice", false, "j1"));
    let trades = "/v1/sandbox/trades";
    let (status, body) = send(
        running.addr,
        "GET",
        trades,
        &[("Authorization", &practice)],
        &json!({}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(
        body["data"]["trades"]
            .as_array()
            .is_some_and(|rows| !rows.is_empty()),
        "{body}"
    );
    assert_eq!(flask_saw(&running, "GET", trades), 0);

    // Anything but a signed-in session is Flask's to decide on, and so are
    // the account's other routes.
    let (_, body) = send(
        running.addr,
        "GET",
        trades,
        &[("X-API-Key", "not-a-session")],
        &json!({}),
    )
    .await;
    assert_eq!(body["from"], "flask");
    assert_eq!(flask_saw(&running, "GET", trades), 1);
    let (_, body) = send(
        running.addr,
        "POST",
        "/v1/sandbox/reset",
        &[("Authorization", &practice)],
        &json!({}),
    )
    .await;
    assert_eq!(body["from"], "flask");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_practice_option_settles_by_itself_once_upstox_is_signed_in() {
    let running = host_with(true, Some(Arc::new(SignedIn))).await;
    let practice = format!("Bearer {}", session("practice", false, "j1"));
    let settled = || async {
        let headers = [("Authorization", practice.as_str())];
        let (_, body) = send(
            running.addr,
            "GET",
            "/v1/sandbox/trades",
            &headers,
            &json!({}),
        )
        .await;
        body["data"]["trades"]
            .as_array()
            .expect("trades")
            .iter()
            .filter(|trade| trade["symbol"] == "NIFTY22DEC2624000CE" && trade["action"] == "SELL")
            .cloned()
            .collect::<Vec<_>>()
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        settled().await,
        Vec::<Value>::new(),
        "no account is signed in"
    );

    // The desk opens its prices, which brings the account's sign-in here.
    let mut stream = tokio::net::TcpStream::connect(running.addr)
        .await
        .expect("connect");
    let ask = format!(
        "GET /api/v1/prices/stream?account=upstox/main&instruments=NSE_INDEX:Nifty%2050 HTTP/1.1\r\nHost: 127.0.0.1:5100\r\nAuthorization: {practice}\r\n\r\n"
    );
    tokio::io::AsyncWriteExt::write_all(&mut stream, ask.as_bytes())
        .await
        .expect("ask");
    let mut last = Vec::new();
    for _ in 0..100 {
        last = settled().await;
        if !last.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(last.len(), 1, "{last:?}");
    assert_eq!(last[0]["price"], json!(150.25), "{last:?}");
    assert_eq!(last[0]["quantity"], 75);
    assert_eq!(last[0]["strategy"], "EXPIRY", "{last:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_banned_stock_comes_from_the_exchanges_list() {
    let order = json!({
        "symbol": "SAIL30DEC36150CE", "exchange": "NFO", "action": "BUY", "quantity": 1,
        "product": "NRML", "order_type": "LIMIT", "price": "1"
    });
    refused_once_read(&order, "fno_ban").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_share_not_taken_intraday_comes_from_upstoxs_list() {
    let order = json!({
        "symbol": "SAIL", "exchange": "NSE", "action": "BUY", "quantity": 1,
        "product": "MIS", "order_type": "LIMIT", "price": "1"
    });
    refused_once_read(&order, "intraday_blocked").await;
}

/// Sends `order` in Practice until the day's lists are read and it is refused
/// with `code`.
async fn refused_once_read(order: &Value, code: &str) {
    let running = host(true).await;
    let practice = format!("Bearer {}", session("practice", false, "j1"));
    let mut last = Value::Null;
    for _ in 0..100 {
        let (_, body) = send(
            running.addr,
            "POST",
            "/api/v1/orders/place",
            &[("Authorization", &practice)],
            order,
        )
        .await;
        last = body["code"].clone();
        if last == code {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(last, code);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_mode_switch_guard_runs_here_and_a_screen_goes_on_to_flask() {
    let running = host(true).await;
    let (status, body) = send(
        running.addr,
        "POST",
        "/v1/auth/mode",
        &[("X-API-Key", "key")],
        &json!({"mode": "practice"}),
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(body["code"], "mode_switch_screen_only");
    assert_eq!(flask_saw(&running, "POST", "/v1/auth/mode"), 0);

    let bearer = format!("Bearer {}", session("live", true, "j1"));
    let (status, body) = send(
        running.addr,
        "POST",
        "/v1/auth/mode",
        &[("Authorization", &bearer)],
        &json!({"mode": "practice"}),
    )
    .await;
    assert_eq!((status, body["from"].as_str()), (200, Some("flask")));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_kill_switch_latches_here_presses_flasks_and_is_audited() {
    let running = host(true).await;
    let locked = session("live", false, "j1");
    let (status, body) = send(
        running.addr,
        "POST",
        "/api/v1/safety/kill-switch",
        &[("Authorization", &format!("Bearer {locked}"))],
        &json!({"reason": "test"}),
    )
    .await;
    // The Practice positions have no price here, so they are closed later.
    assert_eq!(status, 207, "{body}");
    assert_ne!(body["data"]["practice"]["positions"], 0);
    assert_eq!(body["data"]["is_active"], true);
    assert_eq!(body["data"]["emergency_actions"]["complete"], true);
    assert_eq!(body["data"]["audit_recorded"], true);
    assert_eq!(body["data"]["journal_recorded"], true);
    let pressed: Vec<_> = running
        .seen
        .lock()
        .expect("seen")
        .iter()
        .filter(|(m, p, _)| m == "POST" && p == "/api/v1/safety/kill-switch")
        .cloned()
        .collect();
    assert_eq!(pressed.len(), 1);
    assert_eq!(
        pressed[0].2,
        format!("Bearer {locked}"),
        "the same signed session"
    );

    let unlocked = format!("Bearer {}", session("live", true, "j2"));
    let (status, body) = send(
        running.addr,
        "DELETE",
        "/api/v1/safety/kill-switch",
        &[("Authorization", &unlocked)],
        &json!({}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        flask_saw(&running, "DELETE", "/api/v1/safety/kill-switch"),
        1
    );

    // Both changes are in the audit log, and the latch's record is ended.
    let chain = AuditChain::for_workspace(running.dir.path()).expect("log");
    assert_eq!(chain.verify().expect("verify").checked, 2);
    let day = std::fs::read_dir(chain.dir())
        .expect("folder")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .find(|path| path.extension().is_some_and(|e| e == "jsonl"))
        .expect("today");
    let audit = std::fs::read_to_string(day).expect("audit");
    let records: Vec<Value> = audit
        .lines()
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    assert_eq!(records[0]["event_type"], "KILL_SWITCH_ACTIVATED");
    assert_eq!(records[0]["reason"], "test");
    assert_eq!(records[0]["action"], "close");
    assert_eq!(records[0]["actor_id"], "owner");
    assert_eq!(records[1]["event_type"], "KILL_SWITCH_RESET");
    let journal = EmergencyJournal::new(running.dir.path());
    assert!(journal.all_active().expect("journal").is_empty());
    assert!(!audit.contains(&locked), "no token in the audit");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_brokers_own_holiday_list_is_taken() {
    let running = host(false).await;
    let link = HolidayLink::new(running.flask);
    let nse = link.fetch(Exchange::Nse, 2026).await.expect("nse");
    assert_eq!(nse.len(), 1);
    assert_eq!(
        link.fetch(Exchange::Bse, 2026).await,
        None,
        "a fallback list"
    );
    assert_eq!(link.fetch(Exchange::Nse, 2027).await, None, "another year");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_order_body_is_refused_unread() {
    let running = host(true).await;
    let big = json!({"symbol": "X".repeat(engine::MOST_BODY_BYTES + 1)});
    let (status, _) = send(running.addr, "POST", "/api/v1/orders/place", &[], &big).await;
    assert_eq!(status, 413);
    assert_eq!(flask_saw(&running, "POST", "/api/v1/orders/place"), 0);
}

const STUDIO: &str = "/api/v1/decision-model/studio";
const ORDER_KEY: &str = "sk-unsloth-0123456789abcdef0123456789abcdef";

/// A stand-in Studio: the status and body it answers with, and the
/// authorization and body of each decision it was asked for.
#[derive(Clone)]
struct Studio {
    addr: SocketAddr,
    answer: Arc<Mutex<(u16, Value)>>,
    asked: Arc<Mutex<Vec<(String, Value)>>>,
}

fn studio_answer(tilt: f64) -> Value {
    let choice = |a: f64| {
        json!({"type": "choice", "choice": if a >= 0.5 { "A" } else { "B" },
               "confidence": 0.5, "probabilities": {"A": a, "B": 1.0 - a}})
    };
    json!({
        "model": "laya-english",
        "answers": {"rationale": choice(0.9), "tilt": choice(tilt), "side": choice(0.1)},
        "usage": {"input_tokens": 90, "output_tokens": 0}
    })
}

async fn studio(status: u16, body: Value) -> Studio {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let studio = Studio {
        addr: listener.local_addr().expect("addr"),
        answer: Arc::new(Mutex::new((status, body))),
        asked: Arc::default(),
    };
    let serving = studio.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let studio = serving.clone();
            tokio::spawn(async move {
                let service = service_fn(move |request: Request<Incoming>| {
                    let studio = studio.clone();
                    async move {
                        assert_eq!(request.uri().path(), "/v1/systemone");
                        let auth = request.headers()["authorization"]
                            .to_str()
                            .expect("text")
                            .to_owned();
                        let body = http_body_util::BodyExt::collect(request.into_body())
                            .await
                            .expect("body")
                            .to_bytes();
                        studio
                            .asked
                            .lock()
                            .expect("asked")
                            .push((auth, serde_json::from_slice(&body).expect("json")));
                        let (status, body) = studio.answer.lock().expect("answer").clone();
                        Ok::<_, Infallible>(
                            Response::builder()
                                .status(status)
                                .header("location", "/elsewhere")
                                .body(full(Bytes::from(body.to_string())))
                                .expect("answer"),
                        )
                    }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    studio
}

fn hand_over(studio: &Studio, access: &str) -> Value {
    json!({
        "address": format!("http://{}", studio.addr),
        "model": "laya-english",
        "created_key": {"key": ORDER_KEY, "api_key": {
            "id": 41, "name": "FlintTrade orders", "is_active": true, "access": access}}
    })
}

/// Waits for the model to stand at `state`.
async fn until_state(running: &Running, bearer: &str, state: &str) {
    let mut last = Value::Null;
    for _ in 0..200 {
        let headers = [("Authorization", bearer)];
        let (_, body) = send(running.addr, "GET", STUDIO, &headers, &json!({})).await;
        if body["data"]["state"] == state {
            return;
        }
        last = body;
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never {state}: {last}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connected_studio_admits_ai_practice_orders_and_a_failure_takes_it_out_of_use() {
    let running = host(true).await;
    let studio = studio(200, studio_answer(0.1)).await;
    let practice = format!("Bearer {}", session("practice", false, "j1"));
    let auth = [("Authorization", practice.as_str())];
    let place = |body: Value| {
        let practice = practice.clone();
        async move {
            // The model stops automation's orders; the user's own it warns on.
            let auth = [("Authorization", practice.as_str()), ("X-API-Key", "k")];
            send(running.addr, "POST", "/api/v1/orders/place", &auth, &body).await
        }
    };
    let mut order = practice_buy();
    order["note"] = json!("Breakout above the day's high on volume.");

    let (status, body) = send(
        running.addr,
        "PUT",
        STUDIO,
        &auth,
        &hand_over(&studio, "inference"),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert!(!body.to_string().contains("sk-unsloth"), "{body}");
    until_state(&running, &practice, "ready").await;
    assert_eq!(studio.asked.lock().expect("asked").len(), 1, "the warm-up");

    // The model denies, with the order key and the exact model on the wire.
    *studio.answer.lock().expect("answer") = (200, studio_answer(0.9));
    let (status, body) = place(order.clone()).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(
        body["message"],
        "Not placed. Decision model denied this order: note shows tilt or revenge."
    );
    let (sent_with, sent) = studio.asked.lock().expect("asked")[1].clone();
    assert_eq!(sent_with, format!("Bearer {ORDER_KEY}"));
    assert_eq!(sent["model"], "laya-english");
    assert_eq!(
        sent["state"],
        "Order side: BUY\nNote:\nBreakout above the day's high on volume."
    );

    // It allows: the decision model no longer stands in the way.
    *studio.answer.lock().expect("answer") = (200, studio_answer(0.1));
    let (_, body) = place(order.clone()).await;
    assert_ne!(body["code"], "decision_model_denied", "{body}");

    // A redirect is not followed, and takes the model out of use.
    *studio.answer.lock().expect("answer") = (307, json!({}));
    let (status, body) = place(order.clone()).await;
    assert_eq!(status, 403);
    assert_eq!(
        body["message"],
        "Not placed. Decision model is down. Start it from Status."
    );
    until_state(&running, &practice, "failed").await;

    // Taken back: down again, and nothing more is sent.
    let (_, body) = send(running.addr, "DELETE", STUDIO, &auth, &json!({})).await;
    assert_eq!(body["data"]["connected"], false);
    let sent = studio.asked.lock().expect("asked").len();
    let (status, _) = place(order).await;
    assert_eq!(status, 403);
    assert_eq!(studio.asked.lock().expect("asked").len(), sent);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_studio_is_connected_only_from_a_screen_with_an_inference_only_key() {
    let running = host(true).await;
    let studio = studio(200, studio_answer(0.1)).await;
    let practice = format!("Bearer {}", session("practice", false, "j1"));
    let auth = [("Authorization", practice.as_str())];
    let good = hand_over(&studio, "inference");

    let (status, _) = send(running.addr, "PUT", STUDIO, &[], &good).await;
    assert_eq!(status, 401);
    let keyed = [("Authorization", practice.as_str()), ("X-API-Key", "k")];
    let (status, body) = send(running.addr, "PUT", STUDIO, &keyed, &good).await;
    assert_eq!(
        (status, &body["code"]),
        (403, &json!("studio_link_screen_only"))
    );

    let with = |key: &str, value: Value| {
        let mut body = good.clone();
        body[key] = value;
        body
    };
    for (body, code) in [
        (hand_over(&studio, "full"), "studio_key_refused"),
        (
            with("created_key", json!(ORDER_KEY)),
            "studio_link_unreadable",
        ),
        (
            with("address", json!("http://203.0.113.9:8888")),
            "studio_address_refused",
        ),
        (with("model", json!("default")), "studio_model_refused"),
    ] {
        let (status, answer) = send(running.addr, "PUT", STUDIO, &auth, &body).await;
        assert_eq!((status, &answer["code"]), (400, &json!(code)));
        assert!(!answer.to_string().contains("sk-unsloth"), "{answer}");
    }
    let (_, body) = send(running.addr, "GET", STUDIO, &auth, &json!({})).await;
    assert_eq!(body["data"]["connected"], false);
    assert!(studio.asked.lock().expect("asked").is_empty());
}
