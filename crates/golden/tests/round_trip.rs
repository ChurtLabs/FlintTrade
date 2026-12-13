//! Records a session against a fake backend, then replays it against a fresh
//! one (new tokens, new prices, new clock) and against a changed one.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use http::{Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::client::legacy::Client;
use hyper_util::rt::{TokioExecutor, TokioIo};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

use flinttrade_golden::cassette::{self, Kind};
use flinttrade_golden::normalize::Rules;
use flinttrade_golden::record::{Options as RecordOptions, Recorder};
use flinttrade_golden::replay::{Options as ReplayOptions, Verdict, replay};

const PASSWORD: &str = "correct-horse-battery";

/// A tiny backend: login hands out a token and a cookie that later calls
/// need, quotes move, and a WebSocket answers subscriptions with ticks.
struct Fake {
    token: String,
    session: String,
    /// When set, `/api/me` reports a different user: a contract change.
    changed: bool,
    /// How long the WebSocket waits before answering a subscription: a
    /// backend slower than the one recorded.
    tick_delay: std::time::Duration,
    calls: AtomicU64,
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or_default()
}

fn json_response(status: StatusCode, value: &Value) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::from(value.to_string())));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    response
}

async fn fake_handle(fake: Arc<Fake>, mut request: Request<Incoming>) -> Response<Full<Bytes>> {
    let call = fake.calls.fetch_add(1, Ordering::SeqCst);
    let path = request.uri().path().to_owned();
    let authorized = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        == Some(format!("Bearer {}", fake.token).as_str())
        && request
            .headers()
            .get("cookie")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|cookie| cookie.contains(&format!("session={}", fake.session)));
    match (request.method().as_str(), path.as_str()) {
        ("POST", "/api/auth/login") => {
            let body = request.into_body().collect().await.unwrap().to_bytes();
            let login: Value = serde_json::from_slice(&body).unwrap_or_default();
            if login["password"] != PASSWORD {
                return json_response(StatusCode::UNAUTHORIZED, &json!({"error": "bad password"}));
            }
            let mut response = json_response(
                StatusCode::OK,
                &json!({"token": fake.token, "user": "demo", "logged_in_at": now_nanos() as u64}),
            );
            response.headers_mut().insert(
                "set-cookie",
                format!("session={}; Path=/; HttpOnly", fake.session)
                    .parse()
                    .unwrap(),
            );
            response
        }
        ("GET", "/api/me") if authorized => {
            let user = if fake.changed { "someone-else" } else { "demo" };
            json_response(
                StatusCode::OK,
                &json!({"user": user, "server_time": "2026-12-13T09:15:00+05:30", "request": call}),
            )
        }
        ("GET", "/api/me") => json_response(StatusCode::UNAUTHORIZED, &json!({"error": "login"})),
        ("GET", "/api/quote") => json_response(
            StatusCode::OK,
            &json!({"symbol": "NIFTY", "ltp": 24_000.0 + (now_nanos() % 1000) as f64 / 10.0}),
        ),
        ("GET", "/ws") => {
            let key = request.headers().get("sec-websocket-key").unwrap().clone();
            let upgrade = hyper::upgrade::on(&mut request);
            let tick_delay = fake.tick_delay;
            tokio::spawn(async move {
                let upgraded = upgrade.await.unwrap();
                let mut socket = tokio_tungstenite::WebSocketStream::from_raw_socket(
                    TokioIo::new(upgraded),
                    Role::Server,
                    None,
                )
                .await;
                while let Some(Ok(message)) = socket.next().await {
                    let Message::Text(text) = message else { break };
                    let ask: Value = serde_json::from_str(text.as_str()).unwrap_or_default();
                    let tick = json!({
                        "type": "tick",
                        "symbol": ask["subscribe"],
                        "ltp": (now_nanos() % 100_000) as f64 / 4.0,
                        "ts": now_nanos() as u64,
                    });
                    tokio::time::sleep(tick_delay).await;
                    let _ = socket.send(Message::text(tick.to_string())).await;
                }
            });
            let mut response = Response::new(Full::new(Bytes::new()));
            *response.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
            let headers = response.headers_mut();
            headers.insert("connection", "upgrade".parse().unwrap());
            headers.insert("upgrade", "websocket".parse().unwrap());
            headers.insert(
                "sec-websocket-accept",
                derive_accept_key(key.as_bytes()).parse().unwrap(),
            );
            response
        }
        _ => json_response(StatusCode::NOT_FOUND, &json!({"error": "no route"})),
    }
}

async fn start_fake(changed: bool) -> SocketAddr {
    start_fake_with(changed, std::time::Duration::ZERO).await
}

