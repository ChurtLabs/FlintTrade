//! A stand-in broker on loopback, shared by the account tests.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use rust_decimal::Decimal;

/// Answers each request in turn with the next `(status, body)`, keeping what
/// it was sent.
pub struct StandIn {
    pub base: String,
    seen: Arc<Mutex<Vec<String>>>,
}

pub fn stand_in(answers: &[(u16, &str)]) -> StandIn {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut answers: VecDeque<(u16, String)> =
        answers.iter().map(|(s, b)| (*s, (*b).to_owned())).collect();
    let kept = Arc::clone(&seen);
    thread::spawn(move || {
        while let Some((status, body)) = answers.pop_front() {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("line");
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().expect("length");
                }
                head.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut sent = vec![0; length];
            reader.read_exact(&mut sent).expect("body");
            head.push_str(&String::from_utf8(sent).expect("text"));
            kept.lock().expect("seen").push(head);
            write!(
                stream,
                "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .expect("answer");
        }
    });
    StandIn { base, seen }
}

impl StandIn {
    pub fn sent(&self) -> Vec<String> {
        self.seen.lock().expect("seen").clone()
    }
}

pub fn run<T>(work: impl Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
        .block_on(work)
}

#[allow(dead_code, reason = "each test file uses a part")]
pub fn number(text: &str) -> Decimal {
    text.parse().expect("number")
}
