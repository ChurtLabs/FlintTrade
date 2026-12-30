//! The check of this computer's internet address against the ones registered
//! with the brokers.

mod support;

use std::net::SocketAddr;

use flinttrade_host::address::AddressRoutes;
use flinttrade_host::signin::SignInRoutes;
use flinttrade_host::{Host, bind_loopback};
use flinttrade_store::Workspace;
use serde_json::{Value, json};
use support::random_secret;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

struct Computer {
    addr: SocketAddr,
    bearer: String,
    dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

/// A service that says `answer` to everyone who asks their address.
async fn service(answer: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listen");
    let url = format!("http://{}/", listener.local_addr().expect("addr"));
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut part = [0_u8; 4096];
            let _ = stream.read(&mut part).await;
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            );
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    url
}

impl Computer {
    async fn new(service: &str) -> Self {
        let dir = tempfile::tempdir().expect("dir");
        let workspace = Workspace::at(dir.path()).expect("workspace");
        let listener = bind_loopback("127.0.0.1:0".parse().expect("addr"))
            .await
            .expect("listen");
        let addr = listener.local_addr().expect("addr");
        let host = Host::alone(None)
            .with_sign_in(SignInRoutes::open(dir.path()).expect("sign-in"))
            .with_address(AddressRoutes::new(&workspace, service));
        let (shutdown, stopped) = watch::channel(false);
        tokio::spawn(host.serve(listener, stopped));
        let account = json!({
            "username": "owner", "email": "owner@example.invalid",
            "password": random_secret(), "pin": "",
        });
        let (status, made) = support::send(addr, "POST", "/v1/auth/setup", &[], &account).await;
        assert_eq!(status, 201, "{made}");
        let token = made["data"]["token"].as_str().expect("token");
        Self {
            addr,
            bearer: format!("Bearer {token}"),
            dir,
            _shutdown: shutdown,
        }
    }

    async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let headers = [("Authorization", self.bearer.as_str())];
        support::send(self.addr, method, path, &headers, body).await
    }

    async fn register(&self, broker: &str, addresses: &[&str]) -> (u16, Value) {
        let body = json!({"broker": broker, "addresses": addresses});
        self.ask("POST", "/v1/address/registered", &body).await
    }

    async fn look(&self) -> Value {
        let (status, body) = self.ask("POST", "/v1/address/look", &json!({})).await;
        assert_eq!(status, 200, "{body}");
        body
    }
}

fn state<'a>(body: &'a Value, broker: &str) -> &'a str {
    body["data"]["brokers"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["broker"] == broker))
        .and_then(|row| row["state"].as_str())
        .unwrap_or_else(|| panic!("{broker} in {body}"))
}

#[tokio::test]
async fn it_says_whether_each_broker_expects_this_address() {
    let computer = Computer::new(&service("8.8.4.4\n").await).await;
    let (status, body) = computer.ask("GET", "/v1/address", &json!({})).await;
    assert_eq!(status, 200, "{body}");
    // Nobody was asked yet.
    assert_eq!(body["data"]["current"], Value::Null);
    assert_eq!(state(&body, "upstox"), "not_told");

    let (status, body) = computer.register("upstox", &["8.8.8.8", " 8.8.4.4 "]).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(state(&body, "upstox"), "not_checked");
    computer.register("dhan", &["1.1.1.1"]).await;

    let body = computer.look().await;
    assert_eq!(body["data"]["current"], "8.8.4.4");
    assert_eq!(state(&body, "upstox"), "same");
    assert_eq!(state(&body, "dhan"), "different");
    assert_eq!(state(&body, "zerodha"), "not_told");

    // It is kept, and an empty list takes it away.
    let kept = std::fs::read_to_string(computer.dir.path().join("registered-addresses.json"));
    assert!(kept.expect("file").contains("8.8.8.8"));
    let (_, body) = computer.register("dhan", &[]).await;
    assert_eq!(state(&body, "dhan"), "not_told");
}

#[tokio::test]
async fn an_address_no_broker_could_register_is_refused() {
    let computer = Computer::new("http://127.0.0.1:9/").await;
    for wrong in ["192.168.1.4", "100.64.0.9", "127.0.0.1", "8.8.8", "::1", ""] {
        let (status, body) = computer.register("upstox", &[wrong]).await;
        assert_eq!(status, 400, "{wrong}: {body}");
    }
    let three = ["8.8.8.8", "8.8.4.4", "1.1.1.1"];
    assert_eq!(computer.register("upstox", &three).await.0, 400);
    assert_eq!(computer.register("nobody", &["8.8.8.8"]).await.0, 400);
}

#[tokio::test]
async fn an_answer_that_is_no_public_address_is_not_believed() {
    for answer in ["<html>sign in to the wifi</html>", "10.0.0.4"] {
        let computer = Computer::new(&service(answer).await).await;
        let (status, body) = computer.ask("POST", "/v1/address/look", &json!({})).await;
        assert_eq!(status, 502, "{body}");
        let (_, body) = computer.ask("GET", "/v1/address", &json!({})).await;
        assert_eq!(body["data"]["current"], Value::Null);
    }
}

#[tokio::test]
async fn only_a_signed_in_user_may_ask() {
    let computer = Computer::new("http://127.0.0.1:9/").await;
    for (method, path) in [("GET", "/v1/address"), ("POST", "/v1/address/look")] {
        let (status, _) = support::send(computer.addr, method, path, &[], &json!({})).await;
        assert_eq!(status, 401, "{method} {path}");
    }
}