async fn start_fake_with(changed: bool, tick_delay: std::time::Duration) -> SocketAddr {
    let seed = now_nanos();
    let fake = Arc::new(Fake {
        token: format!("tok{seed:x}"),
        session: format!("ses{:x}", seed.wrapping_mul(31)),
        changed,
        tick_delay,
        calls: AtomicU64::new(0),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let fake = Arc::clone(&fake);
            tokio::spawn(async move {
                let service = service_fn(move |request| {
                    let fake = Arc::clone(&fake);
                    async move { Ok::<_, std::convert::Infallible>(fake_handle(fake, request).await) }
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .with_upgrades()
                    .await;
            });
        }
    });
    addr
}

/// What a client does: log in, read, read again, then stream a quote.
async fn client_session(base: &str) {
    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let login = Request::post(format!("{base}/api/auth/login"))
        .header("content-type", "application/json")
        .body(Full::new(Bytes::from(
            json!({"username": "demo", "password": PASSWORD}).to_string(),
        )))
        .unwrap();
    let response = client.request(login).await.unwrap();
    let cookie = response.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let token = serde_json::from_slice::<Value>(&body).unwrap()["token"]
        .as_str()
        .unwrap()
        .to_owned();

    for path in ["/api/me", "/api/quote"] {
        let request = Request::get(format!("{base}{path}"))
            .header("authorization", format!("Bearer {token}"))
            .header("cookie", format!("{cookie}; theme=dark"))
            .body(Full::new(Bytes::new()))
            .unwrap();
        let response = client.request(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        let _ = response.into_body().collect().await.unwrap();
    }

    let ws = format!("ws{}/ws", base.trim_start_matches("http"));
    let (mut socket, _) = tokio_tungstenite::connect_async(ws).await.unwrap();
    socket
        .send(Message::text(json!({"subscribe": "NIFTY"}).to_string()))
        .await
        .unwrap();
    let tick = socket.next().await.unwrap().unwrap();
    assert!(tick.to_text().unwrap().contains("tick"));
    socket.close(None).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recorded_session_replays_the_same_against_a_fresh_backend() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("session.jsonl");

    let original = start_fake(false).await;
    let recorder = Recorder::start(RecordOptions {
        listen: "127.0.0.1:0".parse().unwrap(),
        upstream: format!("http://{original}"),
        out: path.clone(),
    })
    .await
    .unwrap();
    client_session(&format!("http://{}", recorder.addr)).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(recorder.stop().await, 4);

    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        !text.contains(PASSWORD),
        "the password reached the cassette"
    );
    assert!(!text.contains("Bearer tok"), "a token reached the cassette");

    let mut exchanges = cassette::read(&path).unwrap();
    for exchange in &mut exchanges {
        exchange.at_ms = 0;
        if let Kind::Websocket {
            frames,
            duration_ms,
            ..
        } = &mut exchange.kind
        {
            *duration_ms = 0;
            frames.iter_mut().for_each(|frame| frame.at_ms = 0);
            // Live values: keep only the shape of the tick.
            for frame in frames.iter_mut() {
                if let cassette::Body::Json(value) = &mut frame.body
                    && value.get("ltp").is_some()
                {
                    value["ltp"] = json!("<live>");
                    value["ts"] = json!("<live>");
                }
            }
        }
        if let Kind::Http { response, .. } = &mut exchange.kind
            && let cassette::Body::Json(value) = &mut response.body
        {
            for key in ["ltp", "logged_in_at"] {
                if value.get(key).is_some() {
                    value[key] = json!("<live>");
                }
            }
        }
    }
    let lines: Vec<String> = exchanges
        .iter()
        .map(|exchange| serde_json::to_string_pretty(exchange).unwrap())
        .collect();
    insta::assert_snapshot!("cassette", lines.join("\n"));

    let rules: Rules = toml::from_str(
        r#"
        [[rule]]
        route = "GET /api/quote"
        shape = ["ltp"]

        [[rule]]
        route = "GET /api/me"
        ignore = ["request"]
        "#,
    )
    .unwrap();
    let options = ReplayOptions {
        target: String::new(),
        rules,
        secrets: vec![("password".into(), PASSWORD.into())],
        websocket_wait: std::time::Duration::from_millis(500),
    };
    let exchanges = cassette::read(&path).unwrap();

    let fresh = start_fake(false).await;
    let report = replay(
        &exchanges,
        &ReplayOptions {
            target: format!("http://{fresh}"),
            ..options.clone()
        },
    )
    .await
    .unwrap();
    insta::assert_snapshot!("replay_fresh", report.render());
    assert_eq!(report.differs(), 0);
    assert_eq!(report.skipped(), 0);

    let changed = start_fake(true).await;
    let report = replay(
        &exchanges,
        &ReplayOptions {
            target: format!("http://{changed}"),
            ..options.clone()
        },
    )
    .await
    .unwrap();
    insta::assert_snapshot!("replay_changed", report.render());
    assert_eq!(report.differs(), 1);

    // A fresh backend that answers the WebSocket more slowly than the
    // recorded one did is still the same contract.
    let slow = start_fake_with(false, std::time::Duration::from_millis(100)).await;
    let report = replay(
        &exchanges,
        &ReplayOptions {
            target: format!("http://{slow}"),
            ..options.clone()
        },
    )
    .await
    .unwrap();
    assert_eq!(report.differs(), 0, "{}", report.render());

    let without_secret = replay(
        &exchanges,
        &ReplayOptions {
            target: format!("http://{fresh}"),
            secrets: Vec::new(),
            ..options
        },
    )
    .await
    .unwrap();
    assert!(matches!(
        &without_secret.outcomes[0].verdict,
        Verdict::Skipped(reason) if reason.contains("secret:password")
    ));
}
