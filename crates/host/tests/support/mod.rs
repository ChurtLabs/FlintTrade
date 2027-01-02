//! What the host's route tests share: a stand-in for the
//! exchanges' and brokers' public files, and a plain client.
#![allow(dead_code, reason = "each test file uses a part")]

pub mod session;

use std::convert::Infallible;
use std::net::SocketAddr;
use std::time::Duration;

use bytes::Bytes;
use flinttrade_host::reply::{Body, full};
use http::{Request, Response};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// A fresh random secret.
pub fn random_secret() -> String {
    use std::hash::{BuildHasher, Hasher};
    (0..4)
        .map(|_| {
            format!(
                "{:016x}",
                std::collections::hash_map::RandomState::new()
                    .build_hasher()
                    .finish()
            )
        })
        .collect()
}

/// The public files, served on loopback: contracts, bans and candles. What it
/// does not have is a 404.
pub async fn public_files() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let service = service_fn(|request: Request<Incoming>| async move {
                    Ok::<_, Infallible>(answer(&request))
                });
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(stream), service)
                    .await;
            });
        }
    });
    addr
}

fn answer(request: &Request<Incoming>) -> Response<Body> {
    let path = request.uri().path();
    if path == "/files/NSE.json.gz" || path == "/files/NSE_MIS.json.gz" {
        // Upstox changed it on the day whose file is current: before 6:30 in
        // the morning in India, the day before.
        let changed = std::time::SystemTime::now() - Duration::from_secs(390 * 60);
        let mut answer = Response::new(full(Bytes::from(if path.contains("MIS") {
            packed(&json!([{"segment": "NSE_EQ", "trading_symbol": "RELIANCE"}]))
        } else {
            contract_file()
        })));
        answer.headers_mut().insert(
            "last-modified",
            httpdate::fmt_http_date(changed).parse().expect("header"),
        );
        return answer;
    }
    if path == "/files/fo_secban.csv" {
        let today =
            flinttrade_core::ist::IstDateTime::from_offset(time::OffsetDateTime::now_utc()).date();
        let month = today.month().to_string()[..3].to_uppercase();
        let list = format!(
            "Securities in Ban For Trade Date {:02}-{month}-{}: \r\n1,SAIL\r\n",
            today.day(),
            today.year()
        );
        return Response::new(full(Bytes::from(list)));
    }
    if path.starts_with("/candles/NSE_INDEX%7CNifty%2050/days/1/") {
        let day =
            |day: &str, close: f64| json!([format!("{day}T00:00:00+05:30"), 1, 2, 1, close, 0, 0]);
        let candles = [day("2026-12-29", 24_300.5), day("2026-12-22", 24_150.25)];
        let answer = json!({"status": "success", "data": {"candles": candles}});
        return Response::new(full(Bytes::from(answer.to_string())));
    }
    let mut missing = Response::new(full(Bytes::new()));
    *missing.status_mut() = http::StatusCode::NOT_FOUND;
    missing
}

/// Upstox's NSE file with one option in it.
fn contract_file() -> Vec<u8> {
    let expiry = time::macros::datetime!(2036-12-30 23:59:59 +5:30).unix_timestamp() * 1_000;
    packed(&json!([{
        "segment": "NSE_FO", "instrument_type": "CE", "underlying_symbol": "NIFTY",
        "underlying_key": "NSE_INDEX|Nifty 50",
        "expiry": expiry, "strike_price": 24500.0, "lot_size": 65, "freeze_quantity": 1800.0
    }]))
}

fn packed(rows: &Value) -> Vec<u8> {
    use std::io::Write as _;
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed
        .write_all(rows.to_string().as_bytes())
        .expect("write");
    packed.finish().expect("finish")
}

/// Sends one request and gives the status and JSON body.
pub async fn send(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &Value,
) -> (u16, Value) {
    let body = body.to_string();
    let mut text = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:5100\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        text.push_str(&format!("{name}: {value}\r\n"));
    }
    text.push_str("\r\n");
    text.push_str(&body);
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(text.as_bytes()).await.expect("write");
    let mut reply = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(60), stream.read_to_end(&mut reply)).await;
    let reply = String::from_utf8_lossy(&reply).into_owned();
    let status = reply
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let json = reply
        .split("\r\n\r\n")
        .nth(1)
        .map(|body| {
            // A chunked body: keep the JSON between the first { and last }.
            let start = body.find('{').unwrap_or(0);
            let end = body.rfind('}').map_or(body.len(), |end| end + 1);
            serde_json::from_str(&body[start..end]).unwrap_or(Value::Null)
        })
        .unwrap_or(Value::Null);
    (status, json)
}
