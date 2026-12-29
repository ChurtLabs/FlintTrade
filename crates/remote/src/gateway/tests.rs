//! The gateway end to end, on loopback, against a stand-in for the host.

use super::*;

use crate::pairing;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

/// A stand-in host: answers with what it was sent, and with headers the
/// gateway must strip.
async fn upstream() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let service = service_fn(|request: Request<Incoming>| async move {
                    let (parts, body) = request.into_parts();
                    let body = body
                        .collect()
                        .await
                        .map(|b| b.to_bytes())
                        .unwrap_or_default();
                    let headers: serde_json::Map<String, serde_json::Value> = parts
                        .headers
                        .iter()
                        .map(|(name, value)| {
                            (
                                name.as_str().to_owned(),
                                serde_json::Value::String(value.to_str().unwrap_or("?").to_owned()),
                            )
                        })
                        .collect();
                    let echo = serde_json::json!({
                        "method": parts.method.as_str(),
                        "target": parts.uri.to_string(),
                        "headers": headers,
                        "body": String::from_utf8_lossy(&body),
                    });
                    let mut response = Response::new(full(Bytes::from(echo.to_string())));
                    let headers = response.headers_mut();
                    headers.insert("access-control-allow-origin", HeaderValue::from_static("*"));
                    headers.insert(
                        "access-control-allow-credentials",
                        HeaderValue::from_static("true"),
                    );
                    headers.insert("server", HeaderValue::from_static("Werkzeug"));
                    headers.insert("cache-control", HeaderValue::from_static("max-age=600"));
                    Ok::<_, Infallible>(response)
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    addr
}

struct Running {
    addr: SocketAddr,
    dir: RemoteDir,
    _temp: tempfile::TempDir,
    _stop: watch::Sender<bool>,
}

async fn running() -> Running {
    let temp = tempfile::tempdir().expect("temp");
    let dir = RemoteDir::at(temp.path().join("remote"));
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let gateway = Gateway::new(
        GatewayConfig {
            upstream: upstream().await,
            dir: dir.clone(),
            names: vec!["desk.tail1234.ts.net".to_owned()],
            peers: PeerRule::LoopbackForTests,
        },
        &[addr],
    );
    let (stop, receiver) = watch::channel(false);
    tokio::spawn(gateway.serve(listener, receiver));
    Running {
        addr,
        dir,
        _temp: temp,
        _stop: stop,
    }
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    json: serde_json::Value,
}

impl Answer {
    fn code(&self) -> &str {
        self.json["code"].as_str().unwrap_or("")
    }
    fn forwarded_header(&self, name: &str) -> Option<&str> {
        self.json["headers"][name].as_str()
    }
}

async fn send(addr: SocketAddr, request: Request<Full<Bytes>>) -> Answer {
    let stream = tokio::net::TcpStream::connect(addr).await.expect("connect");
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .expect("handshake");
    tokio::spawn(connection);
    let response = sender.send_request(request).await.expect("send");
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.expect("body").to_bytes();
    Answer {
        status: parts.status,
        headers: parts.headers,
        json: serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    }
}

fn request(running: &Running, method: &str, path: &str) -> http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header("host", running.addr.to_string())
}

