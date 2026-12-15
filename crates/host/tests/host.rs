//! The host against a stand-in backend: what it serves itself, what it
//! passes on, and that streams and upgrades get through.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use flinttrade_host::proxy::{Body, empty, full};
use flinttrade_host::terminal::{NOT_FOUND_BODY, Terminal};
use flinttrade_host::{Host, bind_loopback};
use http::{Request, Response, StatusCode};
use http_body_util::BodyExt;
use http_body_util::channel::Channel;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

/// A stand-in for Flask: echoes what it got, streams on /stream, and
/// switches protocols on /upgrade, then echoes raw bytes.
async fn backend() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let service = service_fn(|request: Request<Incoming>| async move {
                    Ok::<_, Infallible>(answer(request).await)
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

async fn answer(mut request: Request<Incoming>) -> Response<Body> {
    match request.uri().path() {
        "/stream" => {
            let (mut sender, body) = Channel::<Bytes, hyper::Error>::new(4);
            tokio::spawn(async move {
                let _ = sender.send_data(Bytes::from("data: one\n\n")).await;
                // Held open: the first event must arrive before the stream ends.
                tokio::time::sleep(Duration::from_secs(30)).await;
                drop(sender);
            });
            let mut response = Response::new(BodyExt::boxed(body));
            response
                .headers_mut()
                .insert("content-type", "text/event-stream".parse().expect("type"));
            response
        }
        "/upgrade" => {
            let upgrade = hyper::upgrade::on(&mut request);
            tokio::spawn(async move {
                if let Ok(upgraded) = upgrade.await {
                    let mut io = TokioIo::new(upgraded);
                    let mut buffer = [0_u8; 5];
                    if io.read_exact(&mut buffer).await.is_ok() {
                        let _ = io.write_all(&buffer).await;
                    }
                }
            });
            Response::builder()
                .status(StatusCode::SWITCHING_PROTOCOLS)
                .header("connection", "upgrade")
                .header("upgrade", "echo")
                .body(empty())
                .expect("101")
        }
        "/refuse-upgrade" => Response::builder()
            .status(StatusCode::BAD_REQUEST)
            .body(full(Bytes::from("no upgrade here")))
            .expect("400"),
        _ => {
            let host = request
                .headers()
                .get("host")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            let auth = request
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            let method = request.method().to_string();
            let target = request.uri().to_string();
            let body = request
                .into_body()
                .collect()
                .await
                .map(|b| b.to_bytes())
                .unwrap_or_default();
            let text = format!(
                "{method} {target} host={host} auth={auth} body={}",
                String::from_utf8_lossy(&body)
            );
            Response::builder()
                .header("x-from", "backend")
                .body(full(Bytes::from(text)))
                .expect("echo")
        }
    }
}

struct Running {
    addr: SocketAddr,
    _dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

async fn host() -> Running {
    let dir = tempfile::tempdir().expect("dir");
    std::fs::create_dir_all(dir.path().join("assets")).expect("assets");
    std::fs::write(
        dir.path().join("index.html"),
        "<html><script type=\"module\" src=\"/assets/app.js\"></script></html>",
    )
    .expect("index");
    std::fs::write(dir.path().join("assets/app.js"), "console.log(1)").expect("js");
    let upstream = backend().await;
    let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
        .await
        .expect("listen");
    let addr = listener.local_addr().expect("addr");
    let (shutdown, receiver) = watch::channel(false);
    let host = Host::new(Terminal::open(dir.path()), upstream);
    tokio::spawn(host.serve(listener, receiver));
    Running {
        addr,
        _dir: dir,
        _shutdown: shutdown,
    }
}

/// Sends raw HTTP/1.1 and returns the whole reply as text.
async fn raw(addr: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(request.as_bytes()).await.expect("write");
    let mut reply = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut reply)).await;
    String::from_utf8_lossy(&reply).into_owned()
}

#[tokio::test]
async fn serves_the_document_with_a_matching_nonce() {
    let running = host().await;
    let reply = raw(
        running.addr,
        "GET / HTTP/1.1\r\nHost: 127.0.0.1:5100\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(
        reply.contains("content-type: text/html; charset=utf-8"),
        "{reply}"
    );
    let nonce = reply
        .split("<script nonce=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("nonce in the document");
    assert!(
        reply.contains(&format!("'nonce-{nonce}'")),
        "the policy carries the document's nonce: {reply}"
    );
    assert!(reply.contains("x-frame-options: DENY"));
    assert!(reply.contains("x-content-type-options: nosniff"));
}

#[tokio::test]
async fn serves_files_and_the_missing_asset_404() {
    let running = host().await;
    let file = raw(
        running.addr,
        "GET /assets/app.js HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(file.starts_with("HTTP/1.1 200"), "{file}");
    assert!(file.ends_with("console.log(1)"), "{file}");
    assert!(file.contains("cache-control: no-cache"));
    let missing = raw(
        running.addr,
        "GET /assets/gone.js HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(missing.starts_with("HTTP/1.1 404"), "{missing}");
    assert!(missing.ends_with(NOT_FOUND_BODY), "{missing}");
}

#[tokio::test]
async fn passes_the_rest_on_with_host_and_body_unchanged() {
    let running = host().await;
    let reply = raw(
        running.addr,
        "POST /v1/auth/pin?x=1 HTTP/1.1\r\nHost: 127.0.0.1:5100\r\nAuthorization: Bearer t\r\nContent-Length: 4\r\nConnection: close\r\n\r\nabcd",
    )
    .await;
    assert!(reply.starts_with("HTTP/1.1 200"), "{reply}");
    assert!(reply.contains("x-from: backend"));
    assert!(
        reply.ends_with("POST /v1/auth/pin?x=1 host=127.0.0.1:5100 auth=Bearer t body=abcd"),
        "{reply}"
    );
    let route = raw(
        running.addr,
        "GET /trade/scalper HTTP/1.1\r\nHost: 127.0.0.1:5100\r\nConnection: close\r\n\r\n",
    )
    .await;
    assert!(
        route.contains("x-from: backend"),
        "client routes go to Flask: {route}"
    );
}

#[tokio::test]
async fn streams_without_waiting_for_the_end() {
    let running = host().await;
    let mut stream = TcpStream::connect(running.addr).await.expect("connect");
    stream
        .write_all(b"GET /stream HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .expect("write");
    let mut seen = String::new();
    let mut buffer = [0_u8; 1024];
    let arrived = tokio::time::timeout(Duration::from_secs(5), async {
        while !seen.contains("data: one") {
            let n = stream.read(&mut buffer).await.expect("read");
            assert!(n > 0, "closed early: {seen}");
            seen.push_str(&String::from_utf8_lossy(&buffer[..n]));
        }
    })
    .await;
    assert!(
        arrived.is_ok(),
        "the first event arrived while the stream is open: {seen}"
    );
}

#[tokio::test]
async fn carries_an_upgrade_and_a_refusal() {
    let running = host().await;
    let mut stream = TcpStream::connect(running.addr).await.expect("connect");
    stream
        .write_all(
            b"GET /upgrade HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n",
        )
        .await
        .expect("write");
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).await.expect("head");
        head.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 101"));
    stream.write_all(b"hello").await.expect("send");
    let mut echo = [0_u8; 5];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut echo))
        .await
        .expect("in time")
        .expect("echo");
    assert_eq!(&echo, b"hello");

    let refused = raw(
        running.addr,
        "GET /refuse-upgrade HTTP/1.1\r\nHost: x\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n",
    )
    .await;
    assert!(refused.starts_with("HTTP/1.1 400"), "{refused}");
    assert!(refused.ends_with("no upgrade here"), "{refused}");
}

#[tokio::test]
async fn refuses_to_listen_beyond_loopback() {
    let error = bind_loopback("0.0.0.0:0".parse().expect("addr")).await;
    assert!(error.is_err());
}
