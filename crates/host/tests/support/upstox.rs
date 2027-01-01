//! A local server that stands in for Upstox's REST API, and for the part of
//! Delta Exchange's that is open to anyone, and a host that asks it with an
//! account that can be signed in.

#![allow(dead_code, reason = "each test uses its own part")]

use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use flinttrade_host::link::{AccessToken, AccountRef, FeedCredential};
use flinttrade_host::{Host, bind_loopback};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;

use crate::feed::*;
use crate::support::send;
use crate::support::session::{session, signed_in_workspace};

/// What is answered only when no sign-in is sent: Delta Exchange's, and
/// Upstox's candles of what still trades.
const OPEN: [&str; 2] = ["/v2/history/candles", "/v3/historical-candle/"];

/// What the stand-in was asked, and what it answers by the start of the path.
#[derive(Default)]
struct Upstox {
    asked: Mutex<Vec<String>>,
    answers: Mutex<Vec<(String, u16, String)>>,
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
            let path = ask.split(' ').nth(1).unwrap_or_default().to_owned();
            let bare = !ask.to_lowercase().contains("\r\nauthorization:");
            let allowed = if OPEN.iter().any(|open| path.starts_with(open)) {
                bare
            } else {
                ask.contains(&format!("Bearer {TOKEN}"))
            };
            let answers = serving.answers.lock().expect("answers").clone();
            let (status, body) = answers
                .into_iter()
                .find(|(start, ..)| path.starts_with(start.as_str()))
                .filter(|_| allowed)
                .map_or((401, String::new()), |(_, status, body)| (status, body));
            serving.asked.lock().expect("asked").push(path);
            let reply = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    (addr, upstox)
}

/// A running host and the Upstox it asks.
pub struct Running {
    addr: SocketAddr,
    upstox: Arc<Upstox>,
    rig: Rig,
    /// The workspace.
    pub dir: tempfile::TempDir,
    _shutdown: watch::Sender<bool>,
}

impl Running {
    /// The host `with` adds routes to, given Upstox's address, at 10:30 on
    /// Friday 18 December 2026.
    pub async fn start(with: impl FnOnce(Host, &str, &Rig, &Path) -> Host) -> Self {
        let dir = signed_in_workspace();
        let rig = rig();
        rig.clock.set(trading());
        let (address, upstox) = upstox().await;
        let host = Host::new(None, SocketAddr::from(([127, 0, 0, 1], 9)));
        let host = with(host, &format!("http://{address}"), &rig, dir.path());
        let listener = bind_loopback(SocketAddr::from(([127, 0, 0, 1], 0)))
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (shutdown, receiver) = watch::channel(false);
        tokio::spawn(host.serve(listener, receiver));
        Self {
            addr,
            upstox,
            rig,
            dir,
            _shutdown: shutdown,
        }
    }

    /// The host's answer to a signed-in session.
    pub async fn get(&self, path: &str) -> (u16, Value) {
        self.ask("GET", path, &json!({})).await
    }

    /// The same, with `body`.
    pub async fn ask(&self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, method, path, &headers, body).await
    }

    /// The same, for what is sent.
    pub async fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        let bearer = format!("Bearer {}", session("practice", false, "desk"));
        let headers = [("Authorization", bearer.as_str())];
        send(self.addr, "POST", path, &headers, body).await
    }

    /// Sets Upstox's answer to the asks whose path starts with `start`.
    pub fn set(&self, start: &str, status: u16, data: &Value) {
        self.set_text(
            start,
            status,
            json!({"status": "success", "data": data}).to_string(),
        );
    }

    /// The same, with the answer as it is sent.
    pub fn set_text(&self, start: &str, status: u16, body: String) {
        let mut answers = self.upstox.answers.lock().expect("answers");
        answers.retain(|(held, ..)| held != start);
        answers.push((start.to_owned(), status, body));
    }

    /// The paths Upstox was asked for since the last time.
    pub fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.upstox.asked.lock().expect("asked"))
    }

    /// Signs the account `upstox/main` in.
    pub async fn sign_in(&self) {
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