fn token(claims: &str) -> String {
    format!(
        "{}.{}.c2ln",
        URL_SAFE_NO_PAD.encode(r#"{"alg":"HS256"}"#),
        URL_SAFE_NO_PAD.encode(claims)
    )
}

async fn paired(running: &Running) -> String {
    let code = pairing::issue(&running.dir, unix_now()).expect("issue");
    let answer = send(
        running.addr,
        request(running, "POST", PAIR_PATH)
            .body(Full::new(Bytes::from(format!(
                r#"{{"code":"{}","device_name":"Test phone"}}"#,
                code.shown()
            ))))
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.json);
    assert_eq!(answer.headers["cache-control"], "no-store");
    answer.json["data"]["credential"]
        .as_str()
        .expect("credential")
        .to_owned()
}

fn empty() -> Full<Bytes> {
    Full::new(Bytes::new())
}

#[tokio::test]
async fn pairing_then_sign_in_then_reads_and_practice() {
    let running = running().await;
    let credential = paired(&running).await;
    let practice = token(r#"{"mode":"practice"}"#);

    // Paired but not signed in: nothing opens.
    let answer = send(
        running.addr,
        request(&running, "GET", "/api/v1/sandbox/positions")
            .header(DEVICE_HEADER, &credential)
            .body(empty())
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.code(), "remote_sign_in_required");

    // Signed in: a read passes, marked remote, with no credential, no
    // forwarded address and no private link header.
    let answer = send(
        running.addr,
        request(&running, "GET", "/api/v1/sandbox/positions?x=1")
            .header(DEVICE_HEADER, &credential)
            .header("authorization", format!("Bearer {practice}"))
            .header("x-forwarded-for", "8.8.8.8")
            .header("x-real-ip", "8.8.8.8")
            .header("x-flinttrade-host-link", "guess")
            .header("x-flinttrade-remote", "0")
            .body(empty())
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json);
    assert_eq!(answer.json["target"], "/api/v1/sandbox/positions?x=1");
    assert_eq!(answer.forwarded_header(REMOTE_HEADER), Some("1"));
    assert!(
        answer
            .forwarded_header(REMOTE_DEVICE_HEADER)
            .is_some_and(|id| id.len() == 16)
    );
    for gone in [
        DEVICE_HEADER,
        "x-forwarded-for",
        "x-real-ip",
        "x-flinttrade-host-link",
    ] {
        assert_eq!(answer.forwarded_header(gone), None, "{gone}");
    }
    assert_eq!(
        answer.forwarded_header("authorization"),
        Some(format!("Bearer {practice}").as_str())
    );

    // A Practice order passes, body and all.
    let order = r#"{"symbol":"RELIANCE","exchange":"NSE","action":"BUY","quantity":1,"pricetype":"MARKET","product":"MIS"}"#;
    let answer = send(
        running.addr,
        request(&running, "POST", "/api/v1/orders/place")
            .header(DEVICE_HEADER, &credential)
            .header("authorization", format!("Bearer {practice}"))
            .header("content-type", "application/json")
            .body(Full::new(Bytes::from(order)))
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json);
    assert_eq!(answer.json["body"], order);
    assert_eq!(answer.json["method"], "POST");

    // The device can ask which device it is.
    let answer = send(
        running.addr,
        request(&running, "GET", DEVICE_PATH)
            .header(DEVICE_HEADER, &credential)
            .body(empty())
            .expect("request"),
    )
    .await;
    assert_eq!(answer.json["data"]["device_name"], "Test phone");
}

#[tokio::test]
async fn live_writes_are_refused_and_the_kill_switch_passes() {
    let running = running().await;
    let credential = paired(&running).await;
    let live = token(r#"{"mode":"live","live_mode_unlocked":true}"#);
    for (method, path) in [
        ("POST", "/api/v1/orders/place"),
        ("POST", "/api/v1/orders/modify"),
        ("POST", "/api/v1/orders/cancel"),
        ("POST", "/v1/auth/live"),
        ("DELETE", "/api/v1/safety/kill-switch"),
        ("POST", "/api/v1/positions/exit-all"),
    ] {
        let answer = send(
            running.addr,
            request(&running, method, path)
                .header(DEVICE_HEADER, &credential)
                .header("authorization", format!("Bearer {live}"))
                .header("x-flinttrade-mode", "practice")
                .body(Full::new(Bytes::from(r#"{"mode":"practice"}"#)))
                .expect("request"),
        )
        .await;
        assert_eq!(answer.status, StatusCode::FORBIDDEN, "{method} {path}");
        assert_eq!(answer.code(), "remote_live_refused", "{method} {path}");
        assert!(
            answer.json["message"]
                .as_str()
                .is_some_and(|m| m.contains("Live trading is off"))
        );
    }
    let answer = send(
        running.addr,
        request(&running, "POST", "/api/v1/safety/kill-switch")
            .header(DEVICE_HEADER, &credential)
            .header("authorization", format!("Bearer {live}"))
            .body(Full::new(Bytes::from(r#"{"reason":"stop from phone"}"#)))
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.json);
    assert_eq!(answer.json["target"], "/api/v1/safety/kill-switch");
}

#[tokio::test]
async fn unknown_and_revoked_devices_get_401_for_everything() {
    let running = running().await;
    for path in [
        "/",
        "/api/v1/ping",
        "/v1/auth/login",
        "/api/v1/orders/place",
    ] {
        let answer = send(
            running.addr,
            request(&running, "GET", path)
                .body(empty())
                .expect("request"),
        )
        .await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(answer.code(), "remote_device_unknown");
    }
    let credential = paired(&running).await;
    let devices = devices::list(&running.dir).expect("list");
    assert!(devices::revoke(&running.dir, &devices[0].id).expect("revoke"));
    let answer = send(
        running.addr,
        request(&running, "GET", "/api/v1/ping")
            .header(DEVICE_HEADER, &credential)
            .body(empty())
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
    assert_eq!(answer.code(), "remote_device_unknown");
}

#[tokio::test]
async fn pairing_is_one_time_and_rate_limited() {
    let running = running().await;
    let code = pairing::issue(&running.dir, unix_now()).expect("issue");
    let body = format!(r#"{{"code":"{}","device_name":"One"}}"#, code.shown());
    let first = send(
        running.addr,
        request(&running, "POST", PAIR_PATH)
            .body(Full::new(Bytes::from(body.clone())))
            .expect("r"),
    )
    .await;
    assert_eq!(first.status, StatusCode::CREATED);
    let again = send(
        running.addr,
        request(&running, "POST", PAIR_PATH)
            .body(Full::new(Bytes::from(body)))
            .expect("r"),
    )
    .await;
    assert_eq!(again.status, StatusCode::UNAUTHORIZED);
    assert_eq!(again.code(), "pairing_code_refused");
    // Five answers a minute per peer address in all.
    let mut limited = false;
    for _ in 0..6 {
        let answer = send(
            running.addr,
            request(&running, "POST", PAIR_PATH)
                .body(Full::new(Bytes::from(
                    r#"{"code":"0000-0000","device_name":"x"}"#,
                )))
                .expect("r"),
        )
        .await;
        limited |= answer.status == StatusCode::TOO_MANY_REQUESTS;
    }
    assert!(limited);
    // Wrong methods and wrong bodies.
    let answer = send(
        running.addr,
        request(&running, "GET", PAIR_PATH)
            .body(empty())
            .expect("r"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::METHOD_NOT_ALLOWED);
}

#[tokio::test]
async fn hosts_origins_and_absolute_targets_are_checked() {
    let running = running().await;
    let credential = paired(&running).await;
    let practice = format!("Bearer {}", token(r#"{"mode":"practice"}"#));
    let ask = |host: &str, origin: Option<&str>, fetch_site: Option<&str>| {
        let mut builder = Request::builder()
            .method("GET")
            .uri("/api/v1/ping")
            .header("host", host)
            .header(DEVICE_HEADER, &credential)
            .header("authorization", &practice);
        if let Some(origin) = origin {
            builder = builder.header("origin", origin);
        }
        if let Some(site) = fetch_site {
            builder = builder.header("sec-fetch-site", site);
        }
        builder.body(empty()).expect("request")
    };
    let me = running.addr.to_string();
    let name = format!("desk.tail1234.ts.net:{}", running.addr.port());
    assert_eq!(
        send(running.addr, ask(&me, None, None)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        send(running.addr, ask(&name.to_uppercase(), None, None))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        send(
            running.addr,
            ask(&me, Some(&format!("http://{me}")), Some("same-origin"))
        )
        .await
        .status,
        StatusCode::OK
    );
    let rebound = send(running.addr, ask("evil.example:80", None, None)).await;
    assert_eq!(rebound.status, StatusCode::MISDIRECTED_REQUEST);
    assert_eq!(rebound.code(), "remote_host_refused");
    let other = send(running.addr, ask(&me, Some("https://evil.example"), None)).await;
    assert_eq!(other.status, StatusCode::FORBIDDEN);
    assert_eq!(other.code(), "remote_origin_refused");
    let cross = send(running.addr, ask(&me, None, Some("cross-site"))).await;
    assert_eq!(cross.code(), "remote_origin_refused");
    let absolute = send(
        running.addr,
        Request::builder()
            .method("GET")
            .uri(format!("http://{me}/api/v1/ping"))
            .header("host", &me)
            .body(empty())
            .expect("request"),
    )
    .await;
    assert_eq!(absolute.code(), "remote_path_refused");
}

#[tokio::test]
async fn answers_carry_strict_headers_and_no_cors() {
    let running = running().await;
    let credential = paired(&running).await;
    let answer = send(
        running.addr,
        request(&running, "GET", "/api/v1/ping")
            .header(DEVICE_HEADER, &credential)
            .body(empty())
            .expect("request"),
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK);
    for gone in [
        "access-control-allow-origin",
        "access-control-allow-credentials",
        "server",
    ] {
        assert!(!answer.headers.contains_key(gone), "{gone}");
    }
    assert_eq!(answer.headers["x-content-type-options"], "nosniff");
    assert_eq!(answer.headers["x-frame-options"], "DENY");
    assert_eq!(answer.headers["referrer-policy"], "no-referrer");
    assert_eq!(answer.headers["cache-control"], "no-store");
    assert!(
        answer.headers["content-security-policy"]
            .to_str()
            .is_ok_and(|v| v.contains("default-src 'none'"))
    );
    // A refusal carries them too.
    let refused = send(
        running.addr,
        request(&running, "GET", "/").body(empty()).expect("r"),
    )
    .await;
    assert_eq!(refused.headers["x-frame-options"], "DENY");
}

#[tokio::test]
async fn bodies_are_limited() {
    let running = running().await;
    let credential = paired(&running).await;
    let practice = format!("Bearer {}", token(r#"{"mode":"practice"}"#));
    // Only the head is sent: the length it declares is refused before a byte
    // of the body is read.
    let head = format!(
        "POST /api/v1/orders/place HTTP/1.1\r\nhost: {}\r\n{DEVICE_HEADER}: {credential}\r\n\
         authorization: {practice}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        running.addr,
        BODY_LIMIT + 1,
    );
    let mut stream = tokio::net::TcpStream::connect(running.addr)
        .await
        .expect("connect");
    stream.write_all(head.as_bytes()).await.expect("send");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("answer");
    assert!(answer.starts_with("HTTP/1.1 413 "), "{answer}");
    assert!(answer.contains("\"remote_body_too_large\""), "{answer}");
}

#[tokio::test]
async fn a_device_is_rate_limited() {
    let running = running().await;
    let credential = paired(&running).await;
    let mut statuses = Vec::new();
    for _ in 0..60 {
        let answer = send(
            running.addr,
            request(&running, "GET", "/api/v1/ping")
                .header(DEVICE_HEADER, &credential)
                .body(empty())
                .expect("request"),
        )
        .await;
        statuses.push(answer.status);
    }
    assert!(statuses.contains(&StatusCode::TOO_MANY_REQUESTS));
}

#[tokio::test]
async fn bind_refuses_everything_but_tailscale() {
    assert!(bind(&RemoteAccess::Off).await.expect("off").is_empty());
    // Only reachable through a value that skipped the checks; bind checks again.
    let sneaky = RemoteAccess::On(vec!["0.0.0.0:5110".parse().expect("addr")]);
    assert!(bind(&sneaky).await.is_err());
    let loopback = RemoteAccess::On(vec!["127.0.0.1:5110".parse().expect("addr")]);
    assert!(bind(&loopback).await.is_err());
}

#[tokio::test]
async fn a_tailscale_gateway_never_serves_a_non_tailscale_listener() {
    let temp = tempfile::tempdir().expect("temp");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let gateway = Gateway::new(
        GatewayConfig {
            upstream: upstream().await,
            dir: RemoteDir::at(temp.path()),
            names: Vec::new(),
            peers: PeerRule::Tailscale,
        },
        &[addr],
    );
    let (_stop, receiver) = watch::channel(false);
    // Returns at once: it does not accept on a loopback listener.
    tokio::time::timeout(
        std::time::Duration::from_secs(2),
        gateway.serve(listener, receiver),
    )
    .await
    .expect("serve returned");
}
