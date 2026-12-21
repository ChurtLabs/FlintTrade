//! The SDK transport against a stub HTTP server on loopback: the request
//! line, headers and body it sends, and the answer it reads. No request
//! leaves the machine.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread;

use flinttrade_brokers::AccessToken;
use flinttrade_brokers::transport::{Method, Request, Transport};
use flinttrade_brokers::upstox::SdkTransport;
use upstox_client::apis::configuration::Configuration;

/// Accepts one connection, returns what it read, and answers `reply`.
fn stub(reply: &'static str) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut head = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                length = value.trim().parse().unwrap();
            }
            head.push_str(&line);
            if line == "\r\n" {
                break;
            }
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        head.push_str(&String::from_utf8(body).unwrap());
        let mut stream = stream;
        stream.write_all(reply.as_bytes()).unwrap();
        head
    });
    (base, handle)
}

fn transport(base: String) -> SdkTransport {
    let mut configuration = Configuration::new();
    configuration.base_path = base;
    configuration.client = reqwest::Client::builder().no_proxy().build().unwrap();
    configuration.oauth_access_token = Some("never-sent".to_owned());
    SdkTransport::new(configuration)
}

#[test]
fn sends_the_exact_body_with_the_sessions_token() {
    let reply = "HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: 17\r\nconnection: close\r\n\r\n{\"status\":\"err\"}\n";
    let (base, server) = stub(reply);
    let transport = transport(base);
    let request = Request {
        method: Method::Post,
        path: "/v2/order/place",
        query: vec![("order_id", "25 01".to_owned())],
        body: Some("{\"price\":101.05}".to_owned()),
    };
    let token = AccessToken::new("made-up-token".to_owned());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let response = runtime.block_on(transport.send(&token, &request)).unwrap();
    let seen = server.join().unwrap();
    assert_eq!(response.status, 400);
    assert_eq!(response.reason, "Bad Request");
    assert_eq!(response.body, "{\"status\":\"err\"}\n");
    let lower = seen.to_ascii_lowercase();
    assert!(
        seen.starts_with("POST /v2/order/place?order_id=25%2001 HTTP/1.1\r\n"),
        "{seen}"
    );
    assert!(
        lower.contains("authorization: bearer made-up-token\r\n"),
        "{seen}"
    );
    assert!(!seen.contains("never-sent"), "{seen}");
    assert!(
        lower.contains("content-type: application/json\r\n"),
        "{seen}"
    );
    assert!(lower.contains("x-upstox-sdk-language: rust\r\n"), "{seen}");
    assert!(seen.ends_with("\r\n\r\n{\"price\":101.05}"), "{seen}");
}

#[test]
fn the_sandbox_refuses_a_path_it_does_not_serve() {
    let mut configuration = upstox_client::upstox::sandbox_client("x");
    configuration.client = reqwest::Client::builder().no_proxy().build().unwrap();
    let transport = SdkTransport::new(configuration);
    let request = Request {
        method: Method::Get,
        path: "/v2/portfolio/short-term-positions",
        query: Vec::new(),
        body: None,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let refused = runtime.block_on(transport.send(&AccessToken::new("t".to_owned()), &request));
    assert_eq!(refused.map_err(|e| e.code()), Err("transport_refused"));
}
