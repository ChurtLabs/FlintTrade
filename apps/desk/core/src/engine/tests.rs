//! The client against a fake engine on 127.0.0.1: a listener in a thread
//! that answers each connection from a script with the bodies recorded from
//! the real routes, and keeps every request it saw. Nothing here reaches
//! beyond this computer.

use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::risk_notice::DATE;
use flinttrade_view::engine::{Ai, Condition, DecisionLink, Traded};
use serde_json::Value;

use super::client::{
    AccountId, Change, Client, Kept, KillAnswer, LimitsChange, LinkError, Listed, Lookup,
    NewAccount, Part, Session, SetupError, SignInError,
};
use super::http::{Address, Limits};
use super::mode_step::StepError;
use crate::live_check::{LiveCheck, Word};

use super::{LinkState, now_ist, state_without_session};

/// A recorded answer from `crates/view/tests/vectors/engine/`.
fn vector(name: &str) -> (u16, String) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/view/tests/vectors/engine")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(&path).expect("vector");
    let value: Value = serde_json::from_str(&text).expect("json");
    let status = u16::try_from(value["status"].as_u64().expect("status")).expect("u16");
    (status, value["body"].to_string())
}

/// How the fake engine answers one connection.
enum Reply {
    /// With this status and body, sized.
    Sized(u16, String),
    /// With this status and body, chunked in small pieces.
    Chunked(u16, String),
    /// Closes without a word.
    Hang,
    /// Reads the request and says nothing until the client gives up.
    Silent,
    /// Raw bytes.
    Raw(Vec<u8>),
    /// Raw bytes, then nothing until the client gives up.
    Stall(Vec<u8>),
}

fn recorded(name: &str) -> Reply {
    let (status, body) = vector(name);
    Reply::Sized(status, body)
}

struct Fake {
    address: Address,
    seen: Arc<Mutex<Vec<String>>>,
    connections: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl Fake {
    /// Answers one connection per reply, in order, then stops listening.
    fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = Address::from_socket(listener.local_addr().expect("addr")).expect("loopback");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let thread = {
            let seen = Arc::clone(&seen);
            let connections = Arc::clone(&connections);
            std::thread::spawn(move || {
                for reply in replies {
                    let Ok((mut stream, _)) = listener.accept() else {
                        return;
                    };
                    connections.fetch_add(1, Ordering::SeqCst);
                    if matches!(reply, Reply::Hang) {
                        continue;
                    }
                    let request = read_request(&mut stream);
                    seen.lock().expect("seen").push(request);
                    answer(&mut stream, reply);
                }
                // Anything after the script is counted and closed, so a
                // retry would show.
                listener.set_nonblocking(true).expect("nonblocking");
                std::thread::sleep(Duration::from_millis(200));
                while listener.accept().is_ok() {
                    connections.fetch_add(1, Ordering::SeqCst);
                }
            })
        };
        Self {
            address,
            seen,
            connections,
            thread: Some(thread),
        }
    }

    fn client(&self) -> Client {
        Client::with_limits(
            self.address,
            Limits {
                connect: Duration::from_millis(500),
                total: Duration::from_millis(800),
                body: 64 * 1024,
            },
        )
    }

    /// Waits for the script to finish and gives back every request seen and
    /// the number of connections.
    fn finish(mut self) -> (Vec<String>, usize) {
        if let Some(thread) = self.thread.take() {
            thread.join().expect("fake engine");
        }
        let seen = self.seen.lock().expect("seen").clone();
        (seen, self.connections.load(Ordering::SeqCst))
    }
}

fn read_request(stream: &mut TcpStream) -> String {
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..end]).to_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|n| n.trim().parse::<usize>().ok())
                .unwrap_or(0);
            if raw.len() >= end + 4 + length {
                break;
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
        }
    }
    String::from_utf8_lossy(&raw).into_owned()
}

fn answer(stream: &mut TcpStream, reply: Reply) {
    let bytes = match reply {
        Reply::Sized(status, body) => format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes(),
        Reply::Chunked(status, body) => {
            let mut out = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n"
            )
            .into_bytes();
            for piece in body.as_bytes().chunks(37) {
                out.extend_from_slice(format!("{:x}\r\n", piece.len()).as_bytes());
                out.extend_from_slice(piece);
                out.extend_from_slice(b"\r\n");
            }
            out.extend_from_slice(b"0\r\n\r\n");
            out
        }
        Reply::Silent => {
            std::thread::sleep(Duration::from_millis(1500));
            return;
        }
        Reply::Raw(bytes) => bytes,
        Reply::Stall(bytes) => {
            let _ = stream.write_all(&bytes);
            std::thread::sleep(Duration::from_millis(1000));
            return;
        }
        Reply::Hang => return,
    };
    let _ = stream.write_all(&bytes);
}

/// The session in the recorded sign-in answer.
fn recorded_session() -> Session {
    let (_, body) = vector("sign_in");
    let value: Value = serde_json::from_str(&body).expect("json");
    Session::for_tests(value["data"]["token"].as_str().expect("session"))
}

/// A typed password with a quote and a backslash in it, so the sign-in
/// body's escaping is tested. Built, not written out.
fn typed_phrase() -> Vec<u8> {
    let mut typed: Vec<u8> = (b'a'..=b'f').collect();
    typed.extend_from_slice(b"\"\\ ");
    typed.extend_from_slice("₹".as_bytes());
    typed
}

#[test]
fn nothing_listening_reads_as_not_running() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = Address::from_socket(listener.local_addr().expect("addr")).expect("loopback");
    drop(listener);
    let client = Client::new(address);
    assert_eq!(client.status(), Err(LinkError::NotRunning));
    assert_eq!(
        client.sign_in(&typed_phrase(), None).map(|_| ()),
        Err(SignInError::NotRunning)
    );
    assert_eq!(
        client.health(&recorded_session()),
        Err(LinkError::NotRunning)
    );
}

#[test]
fn the_host_without_flask_reads_as_not_running() {
    let fake = Fake::start(vec![Reply::Sized(
        502,
        "{\"message\":\"Backend unavailable\",\"status\":\"error\"}".into(),
    )]);
    assert_eq!(fake.client().status(), Err(LinkError::NotRunning));
    let (_, connections) = fake.finish();
    assert_eq!(connections, 1);
}

#[test]
fn the_sign_in_state_is_read_without_a_session() {
    let fake = Fake::start(vec![recorded("alive"), recorded("auth_status")]);
    let status = fake.client().status().expect("status");
    assert!(status.is_setup && !status.is_locked && !status.totp_enabled);
    let (seen, _) = fake.finish();
    assert_eq!(seen.len(), 2);
    assert!(seen[0].starts_with("GET /healthz HTTP/1.1\r\n"));
    assert!(seen[1].starts_with("GET /v1/auth/status HTTP/1.1\r\n"));
    for request in &seen {
        assert!(
            !request.to_lowercase().contains("authorization"),
            "{request}"
        );
    }
}

#[test]
fn signing_in_sends_the_same_request_as_the_terminal() {
    let fake = Fake::start(vec![recorded("sign_in")]);
    let session = fake
        .client()
        .sign_in(&typed_phrase(), Some(b"123456"))
        .expect("signed in");
    assert_eq!(session.username.as_deref(), Some("recorder"));
    assert_eq!(
        session
            .expires
            .map(flinttrade_view::system::moment_words)
            .as_deref(),
        Some("17 Dec 2026, 08:00:00 IST")
    );
    // The session never reaches a log line.
    let debug = format!("{session:?}");
    assert!(!debug.contains("recorded-session"), "{debug}");
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 1);
    let request = &seen[0];
    assert!(request.starts_with("POST /v1/auth/login HTTP/1.1\r\n"));
    assert!(request.contains("Content-Type: application/json\r\n"));
    let body = request.split("\r\n\r\n").nth(1).expect("body");
    let sent: Value = serde_json::from_str(body).expect("JSON body");
    assert_eq!(
        sent["password"].as_str().map(str::as_bytes),
        Some(typed_phrase().as_slice())
    );
    assert_eq!(sent["totp_code"], "123456");
    assert_eq!(sent.as_object().map(serde_json::Map::len), Some(2));
}

#[test]
fn sign_in_refusals_are_told_apart() {
    let fake = Fake::start(vec![
        recorded("sign_in_refused"),
        Reply::Sized(429, "{\"status\":\"error\"}".into()),
        Reply::Sized(423, "{\"status\":\"error\"}".into()),
        Reply::Sized(409, "{\"status\":\"error\"}".into()),
    ]);
    let client = fake.client();
    let typed = typed_phrase();
    assert_eq!(
        client.sign_in(&typed, None).map(|_| ()),
        Err(SignInError::Wrong)
    );
    assert_eq!(
        client.sign_in(&typed, None).map(|_| ()),
        Err(SignInError::TooManyTries)
    );
    assert_eq!(
        client.sign_in(&typed, None).map(|_| ()),
        Err(SignInError::Locked)
    );
    assert_eq!(
        client.sign_in(&typed, None).map(|_| ()),
        Err(SignInError::Paused)
    );
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 4, "one request per try, never repeated");
    // Without an authenticator the code is not sent.
    assert!(!seen[0].contains("totp_code"));
}

#[test]
fn the_snapshot_reads_four_routes_with_the_session() {
    let (_, health) = vector("health");
    let fake = Fake::start(vec![
        // The host may pass Flask's answer on chunked.
        Reply::Chunked(503, health),
        recorded("latency"),
        recorded("action_log"),
        recorded("audit_events"),
    ]);
    let session = recorded_session();
    let snapshot = fake
        .client()
        .snapshot(&session, now_ist())
        .expect("snapshot");
    assert_eq!(snapshot.health.status, Condition::Degraded);
    let Part::Read(latency) = &snapshot.latency else {
        panic!("latency: {:?}", snapshot.latency);
    };
    assert_eq!(latency.len(), 2);
    let Part::Read(actions) = &snapshot.actions else {
        panic!("actions");
    };
    assert_eq!(actions.entries.len(), 4);
    let Part::Read(audit) = &snapshot.audit else {
        panic!("audit");
    };
    assert_eq!(audit.logs.len(), 4);
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 4);
    let paths: Vec<&str> = seen
        .iter()
        .map(|r| r.lines().next().unwrap_or_default())
        .collect();
    assert_eq!(
        paths,
        vec![
            "GET /api/v1/health HTTP/1.1",
            "GET /api/v1/latency/stats HTTP/1.1",
            "GET /v1/audit/log?per_page=10 HTTP/1.1",
            "GET /v1/audit/events?limit=10 HTTP/1.1",
        ],
        "reads only, nothing written"
    );
    for request in &seen {
        assert!(
            request.contains("\r\nAuthorization: Bearer recorded-session\r\n"),
            "{request}"
        );
    }
}

#[test]
fn parts_the_session_may_not_read_are_marked() {
    let fake = Fake::start(vec![
        recorded("health"),
        recorded("latency_empty"),
        Reply::Sized(
            403,
            "{\"status\":\"error\",\"message\":\"Forbidden\"}".into(),
        ),
        Reply::Sized(
            503,
            "{\"status\":\"error\",\"message\":\"Audit log not initialised\"}".into(),
        ),
    ]);
    let snapshot = fake
        .client()
        .snapshot(&recorded_session(), now_ist())
        .expect("snapshot");
    assert_eq!(snapshot.latency, Part::Read(Default::default()));
    assert_eq!(snapshot.actions, Part::NotAllowed);
    assert_eq!(snapshot.audit, Part::NotOpen);
    fake.finish();
}

#[test]
fn an_ended_session_stops_the_read() {
    let fake = Fake::start(vec![recorded("session_ended")]);
    assert_eq!(
        fake.client().snapshot(&recorded_session(), now_ist()),
        Err(LinkError::SessionEnded)
    );
    let (_, connections) = fake.finish();
    assert_eq!(
        connections, 1,
        "nothing more is asked once the session ends"
    );
}

#[test]
fn signing_out_retires_the_session() {
    let fake = Fake::start(vec![recorded("sign_out"), recorded("session_ended")]);
    let client = fake.client();
    let session = recorded_session();
    assert_eq!(client.sign_out(&session), Ok(()));
    assert_eq!(client.sign_out(&session), Err(LinkError::SessionEnded));
    let (seen, _) = fake.finish();
    assert!(seen[0].starts_with("POST /v1/auth/logout HTTP/1.1\r\n"));
    assert!(seen[0].contains("Content-Length: 0\r\n"));
}

#[test]
fn a_silent_engine_times_out_once_and_is_not_asked_again() {
    let fake = Fake::start(vec![Reply::Silent]);
    let result = fake.client().health(&recorded_session());
    assert!(
        matches!(result, Err(LinkError::Unreadable(ref why)) if why.contains("in time")),
        "{result:?}"
    );
    let (_, connections) = fake.finish();
    assert_eq!(connections, 1, "no retry");
}

#[test]
fn a_dropped_connection_is_not_retried() {
    let fake = Fake::start(vec![Reply::Hang]);
    let result = fake.client().sign_in(&typed_phrase(), None);
    assert!(matches!(result, Err(SignInError::Failed(_))), "{result:?}");
    let (_, connections) = fake.finish();
    assert_eq!(connections, 1, "a sign-in is never sent twice");
}

#[test]
fn odd_answers_are_unreadable_not_trusted() {
    let fake = Fake::start(vec![
        Reply::Raw(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello".to_vec()),
        Reply::Raw(b"HTTP/1.1 200 OK\r\nContent-Length: 999999\r\n\r\n".to_vec()),
        Reply::Raw(b"garbage\r\n\r\n".to_vec()),
        Reply::Sized(418, "{}".into()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    for _ in 0..4 {
        assert!(matches!(
            client.health(&session),
            Err(LinkError::Unreadable(_))
        ));
    }
    fake.finish();
}

#[test]
fn the_public_status_decides_what_the_section_offers() {
    let (_, body) = vector("auth_status");
    let answer: flinttrade_view::engine::Answer<flinttrade_view::engine::AuthStatus> =
        serde_json::from_str(&body).expect("status");
    let ready = answer.data;
    assert_eq!(
        state_without_session(&Ok(ready.clone()), false),
        LinkState::SignedOut
    );
    assert_eq!(
        state_without_session(&Ok(ready.clone()), true),
        LinkState::SessionEnded
    );
    let locked = flinttrade_view::engine::AuthStatus {
        is_locked: true,
        ..ready.clone()
    };
    assert_eq!(
        state_without_session(&Ok(locked), false),
        LinkState::AccountLocked
    );
    let (_, body) = vector("auth_status_new");
    let fresh: flinttrade_view::engine::Answer<flinttrade_view::engine::AuthStatus> =
        serde_json::from_str(&body).expect("status");
    assert_eq!(
        state_without_session(&Ok(fresh.data), false),
        LinkState::NotSetUp
    );
    let paused = flinttrade_view::engine::AuthStatus {
        migration_blocked: Some("held".into()),
        ..ready
    };
    assert_eq!(state_without_session(&Ok(paused), false), LinkState::Paused);
    assert_eq!(
        state_without_session(&Err(LinkError::NotRunning), true),
        LinkState::NotRunning
    );
    assert_eq!(
        state_without_session(&Err(LinkError::Unreadable("x".into())), false),
        LinkState::Unreadable
    );
}

#[test]
fn the_journal_reads_fills_and_the_days_note_with_the_session() {
    let fake = Fake::start(vec![
        recorded("journal_fills"),
        recorded("journal_note"),
        recorded("journal_fills_empty"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let start = time::macros::date!(2026 - 12 - 14);
    let end = time::macros::date!(2026 - 12 - 16);
    let Ok(Part::Read(page)) = client.journal(&session, Traded::Practice, start, end, None) else {
        panic!("journal");
    };
    assert_eq!((page.trades.len(), page.total), (9, 9));
    let Ok(Part::Read(note)) = client.note(&session, end) else {
        panic!("note");
    };
    assert!(note.content.starts_with("Waited for the opening range"));
    let Ok(Part::Read(page)) =
        client.journal(&session, Traded::Practice, start, end, Some("Breakout"))
    else {
        panic!("journal");
    };
    assert!(page.trades.is_empty());
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 3);
    let lines: Vec<&str> = seen
        .iter()
        .map(|r| r.lines().next().unwrap_or_default())
        .collect();
    assert_eq!(
        lines,
        vec![
            "GET /api/v1/trades/journal?mode=practice&start_date=2026-12-14&end_date=2026-12-16&limit=1000 HTTP/1.1",
            "GET /api/v1/journal/notes/2026-12-16 HTTP/1.1",
            "GET /api/v1/trades/journal?mode=practice&start_date=2026-12-14&end_date=2026-12-16&limit=1000&strategy=Breakout HTTP/1.1",
        ]
    );
    let (_, body) = vector("sign_in");
    let value: Value = serde_json::from_str(&body).expect("json");
    let bearer = value["data"]["token"].as_str().expect("session");
    assert!(
        seen.iter()
            .all(|r| r.contains(&format!("Authorization: Bearer {bearer}")))
    );
}

#[test]
fn practice_fills_are_never_taken_for_the_brokers() {
    // An engine that does not know the brokers' trades sends its own.
    let fake = Fake::start(vec![recorded("journal_fills")]);
    let day = time::macros::date!(2026 - 12 - 16);
    let answer = fake
        .client()
        .journal(&recorded_session(), Traded::AtBrokers, day, day, None);
    assert_eq!(answer, Ok(Part::NotOpen));
    let (seen, _) = fake.finish();
    assert!(seen[0].starts_with("GET /api/v1/trades/journal?mode=live&"));
}

#[test]
fn saving_the_note_puts_only_the_text() {
    let fake = Fake::start(vec![recorded("journal_note_saved")]);
    let day = time::macros::date!(2026 - 12 - 16);
    let typed = "Kept the stop. \"Half size\" after two losses.\n₹ noted";
    let Ok(Part::Read(saved)) = fake.client().save_note(&recorded_session(), day, typed) else {
        panic!("save");
    };
    assert_eq!(saved.date, "2026-12-16");
    let (seen, _) = fake.finish();
    let request = &seen[0];
    assert!(request.starts_with("PUT /api/v1/journal/notes/2026-12-16 HTTP/1.1"));
    assert!(request.contains("Content-Type: application/json"));
    let body = request.split("\r\n\r\n").nth(1).expect("body");
    let sent: Value = serde_json::from_str(body).expect("json body");
    assert_eq!(sent, serde_json::json!({ "content": typed }));
}

/// The limits as the Rust order routes answer them.
fn limits_page(lots: u32) -> String {
    serde_json::json!({"status": "success", "data": {
        "limits": {"lots_per_order": lots, "loss_pause_pct": "3"},
        "changed_ms": null,
        "ranges": {
            "lots_per_order": {"label": "Lots per order", "least": "1", "most": "500", "whole": true},
            "loss_pause_pct": {"label": "The daily loss that pauses entries", "least": "0.1", "most": "50", "whole": false},
        },
        "practice_day": {"opening": "1000000.00", "pnl": "-120.50", "pauses_at_loss": "30000.00",
            "closes_at_loss": "50000.00", "paused": false, "closed": false},
    }})
    .to_string()
}

#[test]
fn the_order_limits_are_read_and_changed_with_the_pin() {
    let fake = Fake::start(vec![
        Reply::Sized(200, limits_page(5)),
        Reply::Sized(200, limits_page(3)),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let Ok(Some(Part::Read(page))) = client.order_limits(&session) else {
        panic!("limits");
    };
    assert_eq!(page.limits["lots_per_order"].0, Decimal::from(5));
    assert_eq!(page.ranges["loss_pause_pct"].least, Decimal::new(1, 1));
    assert_eq!(page.practice_day.pnl, Decimal::new(-12_050, 2));
    let changes = [("lots_per_order".to_owned(), "3".to_owned())];
    let changed = client.change_order_limits(&session, b"4821", &changes);
    let Ok(LimitsChange::Saved(page)) = changed else {
        panic!("saved: {changed:?}");
    };
    assert_eq!(page.limits["lots_per_order"].0, Decimal::from(3));
    let (seen, _) = fake.finish();
    assert!(seen[0].starts_with("GET /api/v1/safety/limits HTTP/1.1"));
    assert!(seen[1].starts_with("PUT /api/v1/safety/limits HTTP/1.1"));
    let body = seen[1].split("\r\n\r\n").nth(1).expect("body");
    let sent: Value = serde_json::from_str(body).expect("json body");
    assert_eq!(
        sent,
        serde_json::json!({"pin": "4821", "limits": {"lots_per_order": "3"}})
    );
}

#[test]
fn an_account_is_paused_without_the_pin_and_let_in_again_with_it() {
    let fake = Fake::start(vec![
        Reply::Sized(200, limits_page(5)),
        Reply::Sized(200, limits_page(5)),
    ]);
    let client = fake.client();
    let session = recorded_session();
    for pin in [None, Some(b"4821".as_slice())] {
        let changed = client.pause_account(&session, "upstox:AB12", pin);
        assert!(matches!(changed, Ok(LimitsChange::Saved(_))), "{changed:?}");
    }
    let (seen, _) = fake.finish();
    let sent = |n: usize| -> Value {
        assert!(seen[n].starts_with("PUT /api/v1/safety/account-pauses HTTP/1.1"));
        let body = seen[n].split("\r\n\r\n").nth(1).expect("body");
        serde_json::from_str(body).expect("json body")
    };
    assert_eq!(
        sent(0),
        serde_json::json!({"account": "upstox:AB12", "paused": true})
    );
    assert_eq!(
        sent(1),
        serde_json::json!({"account": "upstox:AB12", "paused": false, "pin": "4821"})
    );
}

#[test]
fn the_kill_switch_is_read_pressed_and_turned_off() {
    let page = r#"{"status":"success","data":{"is_active":true,"readable":true,"closing":true,
        "reason":"x","pressed_ms":1,"practice":{"positions":1,"orders":2},"reset_needs":"pin"}}"#;
    let partial = r#"{"status":"partial","message":"Some are open.","data":{}}"#;
    let wrong = r#"{"status":"error","code":"pin_wrong","message":"Not changed. Wrong PIN."}"#;
    let fake = Fake::start(vec![
        Reply::Sized(405, "{}".to_owned()),
        Reply::Sized(200, page.to_owned()),
        Reply::Sized(207, partial.to_owned()),
        Reply::Sized(401, wrong.to_owned()),
        recorded("session_ended"),
        Reply::Sized(200, r#"{"status":"success","message":"Off."}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    // An engine on the old order routes has no such read.
    assert_eq!(client.kill_switch(&session), Ok(None));
    let Ok(Some(Part::Read(page))) = client.kill_switch(&session) else {
        panic!("kill switch");
    };
    assert!(page.is_active && page.closing);
    assert_eq!(page.practice.map(|left| left.orders), Some(2));
    assert_eq!(
        client.press_kill_switch(&session, true),
        Ok(KillAnswer::Done(Some("Some are open.".to_owned())))
    );
    let off = || client.turn_off_kill_switch(&session, b"4821", false);
    assert_eq!(
        off(),
        Ok(KillAnswer::Refused(Some(
            "Not changed. Wrong PIN.".to_owned()
        )))
    );
    assert_eq!(off(), Err(LinkError::SessionEnded));
    // From Live, with something maybe open there.
    assert!(matches!(
        client.turn_off_kill_switch(&session, b"", true),
        Ok(KillAnswer::Done(_))
    ));
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 6, "nothing retried");
    assert!(seen[5].ends_with(
        r#"{"pin":"","confirm_incomplete":true,"confirmation":"RESET WITH OPEN EXPOSURE"}"#
    ));
    assert!(seen[2].starts_with("POST /api/v1/safety/kill-switch HTTP/1.1"));
    assert!(seen[2].contains(r#""action":"close""#));
    assert!(seen[3].starts_with("DELETE /api/v1/safety/kill-switch HTTP/1.1"));
    assert!(seen[3].ends_with(r#"{"pin":"4821"}"#));
}

#[test]
fn ais_live_permission_is_read_given_and_ended() {
    let given = r#"{"status":"success","data":{"permission":{"ai":"codex","broker":"upstox",
        "account_id":"A1","until":"2026-12-31","given_ms":1,"in_force":true},
        "today":"2026-12-28","latest":"2027-01-27"}}"#;
    let none = r#"{"status":"success","data":{"permission":null,"today":"2026-12-28",
        "latest":"2027-01-27"}}"#;
    let wrong = r#"{"status":"error","code":"pin_wrong","message":"Not changed. Wrong PIN."}"#;
    let fake = Fake::start(vec![
        Reply::Sized(404, "{}".to_owned()),
        Reply::Sized(200, none.to_owned()),
        Reply::Sized(401, wrong.to_owned()),
        Reply::Sized(200, given.to_owned()),
        Reply::Sized(200, none.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    // An engine on the old order routes has none.
    assert_eq!(client.ai_permission(&session), Ok(None));
    let Ok(Some(Part::Read(page))) = client.ai_permission(&session) else {
        panic!("permission");
    };
    assert_eq!(page.permission, None);
    let until = time::macros::date!(2026 - 12 - 31);
    let give = || client.give_ai_permission(&session, b"4821", Ai::Codex, ("upstox", "A1"), until);
    assert_eq!(
        give(),
        Ok(Change::Refused(Some("Not changed. Wrong PIN.".to_owned())))
    );
    let Ok(Change::Saved(page)) = give() else {
        panic!("given");
    };
    let permission = page.permission.expect("given");
    assert_eq!((permission.ai, permission.until), (Ai::Codex, until));
    let Ok(Change::Saved(page)) = client.end_ai_permission(&session) else {
        panic!("ended");
    };
    assert_eq!(page.permission, None);
    let (seen, _) = fake.finish();
    assert!(seen[3].starts_with("PUT /api/v1/safety/ai-permission HTTP/1.1"));
    let body = seen[3].split("\r\n\r\n").nth(1).expect("body");
    assert_eq!(
        serde_json::from_str::<Value>(body).expect("json body"),
        serde_json::json!({"pin": "4821", "ai": "codex", "broker": "upstox",
            "account_id": "A1", "until": "2026-12-31"})
    );
    assert!(seen[4].starts_with("DELETE /api/v1/safety/ai-permission HTTP/1.1"));
}

#[test]
fn a_refused_limit_change_is_told_apart_from_an_ended_session() {
    let wrong = r#"{"status":"error","code":"pin_wrong","message":"Not changed. Wrong PIN."}"#;
    let fake = Fake::start(vec![
        Reply::Sized(404, r#"{"status":"error"}"#.to_owned()),
        Reply::Sized(401, wrong.to_owned()),
        recorded("session_ended"),
        Reply::Sized(503, "not json".to_owned()),
        Reply::Sized(503, r#"{"code":"order_limits_unavailable"}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let changes = [("lots_per_order".to_owned(), "3".to_owned())];
    let change = || client.change_order_limits(&session, b"1", &changes);
    // An engine on the old order routes keeps no limits.
    assert_eq!(client.order_limits(&session), Ok(None));
    assert_eq!(
        change(),
        Ok(LimitsChange::Refused(Some(
            "Not changed. Wrong PIN.".to_owned()
        )))
    );
    assert_eq!(change(), Err(LinkError::SessionEnded));
    assert_eq!(change(), Ok(LimitsChange::Refused(None)));
    // One that keeps them and can't read them says so.
    assert_eq!(client.order_limits(&session), Ok(Some(Part::NotOpen)));
    let (_, connections) = fake.finish();
    assert_eq!(connections, 5, "nothing retried");
}

#[test]
fn journal_refusals_are_told_apart() {
    let fake = Fake::start(vec![
        // The route answers 200 with an error status when its store is
        // not open.
        Reply::Sized(200, r#"{"status":"error","message":"not open"}"#.to_owned()),
        Reply::Sized(503, r#"{"status":"error"}"#.to_owned()),
        recorded("session_ended"),
        recorded("journal_note_bad_date"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let day = time::macros::date!(2026 - 12 - 16);
    assert_eq!(
        client.journal(&session, Traded::Practice, day, day, None),
        Ok(Part::NotOpen)
    );
    assert_eq!(client.note(&session, day), Ok(Part::NotOpen));
    assert_eq!(
        client.save_note(&session, day, "x"),
        Err(LinkError::SessionEnded)
    );
    assert!(matches!(
        client.note(&session, day),
        Err(LinkError::Unreadable(_))
    ));
    let (_, connections) = fake.finish();
    assert_eq!(connections, 4, "nothing retried");
}

#[test]
fn the_brokers_section_reads_four_routes_and_writes_nothing() {
    let fake = Fake::start(vec![
        recorded("broker_catalogue"),
        recorded("broker_accounts"),
        recorded("account_status"),
        recorded("rate_limits"),
    ]);
    let snapshot = fake
        .client()
        .brokers(&recorded_session(), now_ist())
        .expect("brokers");
    let Part::Read(catalogue) = &snapshot.catalogue else {
        panic!("catalogue: {:?}", snapshot.catalogue);
    };
    assert_eq!(catalogue.brokers.len(), 6);
    let Part::Read(accounts) = &snapshot.accounts else {
        panic!("accounts");
    };
    assert_eq!(accounts.accounts.len(), 5);
    let Part::Read(status) = &snapshot.status else {
        panic!("status");
    };
    assert_eq!(status.summary.total, 5);
    let Part::Read(limits) = &snapshot.limits else {
        panic!("limits");
    };
    assert_eq!(limits.limits.len(), 2);
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 4);
    let lines: Vec<&str> = seen
        .iter()
        .map(|r| r.lines().next().unwrap_or_default())
        .collect();
    assert_eq!(
        lines,
        vec![
            "GET /api/v1/native/brokers HTTP/1.1",
            "GET /api/v1/native/accounts HTTP/1.1",
            "GET /api/v1/accounts/status HTTP/1.1",
            "GET /v1/rate-limits HTTP/1.1",
        ],
        "reads only, nothing written"
    );
    for request in &seen {
        assert!(
            request.contains("\r\nAuthorization: Bearer recorded-session\r\n"),
            "{request}"
        );
        assert!(!request.contains("Content-Length: "), "no body sent");
    }
}

#[test]
fn a_closed_vault_and_no_limiter_read_as_such() {
    let fake = Fake::start(vec![
        recorded("broker_catalogue"),
        recorded("broker_accounts_no_vault"),
        recorded("account_status_empty"),
        recorded("rate_limits_empty"),
    ]);
    let snapshot = fake
        .client()
        .brokers(&recorded_session(), now_ist())
        .expect("brokers");
    assert_eq!(snapshot.accounts, Part::NotOpen);
    assert_eq!(snapshot.accounts.read(), None);
    let Part::Read(status) = &snapshot.status else {
        panic!("status");
    };
    assert!(status.accounts.is_empty());
    let Part::Read(limits) = &snapshot.limits else {
        panic!("limits");
    };
    assert!(limits.limits.is_empty());
    fake.finish();
}

#[test]
fn broker_refusals_are_told_apart() {
    let fake = Fake::start(vec![
        Reply::Sized(
            403,
            r#"{"status":"error","message":"Forbidden"}"#.to_owned(),
        ),
        Reply::Sized(200, r#"{"status":"error","message":"busy"}"#.to_owned()),
        Reply::Sized(503, r#"{"status":"error"}"#.to_owned()),
        recorded("session_ended"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    assert_eq!(client.broker_catalogue(&session), Ok(Part::NotAllowed));
    assert_eq!(client.rate_limits(&session), Ok(Part::NotOpen));
    assert_eq!(client.rate_limits(&session), Ok(Part::NotOpen));
    assert_eq!(
        client.brokers(&session, now_ist()),
        Err(LinkError::SessionEnded)
    );
    let (_, connections) = fake.finish();
    assert_eq!(
        connections, 4,
        "nothing more is asked once the session ends"
    );
}

#[test]
fn the_price_recorder_is_changed_one_setting_at_a_time() {
    let told = r#"{"status":"success","data":{"enabled":false,"limit_bytes":20000000000,
        "instruments":{},"state":"off","faults":[],"received":0,"written":0,"waiting":0,
        "dropped":0,"used_bytes":0,"days":[]}}"#;
    let fake = Fake::start(vec![
        Reply::Sized(200, told.to_owned()),
        Reply::Sized(200, told.to_owned()),
        Reply::Sized(500, r#"{"status":"error"}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let Ok(Part::Read(off)) = client.set_recorder(&session, Some(false), None) else {
        panic!("the recorder");
    };
    assert!(!off.enabled);
    client
        .set_recorder(&session, None, Some(50_000_000_000))
        .expect("a limit");
    assert!(client.set_recorder(&session, Some(true), None).is_err());
    let (seen, _) = fake.finish();
    assert!(seen[0].starts_with("PUT /api/v1/data/recorder HTTP/1.1"));
    assert!(seen[0].ends_with(r#"{"enabled":false}"#), "{}", seen[0]);
    assert!(seen[1].ends_with(r#"{"limit_bytes":50000000000}"#));
}

#[test]
fn the_data_section_reads_five_routes_and_writes_nothing() {
    let fake = Fake::start(vec![
        recorded("health"),
        recorded("data_ticks"),
        // An engine with no recorder of its own.
        Reply::Sized(404, r#"{"status":"error"}"#.to_owned()),
        recorded("data_store"),
        recorded("data_datasets"),
    ]);
    let snapshot = fake
        .client()
        .data(&recorded_session(), now_ist())
        .expect("data");
    let Part::Read(ticks) = &snapshot.ticks else {
        panic!("ticks: {:?}", snapshot.ticks);
    };
    assert_eq!(ticks.persisted_tick_count, Some(147_900));
    assert_eq!(snapshot.recorder, None);
    let Part::Read(store) = &snapshot.store else {
        panic!("store");
    };
    assert_eq!(store.tables.len(), 5);
    let Part::Read(datasets) = &snapshot.datasets else {
        panic!("datasets");
    };
    assert_eq!(datasets.datasets.len(), 5);
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 5);
    let lines: Vec<&str> = seen
        .iter()
        .map(|r| r.lines().next().unwrap_or_default())
        .collect();
    assert_eq!(
        lines,
        vec![
            "GET /api/v1/health HTTP/1.1",
            "GET /api/v1/data/ticks/status HTTP/1.1",
            "GET /api/v1/data/recorder HTTP/1.1",
            "GET /v1/historify/bars/summary HTTP/1.1",
            "GET /api/v1/data/datasets HTTP/1.1",
        ],
        "reads only, nothing written"
    );
    for request in &seen {
        assert!(
            request.contains("\r\nAuthorization: Bearer recorded-session\r\n"),
            "{request}"
        );
        assert!(!request.contains("Content-Length: "), "no body sent");
    }
}

#[test]
fn data_refusals_are_told_apart() {
    let fake = Fake::start(vec![
        Reply::Sized(
            403,
            r#"{"status":"error","code":"data_scope_unavailable"}"#.to_owned(),
        ),
        Reply::Sized(
            503,
            r#"{"status":"unavailable","code":"data_runtime_unavailable"}"#.to_owned(),
        ),
        Reply::Sized(
            500,
            r#"{"status":"error","message":"Local store summary failed"}"#.to_owned(),
        ),
        Reply::Sized(
            401,
            r#"{"status":"error","code":"operator_session_required"}"#.to_owned(),
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    assert_eq!(client.tick_status(&session), Ok(Part::NotAllowed));
    assert_eq!(client.datasets(&session), Ok(Part::NotOpen));
    assert_eq!(client.store_summary(&session), Ok(Part::NotOpen));
    assert_eq!(
        client.data(&session, now_ist()),
        Err(LinkError::SessionEnded)
    );
    let (_, connections) = fake.finish();
    assert_eq!(
        connections, 4,
        "nothing more is asked once the session ends"
    );
}

#[test]
fn the_automation_window_reads_four_routes_and_writes_nothing() {
    let fake = Fake::start(vec![
        recorded("automation_strategies_states"),
        recorded("automation_monitors"),
        recorded("automation_jobs"),
        recorded("automation_scan_alerts"),
        recorded("automation_strategy_log"),
        recorded("automation_audit_page"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let snapshot = client.automation(&session, now_ist()).expect("automation");
    let Some(Part::Read(strategies)) = &snapshot.strategies else {
        panic!("strategies: {:?}", snapshot.strategies);
    };
    assert_eq!(strategies.strategies.len(), 4);
    let Some(Part::Read(runners)) = &snapshot.runners else {
        panic!("runners");
    };
    assert_eq!(runners.strategies.len(), 3);
    let Part::Read(jobs) = &snapshot.jobs else {
        panic!("jobs");
    };
    assert_eq!(jobs.jobs.len(), 7);
    let Part::Read(alerts) = &snapshot.alerts else {
        panic!("alerts");
    };
    assert_eq!(alerts.alerts.len(), 3);
    let id = strategies.strategies[0].strategy_id.clone();
    let Ok(Some(Part::Read(log))) = client.strategy_log(&session, &id) else {
        panic!("log");
    };
    assert_eq!(log.lines.len(), 5);
    let day = time::Date::from_calendar_date(2026, time::Month::December, 16).expect("day");
    let Ok(Part::Read(page)) = client.audit_page(&session, day, 2) else {
        panic!("audit page");
    };
    assert_eq!((page.logs.len(), page.total), (2, 4));
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 6);
    let lines: Vec<&str> = seen
        .iter()
        .map(|r| r.lines().next().unwrap_or_default())
        .collect();
    assert_eq!(
        lines,
        vec![
            "GET /api/v1/strategies HTTP/1.1",
            "GET /api/v1/backtest/strategies/running HTTP/1.1",
            "GET /api/v1/cron/jobs HTTP/1.1",
            "GET /v1/scan-alerts HTTP/1.1",
            "GET /api/v1/strategies/00000000-0000-4000-8000-000000000001/logs?lines=100 HTTP/1.1",
            "GET /v1/audit/events?date=2026-12-16&limit=50&offset=2 HTTP/1.1",
        ],
        "reads only, nothing written"
    );
    for request in &seen {
        assert!(
            request.contains("\r\nAuthorization: Bearer recorded-session\r\n"),
            "{request}"
        );
        assert!(!request.contains("Content-Length: "), "no body sent");
    }
}

#[test]
fn without_python_the_window_reads_the_schedules_and_notices_instead() {
    use flinttrade_view::engine::NOT_IN_THIS_VERSION;
    let told = |data: &str| Reply::Sized(200, format!(r#"{{"status":"success","data":{data}}}"#));
    let absent = format!(r#"{{"message":"{NOT_IN_THIS_VERSION}","status":"error"}}"#);
    let fake = Fake::start(vec![
        Reply::Sized(503, absent),
        told(r#"{"jobs":[]}"#),
        told(r#"{"alerts":[]}"#),
        told(
            r#"{"schedules":[{"id":1,"enabled":true,"since":"2026-12-31T09:00:00+05:30","strategy":7,
            "exchange":"NSE","symbol":"ITC","product":null,"settings":{},"money":"100000","understood":[],
            "start":"09:20","stop":"15:15","close":true,"days":["mon"],"last":null,"name":"Cross","run":null,
            "waits_for":null}]}"#,
        ),
        told(
            r#"{"notices":[{"id":1,"at":"2026-12-31T15:45:00+05:30","about":"report","warning":false,
            "title":"The report is ready","body":"Practice: 1 trade closed."}]}"#,
        ),
        told(r#"{"day":"2026-12-31","sides":[]}"#),
        // An engine with Python has no such path.
        Reply::Sized(
            404,
            r#"{"status":"error","message":"Not found"}"#.to_owned(),
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let snapshot = client.automation(&session, now_ist()).expect("automation");
    assert_eq!((snapshot.strategies, snapshot.runners), (None, None));
    let Some(Part::Read(list)) = snapshot.schedules else {
        panic!("schedules");
    };
    assert_eq!(list.schedules[0].name.as_deref(), Some("Cross"));
    let Some(Part::Read(list)) = snapshot.notices else {
        panic!("notices");
    };
    assert_eq!(list.notices.len(), 1);
    let day = time::Date::from_calendar_date(2026, time::Month::December, 31).expect("day");
    assert!(matches!(
        client.day_report(&session, day),
        Ok(Some(Part::Read(_)))
    ));
    assert_eq!(client.day_report(&session, day), Ok(None));
    let (seen, _) = fake.finish();
    assert!(seen[3].starts_with("GET /api/v1/automation/schedules "));
    assert!(seen[4].starts_with("GET /api/v1/automation/notices "));
    assert!(seen[5].starts_with("GET /api/v1/automation/report?day=2026-12-31 "));
}

#[test]
fn a_change_to_automation_is_sent_once_and_its_refusal_is_told_in_words() {
    use crate::automate::Change;
    let error = |status: u16, words: &str| {
        Reply::Sized(
            status,
            format!(r#"{{"status":"error","message":"{words}"}}"#),
        )
    };
    let done = || Reply::Sized(200, r#"{"status":"success","data":{}}"#.to_owned());
    let fake = Fake::start(vec![
        Reply::Sized(201, r#"{"status":"success","data":{}}"#.to_owned()),
        done(),
        done(),
        done(),
        done(),
        error(409, "Its strategy is running. Stop it first."),
        error(404, "There is no such schedule."),
        error(404, "Not found"),
        Reply::Sized(500, "{}".to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let ask = |change| client.automate(&session, &change);
    let body = serde_json::json!({"name": "Gap"});
    assert_eq!(ask(Change::AddAlert(body.clone())), Ok(Kept::Done(())));
    assert_eq!(ask(Change::Alert(4, body.clone())), Ok(Kept::Done(())));
    assert_eq!(ask(Change::AlertOn(4, false)), Ok(Kept::Done(())));
    assert_eq!(ask(Change::ScheduleOn(2, true)), Ok(Kept::Done(())));
    let job = "scan_alert_job".to_owned();
    assert_eq!(ask(Change::JobOn(job, false)), Ok(Kept::Done(())));
    let refused = |words: &str| Ok(Kept::Refused(Some(words.to_owned())));
    assert_eq!(
        ask(Change::RemoveSchedule(2)),
        refused("Its strategy is running. Stop it first.")
    );
    assert_eq!(
        ask(Change::Schedule(2, body.clone())),
        refused("There is no such schedule.")
    );
    assert_eq!(ask(Change::AddSchedule(body)), Ok(Kept::NotKept));
    assert_eq!(ask(Change::RemoveAlert(4)), Ok(Kept::Unknown));
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 9, "nothing is sent twice");
    let firsts = [
        "POST /v1/scan-alerts ",
        "PUT /v1/scan-alerts/4 ",
        "POST /v1/scan-alerts/4/disable ",
        "POST /api/v1/automation/schedules/2/enable ",
        "POST /api/v1/cron/jobs/scan_alert_job/pause ",
        "DELETE /api/v1/automation/schedules/2 ",
        "PUT /api/v1/automation/schedules/2 ",
        "POST /api/v1/automation/schedules ",
        "DELETE /v1/scan-alerts/4 ",
    ];
    for (request, first) in seen.iter().zip(firsts) {
        assert!(request.starts_with(first), "{request}");
    }
}

#[test]
fn automation_refusals_are_told_apart() {
    let fake = Fake::start(vec![
        recorded("automation_strategies_off"),
        recorded("automation_scan_alerts_off"),
        recorded("automation_strategy_log_gone"),
        Reply::Sized(
            403,
            r#"{"status":"error","message":"Insufficient permissions"}"#.to_owned(),
        ),
        Reply::Sized(
            401,
            r#"{"status":"error","code":"operator_session_required"}"#.to_owned(),
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    assert_eq!(client.strategies(&session), Ok(Part::NotOpen));
    assert_eq!(client.scan_alerts(&session), Ok(Part::NotOpen));
    assert_eq!(client.strategy_log(&session, "gone"), Ok(None));
    let day = time::Date::from_calendar_date(2026, time::Month::December, 16).expect("day");
    assert_eq!(client.audit_page(&session, day, 0), Ok(Part::NotAllowed));
    assert_eq!(
        client.automation(&session, now_ist()),
        Err(LinkError::SessionEnded)
    );
    let (_, connections) = fake.finish();
    assert_eq!(
        connections, 5,
        "nothing more is asked once the session ends"
    );
}

#[test]
fn a_group_stop_says_why_the_engine_refused_it() {
    use crate::group_stops::GroupChange;
    use serde_json::json;

    let refused = r#"{"status":"error","code":"group_stop_reached","message":"Not set."}"#;
    let fake = Fake::start(vec![
        Reply::Sized(409, refused.to_owned()),
        Reply::Sized(201, r#"{"status":"success","data":{}}"#.to_owned()),
        Reply::Sized(200, r#"{"status":"success","data":{"id":4}}"#.to_owned()),
        Reply::Sized(500, "{}".to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let ask = |change: GroupChange| client.change_group_stop(&session, &change);
    assert_eq!(
        ask(GroupChange::Amounts(4, json!({"loss": "50"}))),
        Ok(Kept::Refused(Some("Not set.".to_owned())))
    );
    assert_eq!(ask(GroupChange::Set(json!({}))), Ok(Kept::Done(())));
    assert_eq!(ask(GroupChange::Remove(4)), Ok(Kept::Done(())));
    assert_eq!(ask(GroupChange::Remove(4)), Ok(Kept::Unknown));
    let (seen, _) = fake.finish();
    let lines: Vec<&str> = seen.iter().filter_map(|r| r.lines().next()).collect();
    assert_eq!(
        lines[..3],
        [
            "PUT /api/v1/group-stops/4 HTTP/1.1",
            "POST /api/v1/group-stops HTTP/1.1",
            "DELETE /api/v1/group-stops/4 HTTP/1.1",
        ]
    );
}

#[test]
fn a_change_to_a_positions_exits_goes_once_marked_practice() {
    use super::client::Kept;
    use crate::position_exits::ExitChange;
    use serde_json::json;

    let refused = r#"{"status":"error","code":"position_exit_reached","message":"Not set."}"#;
    let fake = Fake::start(vec![
        Reply::Sized(201, r#"{"status":"success","data":{}}"#.to_owned()),
        Reply::Sized(409, refused.to_owned()),
        Reply::Sized(200, r#"{"status":"success","data":{"id":4}}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let ask = |change: ExitChange| client.change_position_exit(&session, &change);
    assert_eq!(
        ask(ExitChange::Set(json!({"stop": "90"}))),
        Ok(Kept::Done(()))
    );
    assert_eq!(
        ask(ExitChange::Amounts(4, json!({"stop": "99"}))),
        Ok(Kept::Refused(Some("Not set.".to_owned())))
    );
    assert_eq!(ask(ExitChange::Remove(4)), Ok(Kept::Done(())));
    let (seen, _) = fake.finish();
    let lines: Vec<&str> = seen.iter().filter_map(|r| r.lines().next()).collect();
    assert_eq!(
        lines,
        [
            "POST /api/v1/position-exits HTTP/1.1",
            "PUT /api/v1/position-exits/4 HTTP/1.1",
            "DELETE /api/v1/position-exits/4 HTTP/1.1",
        ]
    );
    let practice = |request: &String| {
        request
            .to_lowercase()
            .contains("x-flinttrade-mode: practice")
    };
    assert!(seen.iter().all(practice));
}

#[test]
fn practice_reads_the_sessions_mode_and_the_practice_account_and_writes_nothing() {
    use flinttrade_core::codes::Mode;
    use flinttrade_view::practice::{self, ModeReading};

    let fake = Fake::start(vec![
        recorded("operator_status"),
        recorded("account_status"),
        recorded("practice_funds"),
        recorded("practice_positions"),
        recorded("practice_orders"),
        Reply::Sized(404, "{}".to_owned()),
        Reply::Sized(404, "{}".to_owned()),
        recorded("operator_status_live"),
        recorded("operator_status"),
        recorded("account_status_empty"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let now = now_ist();
    // The desk reads the session's claim and the broker sessions together.
    let status = client.operator_status(&session).expect("status");
    let brokers = client.account_status(&session).expect("brokers");
    let reading = ModeReading::of(&status, brokers.read().map(|p| &p.summary), now);
    assert_eq!(reading.claim, Some(Mode::Practice));
    assert!(reading.brokers_connected.is_some_and(|n| n > 0));
    assert_eq!(practice::check(true, Some(&reading), now), Ok(()));
    let snapshot = client.practice(&session, now).expect("practice");
    let Part::Read(funds) = &snapshot.funds else {
        panic!("funds: {:?}", snapshot.funds);
    };
    let Part::Read(positions) = &snapshot.positions else {
        panic!("positions");
    };
    let Part::Read(orders) = &snapshot.orders else {
        panic!("orders");
    };
    // An engine that knows no groups and no exits still tells of the account.
    assert_eq!(snapshot.groups, Part::NotOpen);
    assert_eq!(snapshot.exits, Part::NotOpen);
    assert_eq!(positions.positions.len(), 1);
    assert_eq!(orders.orders.len(), 3);
    assert_eq!(practice::mtm(&funds.funds, positions).to_string(), "840.00");
    // A Live session never reads as Practice.
    let live = client.operator_status(&session).expect("status");
    assert_eq!(
        practice::check(true, Some(&ModeReading::of(&live, None, now)), now),
        Err(practice::Blocked::NotPractice(Mode::Live))
    );
    // Practice with no broker connected is not Practice.
    let status = client.operator_status(&session).expect("status");
    let none = client.account_status(&session).expect("brokers");
    let alone = ModeReading::of(&status, none.read().map(|p| &p.summary), now);
    assert_eq!(alone.brokers_connected, Some(0));
    assert_eq!(
        practice::check(true, Some(&alone), now),
        Err(practice::Blocked::NoBroker)
    );
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 10);
    let lines: Vec<&str> = seen
        .iter()
        .map(|r| r.lines().next().unwrap_or_default())
        .collect();
    assert_eq!(
        lines,
        vec![
            "GET /api/v1/operator/status HTTP/1.1",
            "GET /api/v1/accounts/status HTTP/1.1",
            "GET /v1/sandbox/funds HTTP/1.1",
            "GET /v1/sandbox/positions HTTP/1.1",
            "GET /v1/sandbox/orders HTTP/1.1",
            "GET /api/v1/group-stops HTTP/1.1",
            "GET /api/v1/position-exits HTTP/1.1",
            "GET /api/v1/operator/status HTTP/1.1",
            "GET /api/v1/operator/status HTTP/1.1",
            "GET /api/v1/accounts/status HTTP/1.1",
        ],
        "reads only, nothing written"
    );
    for request in &seen {
        assert!(
            request.contains("\r\nAuthorization: Bearer recorded-session\r\n"),
            "{request}"
        );
        assert!(!request.contains("Content-Length: "), "no body sent");
    }
}

#[test]
fn the_decision_model_is_handed_over_with_studios_own_answer() {
    let stands = |state: &str| {
        let body = format!(
            r#"{{"status":"success","data":{{"connected":true,"model":"laya-english","state":"{state}"}}}}"#
        );
        Reply::Sized(200, body)
    };
    let fake = Fake::start(vec![
        Reply::Sized(404, r#"{"status":"error"}"#.to_owned()),
        stands("ready"),
        stands("not_ready"),
        Reply::Sized(
            400,
            r#"{"status":"error","code":"studio_key_refused"}"#.to_owned(),
        ),
        Reply::Sized(
            200,
            r#"{"status":"success","data":{"connected":false,"model":null,"state":null}}"#
                .to_owned(),
        ),
        Reply::Sized(401, r#"{"status":"error"}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    // An engine without the Rust order routes has no connection to hold.
    assert_eq!(client.decision_link(&session), Ok(None));
    let link = client.decision_link(&session).expect("read");
    assert!(link.is_some_and(|link| link.ready()));
    let created = br#"{"key":"sk-unsloth-0123","api_key":{"id":41}}"#;
    let hand = || {
        client.hand_over_studio(
            &session,
            "http://127.0.0.1:8888",
            "laya\"x",
            Some("C:\\models\\laya"),
            created,
        )
    };
    let link = hand().expect("taken").expect("link");
    assert!(link.connected && !link.ready());
    assert_eq!(hand(), Ok(None));
    let link = client.take_back_studio(&session).expect("back");
    assert_eq!(link, Some(DecisionLink::default()));
    assert_eq!(hand(), Err(LinkError::SessionEnded));
    let (seen, _) = fake.finish();
    assert!(seen[2].starts_with("PUT /api/v1/decision-model/studio HTTP/1.1"));
    let body = seen[2].split("\r\n\r\n").nth(1).expect("body");
    let sent: serde_json::Value = serde_json::from_str(body).expect("json");
    assert_eq!(sent["address"], "http://127.0.0.1:8888");
    assert_eq!(sent["model"], "laya\"x");
    assert_eq!(sent["folder"], "C:\\models\\laya");
    assert_eq!(sent["created_key"]["api_key"]["id"], 41);
    assert!(seen[4].starts_with("DELETE /api/v1/decision-model/studio HTTP/1.1"));
}

#[test]
fn an_unreadable_mode_never_reads_as_practice() {
    let fake = Fake::start(vec![
        recorded("operator_status_signed_out"),
        Reply::Sized(503, r#"{"status":"error"}"#.to_owned()),
        Reply::Sized(200, r#"{"status":"success","data":{}}"#.to_owned()),
        Reply::Sized(
            503,
            r#"{"status":"error","message":"Data sandbox engine not configured."}"#.to_owned(),
        ),
        Reply::Sized(503, r#"{"status":"error"}"#.to_owned()),
        Reply::Sized(503, r#"{"status":"error"}"#.to_owned()),
        Reply::Sized(503, r#"{"status":"error"}"#.to_owned()),
        Reply::Sized(503, r#"{"status":"error"}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    assert_eq!(
        client.operator_status(&session),
        Err(LinkError::SessionEnded)
    );
    assert!(matches!(
        client.operator_status(&session),
        Err(LinkError::Unreadable(_))
    ));
    assert!(matches!(
        client.operator_status(&session),
        Err(LinkError::Unreadable(_))
    ));
    let snapshot = client.practice(&session, now_ist()).expect("practice");
    assert_eq!(snapshot.funds, Part::NotOpen);
    assert_eq!(snapshot.positions, Part::NotOpen);
    assert_eq!(snapshot.orders, Part::NotOpen);
    assert_eq!(snapshot.groups, Part::NotOpen);
    assert_eq!(snapshot.exits, Part::NotOpen);
    let (_, connections) = fake.finish();
    assert_eq!(connections, 8);
}

#[test]
fn the_evaluation_window_reads_by_id_and_writes_nothing() {
    use flinttrade_view::evaluation;

    let fake = Fake::start(vec![
        recorded("evaluation_ping_qualified"),
        recorded("evaluation_experiment"),
        recorded("evaluation_trial_backtest"),
        recorded("evaluation_trial_forward"),
        recorded("evaluation_trial_unfinished"),
        recorded("evaluation_adoption"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let ping = client.ping(&session).expect("ping");
    assert_eq!(ping.decision_model_live_qualified, Some(true));
    let run_id = "e".repeat(32);
    let Ok(Lookup::Found(reading)) = client.run(&session, &run_id) else {
        panic!("run");
    };
    assert_eq!((reading.trials.len(), reading.unread), (3, 0));
    assert_eq!(
        reading.run.manifest.model.as_deref(),
        Some("nifty-signal-v3")
    );
    let Ok(Lookup::Found(adoption)) = client.adoption(&session, "adopt-practice-signal-1") else {
        panic!("adoption");
    };
    assert_eq!(
        evaluation::adopted_for_practice(&adoption),
        Some("nifty-signal-v3")
    );
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 6);
    let lines: Vec<String> = seen
        .iter()
        .map(|r| r.lines().next().unwrap_or_default().to_owned())
        .collect();
    let trial = |c: char| {
        format!(
            "GET /api/v1/backtest/trials/{} HTTP/1.1",
            c.to_string().repeat(32)
        )
    };
    assert_eq!(
        lines,
        vec![
            "GET /api/v1/ping HTTP/1.1".to_owned(),
            format!("GET /api/v1/backtest/experiments/{run_id} HTTP/1.1"),
            trial('a'),
            trial('b'),
            trial('c'),
            "GET /api/v1/backtest/adoptions/adopt-practice-signal-1 HTTP/1.1".to_owned(),
        ],
        "reads only, nothing written"
    );
    for request in &seen {
        assert!(
            request.contains("\r\nAuthorization: Bearer recorded-session\r\n"),
            "{request}"
        );
        assert!(!request.contains("Content-Length: "), "no body sent");
    }
}

#[test]
fn evaluation_refusals_are_told_apart() {
    let fake = Fake::start(vec![
        recorded("evaluation_experiment_unknown"),
        recorded("evaluation_experiment_refused"),
        recorded("evaluation_adoption_unknown"),
        recorded("evaluation_adoption_off"),
        Reply::Sized(
            401,
            r#"{"status":"error","code":"operator_session_required"}"#.to_owned(),
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    assert_eq!(client.run(&session, "unknown-run"), Ok(Lookup::Unknown));
    assert_eq!(
        client.run(&session, "someone-elses"),
        Ok(Lookup::NotAllowed)
    );
    assert_eq!(client.adoption(&session, "unknown"), Ok(Lookup::Unknown));
    assert_eq!(client.adoption(&session, "any"), Ok(Lookup::NotOpen));
    assert_eq!(client.ping(&session), Err(LinkError::SessionEnded));
    let (_, connections) = fake.finish();
    assert_eq!(connections, 5, "an unknown run reads no trial");
}

#[test]
fn the_evaluation_lists_are_read_a_page_at_a_time_and_write_nothing() {
    let fake = Fake::start(vec![
        recorded("evaluation_experiments"),
        recorded("evaluation_adoptions"),
        recorded("evaluation_retraining"),
        recorded("evaluation_model_files"),
        recorded("evaluation_live_qualification"),
        recorded("evaluation_experiments_more"),
        recorded("evaluation_adoptions_empty"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let lists = client.evaluation_lists(&session).expect("lists");
    let Listed::Found(runs) = &lists.runs else {
        panic!("runs");
    };
    assert_eq!((runs.total, runs.experiments.len()), (2, 1));
    let Listed::Found(adoptions) = &lists.adoptions else {
        panic!("adoptions");
    };
    assert_eq!(adoptions.adoptions[1].id, "adopt-practice-signal-1");
    let Listed::Found(retraining) = &lists.retraining else {
        panic!("retraining");
    };
    assert_eq!(retraining.attempts.len(), 2);
    let Listed::Found(files) = &lists.model_files else {
        panic!("model files");
    };
    assert_eq!(files.total, 5);
    let Listed::Found(live) = &lists.live_qualification else {
        panic!("live qualification");
    };
    assert_eq!(live.expired, Some(false));
    let Ok(Listed::Found(more)) = client.experiments(&session, 1) else {
        panic!("more runs");
    };
    assert_eq!(more.experiments[0].id, "e".repeat(32));
    let Ok(Listed::Found(empty)) = client.adoptions(&session, 20) else {
        panic!("more adoptions");
    };
    assert!(empty.adoptions.is_empty());
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 7);
    let lines: Vec<String> = seen
        .iter()
        .map(|r| r.lines().next().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(
        lines,
        [
            "GET /api/v1/backtest/experiments?limit=20&offset=0 HTTP/1.1",
            "GET /api/v1/backtest/adoptions?limit=20&offset=0 HTTP/1.1",
            "GET /api/v1/backtest/evaluation/retraining?limit=100&offset=0 HTTP/1.1",
            "GET /api/v1/backtest/evaluation/model-files?limit=100&offset=0 HTTP/1.1",
            "GET /api/v1/backtest/evaluation/live-qualification HTTP/1.1",
            "GET /api/v1/backtest/experiments?limit=20&offset=1 HTTP/1.1",
            "GET /api/v1/backtest/adoptions?limit=20&offset=20 HTTP/1.1",
        ],
        "reads only, nothing written"
    );
    for request in &seen {
        assert!(
            request.contains("\r\nAuthorization: Bearer recorded-session\r\n"),
            "{request}"
        );
        assert!(!request.contains("Content-Length: "), "no body sent");
    }
}

#[test]
fn evaluation_list_refusals_are_told_apart() {
    let fake = Fake::start(vec![
        recorded("evaluation_experiments_refused"),
        Reply::Sized(
            403,
            r#"{"status":"error","code":"model_services_closed"}"#.to_owned(),
        ),
        recorded("evaluation_retraining_off"),
        Reply::Sized(
            503,
            r#"{"status":"unavailable","message":"Model files unavailable"}"#.to_owned(),
        ),
        recorded("evaluation_live_qualification_none"),
        recorded("evaluation_experiments_bad_limit"),
        Reply::Sized(
            401,
            r#"{"status":"error","code":"operator_session_required"}"#.to_owned(),
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let lists = client.evaluation_lists(&session).expect("lists");
    assert_eq!(lists.runs, Listed::NotAllowed);
    assert_eq!(lists.adoptions, Listed::NotOpen, "services closing");
    assert_eq!(lists.retraining, Listed::NotOpen);
    assert_eq!(lists.model_files, Listed::NotOpen);
    let Listed::Found(none) = lists.live_qualification else {
        panic!("no record");
    };
    assert!(none.record.is_none() && !none.configured);
    assert!(matches!(
        client.experiments(&session, 0),
        Err(LinkError::Unreadable(_))
    ));
    assert_eq!(client.adoptions(&session, 0), Err(LinkError::SessionEnded));
    let (_, connections) = fake.finish();
    assert_eq!(connections, 7);
}

#[test]
fn the_price_instruments_are_read_with_the_session() {
    use super::client::BrokerRead;

    let fake = Fake::start(vec![
        recorded("price_instruments"),
        recorded("feed_read_unavailable"),
        recorded("session_ended"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let BrokerRead::Read(read) = client
        .price_instruments(&session, "upstox", "main", "NIFTY", None)
        .expect("read")
    else {
        panic!("no instruments");
    };
    assert_eq!(read.future.instrument, "NFO:49229");
    assert_eq!(read.options.contracts.len(), 4);
    assert_eq!(
        client.price_instruments(&session, "upstox", "main", "NIFTY", None),
        Ok(BrokerRead::Unavailable)
    );
    assert_eq!(
        client.price_instruments(&session, "upstox", "main", "NIFTY", None),
        Err(LinkError::SessionEnded)
    );
    let (seen, _) = fake.finish();
    assert!(seen[0].starts_with(
        "GET /api/v1/prices/instruments?account=upstox%2Fmain&underlying=NIFTY HTTP/1.1\r\n"
    ));
    assert!(
        seen.iter()
            .all(|request| request.contains("\r\nAuthorization: Bearer recorded-session\r\n"))
    );
}

#[test]
fn past_candles_are_read_by_the_day() {
    use super::client::PastRead;

    let answer = r#"{"status":"ok","data":{"instrument":"NSE:INE154A01025","candles":
        [["2026-12-24T10:05:00+05:30","7.4","7.5","7.4","7.43","20","0"]]}}"#;
    let refused = |status, code: &str| {
        Reply::Sized(status, format!(r#"{{"status":"error","error":"{code}"}}"#))
    };
    let fake = Fake::start(vec![
        Reply::Sized(200, answer.to_owned()),
        refused(429, "history_busy"),
        refused(502, "history_unavailable"),
        refused(404, "no_history"),
        refused(409, "history_sign_in_needed"),
        recorded("session_ended"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let day = |day| time::Date::from_calendar_date(2026, time::Month::December, day).expect("day");
    let read = || client.price_history(&session, "NSE:INE154A01025", "1m", day(15), day(29));
    let Ok(PastRead::Read(history)) = read() else {
        panic!("no candles");
    };
    assert_eq!(history.candles.len(), 1);
    assert_eq!(read(), Ok(PastRead::Later));
    assert_eq!(read(), Ok(PastRead::Later));
    assert_eq!(read(), Ok(PastRead::Never));
    assert_eq!(read(), Ok(PastRead::Never));
    assert_eq!(read(), Err(LinkError::SessionEnded));
    let (seen, _) = fake.finish();
    assert!(
        seen[0].starts_with(
            "GET /api/v1/prices/history?instrument=NSE%3AINE154A01025&interval=1m\
             &from=2026-12-15&to=2026-12-29 HTTP/1.1\r\n"
        ),
        "{}",
        seen[0]
    );
}

#[test]
fn a_company_is_read_with_each_refusal_apart() {
    use super::client::CompanyRead;
    use flinttrade_view::company::Every;

    let refused = |status, code: &str| Reply::Sized(status, format!(r#"{{"error":"{code}"}}"#));
    let results = r#"{"status":"ok","data":{"company":"ITC Limited","statement":"consolidated",
        "unit":"crore","results":[{"ended":"2026-09","revenue":"1","net_profit":null}]}}"#;
    let fake = Fake::start(vec![
        Reply::Sized(200, results.to_owned()),
        refused(404, "no_results"),
        refused(404, "not_found"),
        refused(409, "results_sign_in_needed"),
        refused(429, "results_busy"),
        recorded("session_ended"),
        Reply::Sized(200, r#"{"status":"ok","data":{"events":[]}}"#.to_owned()),
        Reply::Sized(200, r#"{"status":"ok","data":{"days":[]}}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let read = || client.price_results(&session, "NSE:ITC", Every::Quarter);
    let Ok(CompanyRead::Read(answer)) = read() else {
        panic!("no results");
    };
    assert_eq!(answer.results[0].net_profit, None);
    assert_eq!(read(), Ok(CompanyRead::None));
    assert_eq!(read(), Ok(CompanyRead::Never));
    assert_eq!(read(), Ok(CompanyRead::SignIn));
    assert_eq!(read(), Ok(CompanyRead::Later));
    assert_eq!(read(), Err(LinkError::SessionEnded));
    let day = |day| time::Date::from_calendar_date(2026, time::Month::December, day).expect("day");
    assert!(matches!(
        client.price_events(&session, "M&M", day(1), day(30)),
        Ok(CompanyRead::Read(_))
    ));
    assert!(matches!(
        client.price_delivery(&session, "M&M", day(1), day(30)),
        Ok(CompanyRead::Read(_))
    ));
    let (seen, _) = fake.finish();
    for (at, path) in [
        (
            0,
            "results?share=NSE%3AITC&every=quarter&statement=consolidated",
        ),
        (6, "events?symbol=M%26M&from=2026-12-01&to=2026-12-30"),
        (7, "delivery?symbol=M%26M&from=2026-12-01&to=2026-12-30"),
    ] {
        let line = format!("GET /api/v1/prices/{path} HTTP/1.1\r\n");
        assert!(seen[at].starts_with(&line), "{}", seen[at]);
    }
}

#[test]
fn ranked_shares_are_read_with_each_refusal_apart() {
    use super::client::ScanRead;
    use flinttrade_view::scanner::{Filters, Kind, ROWS, ScanAsk, Way};

    let refused = |status, code: &str| Reply::Sized(status, format!(r#"{{"error":"{code}"}}"#));
    let list = r#"{"status":"ok","data":{"list":"losers","day":"2026-12-30",
        "as_of":"2026-12-30T10:30:00+05:30","shares":2400,"rows":[],
        "left_out":{"untraded":2,"unknown":1,"filtered":0},"year_range_for":null,"missing":[]}}"#;
    let fake = Fake::start(vec![
        Reply::Sized(200, list.to_owned()),
        refused(503, "scan_preparing"),
        refused(503, "price_shares_unavailable"),
        refused(409, "scan_sign_in_needed"),
        refused(429, "scan_busy"),
        refused(404, "not_found"),
        recorded("session_ended"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let ask = ScanAsk {
        list: Kind::Movers.ranking(Way::Down),
        derivatives: true,
        limits: Filters {
            lowest: "20".into(),
            highest: String::new(),
            crore: "5".into(),
        }
        .read()
        .expect("filters"),
        rows: ROWS,
    };
    let read = || client.price_scan(&session, &ask);
    assert!(matches!(read(), Ok(ScanRead::Read(list)) if list.shares == 2400));
    assert_eq!(read(), Ok(ScanRead::Preparing));
    assert_eq!(read(), Ok(ScanRead::Later));
    assert_eq!(read(), Ok(ScanRead::SignIn));
    assert_eq!(read(), Ok(ScanRead::Later));
    assert_eq!(read(), Ok(ScanRead::Never));
    assert_eq!(read(), Err(LinkError::SessionEnded));
    let (seen, _) = fake.finish();
    let line = "GET /api/v1/prices/scan?list=losers&among=derivatives&rows=50\
        &lowest_price=20&least_turnover=50000000 HTTP/1.1\r\n";
    assert!(seen[0].starts_with(line), "{}", seen[0]);
}

/// The recorded price stream's bytes.
fn recorded_stream() -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../crates/view/tests/vectors/engine/price_stream.sse");
    std::fs::read_to_string(path).expect("sse")
}

/// `body` as a chunked event stream in pieces of `size`.
fn chunked_stream(body: &str, size: usize) -> Vec<u8> {
    let mut out =
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n"
            .to_vec();
    for piece in body.as_bytes().chunks(size) {
        out.extend_from_slice(format!("{:x};ext=1\r\n", piece.len()).as_bytes());
        out.extend_from_slice(piece);
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b"0\r\n\r\n");
    out
}

/// Every event's `data` until the stream ends or breaks.
fn drain(stream: &mut super::stream::EventStream) -> (Vec<String>, super::stream::Next) {
    use super::stream::Next;
    let mut data = Vec::new();
    loop {
        match stream.next(Duration::from_millis(200)) {
            Next::Data(text) => data.push(text),
            Next::Quiet => {}
            end => return (data, end),
        }
    }
}

#[test]
fn the_price_stream_reads_the_recorded_events_as_they_arrive() {
    use super::client::BrokerRead;
    use super::stream::Next;
    use flinttrade_view::engine::{FeedState, PriceEvent, StopReason};

    let sse = recorded_stream();
    // Chunked as the host's streamed body is, and to the close with no
    // framing at all.
    let fake = Fake::start(vec![
        Reply::Raw(chunked_stream(&format!(": keep-alive\n\n{sse}"), 7)),
        Reply::Raw(
            format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n{sse}").into_bytes(),
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    for _ in 0..2 {
        let BrokerRead::Read(mut stream) = client
            .price_stream(
                &session,
                "upstox",
                "main",
                &["NFO:35000", "NSE_INDEX:Nifty 50"],
                &[],
                &["NFO:35000"],
            )
            .expect("open")
        else {
            panic!("refused");
        };
        let (data, end) = drain(&mut stream);
        assert_eq!(end, Next::Ended);
        let events: Vec<PriceEvent> = data
            .iter()
            .map(|text| PriceEvent::read(text).expect("event"))
            .collect();
        let names: Vec<&str> = events.iter().map(PriceEvent::name).collect();
        assert_eq!(
            names,
            [
                "status", "status", "quote", "quote", "market", "status", "status"
            ]
        );
        let PriceEvent::Quote(first) = &events[2] else {
            panic!("a quote");
        };
        assert_eq!(first.last_price, Some("245.35".parse().expect("price")));
        assert!(first.snapshot);
        let PriceEvent::Status(last) = &events[6] else {
            panic!("a status");
        };
        assert_eq!(
            (last.state, last.reason),
            (FeedState::Stopped, Some(StopReason::SignInNeeded))
        );
    }
    let (seen, _) = fake.finish();
    assert!(seen[0].starts_with(
        "GET /api/v1/prices/stream?account=upstox%2Fmain&instruments=NFO%3A35000,NSE_INDEX%3ANifty%2050&detail=last&depth=NFO%3A35000 HTTP/1.1\r\n"
    ));
    assert!(seen[0].contains("\r\nAccept: text/event-stream\r\n"));
    assert!(seen[0].contains("\r\nAuthorization: Bearer recorded-session\r\n"));
}

#[test]
fn a_refused_price_stream_reads_by_its_status() {
    use super::client::BrokerRead;

    let refusal = |status: u16, code: &str| {
        Reply::Sized(status, serde_json::json!({ "error": code }).to_string())
    };
    let fake = Fake::start(vec![
        refusal(409, "account_read_unavailable"),
        refusal(400, "price_stream_invalid"),
        refusal(403, "account_read_unauthorised"),
        Reply::Chunked(401, r#"{"error": "Unauthorized"}"#.to_owned()),
        refusal(502, "bad_gateway"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let open = || {
        client
            .price_stream(&session, "upstox", "main", &["NFO:1"], &[], &[])
            .map(|read| match read {
                BrokerRead::Read(_) => "stream",
                BrokerRead::NotAllowed => "not allowed",
                BrokerRead::Unavailable => "unavailable",
            })
    };
    assert_eq!(open(), Ok("unavailable"));
    assert_eq!(open(), Ok("unavailable"));
    assert_eq!(open(), Ok("not allowed"));
    assert_eq!(open(), Err(LinkError::SessionEnded));
    assert_eq!(open(), Err(LinkError::NotRunning));
    let (_, connections) = fake.finish();
    assert_eq!(
        connections, 5,
        "each refusal is final: nothing is sent twice"
    );
}

#[test]
fn a_quiet_or_broken_price_stream_ends_as_broken() {
    use super::client::BrokerRead;
    use super::stream::Next;

    let head =
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
    let fake = Fake::start(vec![
        // One event, then nothing past the idle limit (the test client's
        // 800 ms).
        Reply::Stall(format!("{head}a\r\ndata: {{}}\n\n\r\n").into_bytes()),
        // A chunk size that is not hexadecimal.
        Reply::Raw(format!("{head}zz\r\ndata: {{}}\n\n\r\n").into_bytes()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let open = || match client
        .price_stream(&session, "upstox", "main", &["NFO:1"], &[], &[])
        .expect("open")
    {
        BrokerRead::Read(stream) => stream,
        _ => panic!("refused"),
    };
    let (data, end) = drain(&mut open());
    assert_eq!(
        (data, end),
        (vec!["{}".to_owned()], Next::Broken("quiet too long"))
    );
    let (data, end) = drain(&mut open());
    assert_eq!((data, end), (Vec::new(), Next::Broken("chunk size")));
    fake.finish();
}

#[test]
fn chunks_are_undone_however_the_bytes_are_split() {
    use super::stream::Dechunker;

    let body = "event: status\ndata: {\"type\":\"status\",\"state\":\"connected\"}\n\n";
    let framed = chunked_stream(body, 5);
    let start = framed
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .expect("head")
        + 4;
    let framed = &framed[start..];
    for split in 1..framed.len() {
        let mut dechunker = Dechunker::default();
        let mut out = Vec::new();
        for piece in framed.chunks(split) {
            out.extend(dechunker.push(piece).expect("chunks"));
        }
        assert_eq!(String::from_utf8(out).expect("text"), body, "split {split}");
        assert!(dechunker.is_done());
    }
    // A chunk not followed by its line end is broken.
    assert!(Dechunker::default().push(b"3\r\nabcX\r\n").is_err());
}

#[test]
fn an_order_is_waited_for_as_long_as_the_broker_and_the_model_may_take() {
    let client = Client::new(Address::parse("http://127.0.0.1:9").expect("address"));
    assert_eq!(client.broker_limits(), Limits::BROKER);
}

#[test]
fn a_practice_order_goes_to_the_one_place_route_marked_practice() {
    use crate::live::book::Contract;
    use crate::practice_order::{Answer, Ticket};
    use flinttrade_core::codes::Side;

    let call = Contract {
        symbol: "NIFTY22DEC2626000CE".to_owned(),
        exchange: "NFO",
        lot_size: 65,
        option: true,
        instrument: "NFO:50112".parse().expect("id"),
        price_step: "0.05".parse().ok(),
    };
    let ticket = Ticket::new(&call, Side::Buy, 2, "181.10".parse().expect("price"));
    let fake = Fake::start(vec![
        Reply::Sized(
            200,
            r#"{"order_id":"SB-7","status":"PENDING","message":"Resting"}"#.to_owned(),
        ),
        // The engine's own refusal of a session that is not Practice.
        Reply::Sized(
            403,
            r#"{"status":"error","message":"X-FlintTrade-Mode does not match the authenticated mode"}"#
                .to_owned(),
        ),
        recorded("session_ended"),
        Reply::Hang,
    ]);
    let client = fake.client();
    let session = recorded_session();
    assert_eq!(
        client.place_order(&session, &ticket),
        Ok(Answer::Placed {
            order_id: "SB-7".to_owned(),
            resting: true,
            warning: String::new(),
        })
    );
    assert_eq!(
        client.place_order(&session, &ticket),
        Ok(Answer::Refused(
            "X-FlintTrade-Mode does not match the authenticated mode".to_owned()
        ))
    );
    assert_eq!(
        client.place_order(&session, &ticket),
        Err(LinkError::SessionEnded)
    );
    // It went out and the line closed: whether it was placed is not known.
    assert_eq!(client.place_order(&session, &ticket), Ok(Answer::Unknown));
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 4, "nothing retried");
    for request in &seen {
        assert!(request.starts_with("POST /api/v1/orders/place HTTP/1.1\r\n"));
        assert!(request.contains("X-FlintTrade-Mode: practice\r\n"));
        assert!(request.contains("Authorization: Bearer "));
        assert!(!request.contains("X-API-Key"));
        let body = request.split("\r\n\r\n").nth(1).expect("body");
        let sent: Value = serde_json::from_str(body).expect("json body");
        assert_eq!(
            sent,
            serde_json::json!({
                "symbol": "NIFTY22DEC2626000CE",
                "exchange": "NFO",
                "action": "BUY",
                "quantity": 130,
                "lot_size": 65,
                "product": "MIS",
                "order_type": "LIMIT",
                "price": "181.10",
                "instrument": "NFO:50112",
            })
        );
    }
}

#[test]
fn with_no_engine_a_practice_order_is_not_sent() {
    use crate::live::book::Contract;
    use crate::practice_order::Ticket;
    use flinttrade_core::codes::Side;

    // A port nobody listens on.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = Address::from_socket(listener.local_addr().expect("addr")).expect("loopback");
    drop(listener);
    let client = Client::with_limits(
        address,
        Limits {
            connect: Duration::from_millis(300),
            total: Duration::from_millis(500),
            body: 1024,
        },
    );
    let future = Contract {
        symbol: "NIFTY29DEC26FUT".to_owned(),
        exchange: "NFO",
        lot_size: 65,
        option: false,
        instrument: "NFO:49229".parse().expect("id"),
        price_step: "0.05".parse().ok(),
    };
    let ticket = Ticket::new(&future, Side::Sell, 1, "26102.35".parse().expect("price"));
    assert_eq!(
        client.place_order(&recorded_session(), &ticket),
        Err(LinkError::NotRunning)
    );
}

#[test]
fn the_brokers_loans_are_asked_for_only_with_margin_funded_shares() {
    use super::client::Held;

    let ok = |data: &str| {
        Reply::Sized(
            200,
            format!(r#"{{"status":"success","data":{data},"read_at":"2026-12-29T10:41:00"}}"#),
        )
    };
    let accounts =
        r#"{"accounts":[{"adapter_id":"upstox","account_id":"main","has_session":true}]}"#;
    let closed = || Reply::Sized(503, String::from("{}"));
    let position = |quantity: &str| {
        ok(&format!(
            r#"{{"rows":[{{"symbol":"ITC","exchange":"NSE","product":"MTF",
            "quantity":"{quantity}"}}],"unread":[]}}"#
        ))
    };
    let fake = Fake::start(vec![
        closed(),
        ok(accounts),
        closed(),
        closed(),
        position("100"),
        ok(
            r#"{"estimate":true,"value":"40000","own":"10000","loan":"30000",
            "interest_a_day":null,"rate":{"source":"page","read_on":"2026-12-28"},
            "positions":[]}"#,
        ),
        // Sold again: nothing is lent.
        closed(),
        ok(accounts),
        closed(),
        closed(),
        position("0"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let now = flinttrade_core::ist::IstDateTime::new(
        time::macros::date!(2026 - 12 - 29),
        time::macros::time!(10:41),
    );
    let read = || {
        let read = client
            .portfolio_and_loans(&session, None, now)
            .expect("read");
        read.held.expect("the account").loans
    };
    let Some(Held::Read(told)) = read() else {
        panic!("the loans");
    };
    assert_eq!(told.loan, Some(30_000.into()));
    assert_eq!(told.interest_a_day, None);
    assert_eq!(read(), None);
    let (seen, _) = fake.finish();
    assert_eq!(seen.len(), 11);
    assert!(seen[5].starts_with("GET /api/v1/native/accounts/upstox/main/mtf-loans HTTP"));
}

#[test]
fn the_portfolio_reads_the_primary_account_and_says_why_a_part_is_missing() {
    use super::client::{AccountId, Held, Part};

    let ok = |data: &str| {
        Reply::Sized(
            200,
            format!(r#"{{"status":"success","data":{data},"read_at":"2026-12-29T10:41:00"}}"#),
        )
    };
    let accounts = r#"{"accounts":[
        {"adapter_id":"zerodha","account_id":"second one","has_session":true},
        {"adapter_id":"upstox","account_id":"main","has_session":true,"is_primary":true},
        {"adapter_id":"dhan","account_id":"out","has_session":false}]}"#;
    let refused = |reason: &str| {
        Reply::Sized(
            409,
            format!(r#"{{"error":"account_read_unavailable","reason":"{reason}"}}"#),
        )
    };
    let brokers = || Reply::Sized(503, String::from("{}"));
    let fake = Fake::start(vec![
        brokers(),
        ok(accounts),
        refused("maintenance"),
        ok(
            r#"{"rows":[{"symbol":"ITC","exchange":"NSE","instrument":"NSE_EQ|INE154A01025",
            "isin":"INE154A01025","quantity":"10","awaiting_delivery":"0","used":"0",
            "pledged":"0","haircut":null,"average_price":"400.5","last_price":null,
            "close_price":null,"pnl":null}],"unread":[{"row":1,"field":"quantity"}]}"#,
        ),
        refused("sign_in_needed"),
        // The one picked, whose broker the engine cannot read.
        brokers(),
        ok(accounts),
        Reply::Sized(404, String::from("{}")),
        refused("too_fast"),
        Reply::Sized(403, String::from(r#"{"error":"account_scope_required"}"#)),
        // One that is signed out is not asked for.
        brokers(),
        ok(accounts),
        // The session ended on the way.
        brokers(),
        Reply::Sized(401, String::from("{}")),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let now = flinttrade_core::ist::IstDateTime::new(
        time::macros::date!(2026 - 12 - 29),
        time::macros::time!(10:41),
    );
    let id = |adapter: &str, account: &str| AccountId {
        adapter: adapter.into(),
        account: account.into(),
    };

    let read = client.portfolio(&session, None, now).expect("read");
    assert_eq!(read.catalogue, Part::NotOpen);
    let held = read.held.expect("the primary account");
    assert_eq!(held.id, id("upstox", "main"));
    assert_eq!(held.funds, Held::Closed);
    let holdings = held.holdings.read().expect("holdings");
    assert_eq!((holdings.rows.len(), holdings.unread.len()), (1, 1));
    assert_eq!(holdings.rows[0].last_price, None);
    assert_eq!(held.positions, Held::SignInNeeded);

    let picked = id("zerodha", "second one");
    let read = client
        .portfolio(&session, Some(&picked), now)
        .expect("read");
    let held = read.held.expect("the picked account");
    assert_eq!(held.id, picked);
    assert_eq!(held.funds, Held::Unsupported);
    assert_eq!(held.holdings, Held::NoAnswer);
    assert_eq!(held.positions, Held::NotAllowed);

    let read = client
        .portfolio(&session, Some(&id("dhan", "out")), now)
        .expect("read");
    assert_eq!(read.held, None);

    assert_eq!(
        client.portfolio(&session, None, now),
        Err(LinkError::SessionEnded)
    );
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 14);
    assert!(seen[7].starts_with("GET /api/v1/native/accounts/zerodha/second%20one/funds HTTP"));
    assert!(seen.iter().all(|request| request.starts_with("GET ")));
}

#[test]
fn a_broker_sign_in_sends_what_was_typed_once_and_reads_why_not() {
    use super::client::{AccountChange, AccountId, SignInAsk, new_change};
    use flinttrade_view::broker_sign_in::Problem;
    use zeroize::Zeroizing;

    let receipt = |state: &str, runtime: &str| {
        Reply::Sized(
            200,
            format!(r#"{{"receipt":{{"state":"{state}"}},"runtimeStatus":"{runtime}"}}"#),
        )
    };
    let refused =
        |status: u16, code: &str| Reply::Sized(status, format!(r#"{{"error":"{code}"}}"#));
    let fake = Fake::start(vec![
        Reply::Sized(
            200,
            r#"{"status":"success","data":{"auth_url":"https://api.upstox.com/x","state":"s"}}"#
                .to_owned(),
        ),
        refused(409, "account_fresh_sign_in_needed"),
        receipt("committed", "session_present"),
        receipt("committed", "session_present"),
        refused(502, "account_sign_in_refused"),
        receipt("rejected", "session_unavailable"),
        receipt("authentication_unknown", "blocked"),
        receipt("committed", "session_unavailable"),
        Reply::Sized(502, "Bad gateway".to_owned()),
        Reply::Sized(401, "{}".to_owned()),
    ]);
    let (client, session) = (fake.client(), recorded_session());
    let id = AccountId {
        adapter: "upstox".into(),
        account: "AB:1".into(),
    };
    let typed = [
        ("api_key".to_owned(), Zeroizing::new(b"key\"1".to_vec())),
        ("api_secret".to_owned(), Zeroizing::new(b"hidden".to_vec())),
    ];
    let new = SignInAsk {
        id: &id,
        label: "Mine",
        fresh: true,
        given: &typed,
    };
    let again = SignInAsk {
        id: &id,
        label: "Mine",
        fresh: false,
        given: &[],
    };
    assert!(!format!("{new:?}").contains("hidden"));
    assert_eq!(
        client.broker_page(&session, &new),
        Ok(AccountChange::Done("https://api.upstox.com/x".to_owned()))
    );
    assert_eq!(
        client.broker_page(&session, &again),
        Ok(AccountChange::Refused(Problem::FreshNeeded))
    );
    let once = new_change().expect("a number");
    let answers = [
        (&new, Ok(AccountChange::Done(()))),
        (&again, Ok(AccountChange::Done(()))),
        (&new, Ok(AccountChange::Refused(Problem::Refused))),
        (&new, Ok(AccountChange::Refused(Problem::Refused))),
        (&new, Ok(AccountChange::Refused(Problem::Unconfirmed))),
    ];
    for (ask, wanted) in answers {
        assert_eq!(client.sign_in_account(&session, ask, &once), wanted);
    }
    assert_eq!(
        client.remove_account(&session, &id, &once),
        Ok(AccountChange::Done(()))
    );
    assert_eq!(
        client.remove_account(&session, &id, &once),
        Err(LinkError::NotRunning)
    );
    assert_eq!(
        client.remove_account(&session, &id, &once),
        Err(LinkError::SessionEnded)
    );

    let (seen, _) = fake.finish();
    let body = |i: usize| -> Value {
        serde_json::from_str(seen[i].split("\r\n\r\n").nth(1).expect("a body")).expect("json")
    };
    assert!(seen[0].starts_with("POST /api/v1/native/oauth/start HTTP"));
    assert_eq!(
        body(0),
        serde_json::json!({"adapter_id": "upstox", "account_id": "AB:1", "label": "Mine",
            "api_key": "key\"1", "api_secret": "hidden"})
    );
    assert!(seen[2].starts_with("POST /api/v1/native/accounts HTTP"));
    assert!(seen[2].contains(&format!("Idempotency-Key: {once}\r\n")));
    assert_eq!(
        body(2)["credentials"],
        serde_json::json!({"api_key": "key\"1", "api_secret": "hidden"})
    );
    // An account the engine has goes by its address alone.
    assert!(seen[3].starts_with("POST /api/v1/native/accounts/upstox/AB%3A1/login HTTP"));
    assert_eq!(body(3), serde_json::json!({}));
    assert!(seen[7].starts_with("DELETE /api/v1/native/accounts/upstox/AB%3A1 HTTP"));
    // A version-4 UUID, a new one each time.
    assert_eq!((once.len(), &once[14..15]), (36, "4"));
    assert_ne!(new_change(), Some(once));
}

/// The engine's public status part way through a first setup.
fn setup_status(vault_open: bool, finished: bool) -> Reply {
    let mut body: Value = serde_json::from_str(&vector("auth_status").1).expect("json");
    body["data"]["vault_open"] = vault_open.into();
    body["data"]["setup_finished"] = finished.into();
    Reply::Sized(200, body.to_string())
}

fn sent_body(request: &str) -> Value {
    let body = request.split("\r\n\r\n").nth(1).expect("body");
    serde_json::from_str(body).expect("JSON body")
}

#[test]
fn a_sale_is_approved_on_a_page_and_nothing_else_is_sent() {
    use super::client::{AccountId, Held};
    use crate::selling::{Need, to_approve};

    let ok = |data: &str| Reply::Sized(200, format!(r#"{{"status":"success","data":{data}}}"#));
    let own = "/api/v1/native/accounts/approval/ab12";
    let fake = Fake::start(vec![
        ok(
            r#"{"needed":true,"way":"page","pin":true,"shares":{"unread":[],"rows":[
            {"isin":"INE154A01025","held":"10","approved":"4"}]}}"#,
        ),
        Reply::Sized(
            409,
            r#"{"error":"account_read_unavailable","reason":"maintenance"}"#.to_owned(),
        ),
        ok(r#"{"sent":true}"#),
        ok(&format!(r#"{{"url":"{own}"}}"#)),
        ok(r#"{"url":"http://elsewhere.example/"}"#),
        Reply::Sized(
            409,
            r#"{"error":"account_approval_unavailable","reason":"sign_in_needed"}"#.to_owned(),
        ),
        Reply::Sized(404, "{}".to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let id = AccountId {
        adapter: "dhan".to_owned(),
        account: "11 00".to_owned(),
    };
    let read = client.selling(&session, &id).expect("read");
    assert_eq!(read.need(), Some(Need::Page { pin: true }));
    assert_eq!(read.holdings, Held::Closed);
    let shares = to_approve(&read.shares());
    assert_eq!(client.send_pin(&session, &id), Ok(Held::Read(())));
    let page = client.approval_page(&session, &id, &shares).expect("page");
    assert!(matches!(page, Held::Read(Some(url)) if url.ends_with(own)));
    let odd = client.approval_page(&session, &id, &shares);
    assert_eq!(odd, Ok(Held::Read(None)));
    let out = client.send_pin(&session, &id);
    assert_eq!(out, Ok(Held::SignInNeeded));
    // An engine that compares nothing.
    assert_eq!(client.account_changes(&session), Ok(None));

    let seen = fake.finish().0;
    let first = |i: usize| seen[i].lines().next().unwrap_or_default().to_owned();
    let at = "/api/v1/native/accounts/dhan/11%2000/";
    assert_eq!(first(0), format!("GET {at}approval HTTP/1.1"));
    assert_eq!(first(2), format!("POST {at}approval/pin HTTP/1.1"));
    assert_eq!(first(3), format!("POST {at}approval/page HTTP/1.1"));
    let asked = serde_json::json!({"shares": [{"isin": "INE154A01025", "quantity": 6}]});
    assert_eq!(sent_body(&seen[3]), asked);
}

#[test]
fn a_new_account_is_sent_once_and_as_typed() {
    let fake = Fake::start(vec![Reply::Sized(201, vector("sign_in").1)]);
    let account = NewAccount {
        username: "asha",
        email: "asha@example.com",
        password: &typed_phrase(),
        pin: b"482915",
    };
    let session = fake.client().set_up(&account).expect("made");
    assert!(!format!("{session:?}").contains("recorded-session"));
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 1);
    assert!(seen[0].starts_with("POST /v1/auth/setup HTTP/1.1\r\n"));
    let sent = sent_body(&seen[0]);
    assert_eq!(sent["username"], "asha");
    assert_eq!(sent["email"], "asha@example.com");
    assert_eq!(
        sent["password"].as_str().map(str::as_bytes),
        Some(typed_phrase().as_slice())
    );
    assert_eq!(sent["pin"], "482915");
    assert_eq!(sent.as_object().map(serde_json::Map::len), Some(4));
}

#[test]
fn setup_refusals_are_told_apart() {
    let refused = |status: u16| {
        let fake = Fake::start(vec![Reply::Sized(status, "{}".to_owned())]);
        let answer = fake.client().resume_setup(&typed_phrase(), None);
        let (_, connections) = fake.finish();
        assert_eq!(connections, 1, "{status} was not sent again");
        answer.expect_err("refused")
    };
    assert_eq!(refused(401), SetupError::Wrong);
    assert_eq!(refused(429), SetupError::TooManyTries);
    assert_eq!(refused(503), SetupError::NotRunning);
    assert!(matches!(refused(418), SetupError::Failed(_)));
    let fake = Fake::start(vec![Reply::Sized(409, "{}".to_owned())]);
    let account = NewAccount {
        username: "asha",
        email: "asha@example.com",
        password: &typed_phrase(),
        pin: b"482915",
    };
    assert_eq!(
        fake.client().set_up(&account).expect_err("one exists"),
        SetupError::Exists
    );
    fake.finish();
}

#[test]
fn finishing_setup_opens_a_shut_vault_with_a_new_secret_each_time() {
    let mut secrets = Vec::new();
    for _ in 0..2 {
        let done = || Reply::Sized(200, "{\"status\":\"success\",\"data\":{}}".to_owned());
        let fake = Fake::start(vec![
            recorded("alive"),
            setup_status(false, false),
            done(),
            done(),
        ]);
        fake.client()
            .finish_setup(&recorded_session())
            .expect("finished");
        let (seen, _) = fake.finish();
        assert!(seen[2].starts_with("POST /v1/auth/setup/vault HTTP/1.1\r\n"));
        assert!(seen[3].starts_with("POST /v1/auth/setup/complete HTTP/1.1\r\n"));
        assert!(seen[2].contains("Authorization: Bearer "));
        let sent = sent_body(&seen[2]);
        let secret = sent["master_password"].as_str().expect("secret").to_owned();
        assert_eq!(secret.len(), 64);
        assert!(secret.bytes().all(|b| b.is_ascii_hexdigit()));
        secrets.push(secret);
    }
    assert_ne!(secrets[0], secrets[1]);
}

#[test]
fn finishing_setup_again_leaves_an_open_vault_alone() {
    let done = Reply::Sized(200, "{\"status\":\"success\",\"data\":{}}".to_owned());
    let fake = Fake::start(vec![recorded("alive"), setup_status(true, false), done]);
    fake.client()
        .finish_setup(&recorded_session())
        .expect("finished");
    let (seen, _) = fake.finish();
    assert!(seen[2].starts_with("POST /v1/auth/setup/complete HTTP/1.1\r\n"));

    let fake = Fake::start(vec![recorded("alive"), setup_status(true, true)]);
    fake.client()
        .finish_setup(&recorded_session())
        .expect("finished already");
    let (seen, _) = fake.finish();
    assert_eq!(seen.len(), 2);

    // A vault that will not open stops there: setup is not marked done.
    let fake = Fake::start(vec![
        recorded("alive"),
        setup_status(false, false),
        Reply::Sized(500, "{}".to_owned()),
    ]);
    assert!(matches!(
        fake.client().finish_setup(&recorded_session()),
        Err(SetupError::Failed(_))
    ));
    let (seen, connections) = fake.finish();
    assert_eq!((seen.len(), connections), (3, 3));
}

#[test]
fn the_agent_is_asked_once_marked_practice_and_its_answers_are_told_apart() {
    use super::client::AgentAnswer;
    use flinttrade_view::agent::{Stage, StartForm};

    let mut form = StartForm::default();
    form.typed("symbols", "TCS".to_owned());
    let start = form.start().expect("a start");
    let fake = Fake::start(vec![
        Reply::Sized(
            202,
            r#"{"status":"success","data":{"status":"starting","run_id":"r1"}}"#.to_owned(),
        ),
        Reply::Sized(
            409,
            r#"{"status":"error","message":"A Practice agent worker is still owned; stop it first"}"#
                .to_owned(),
        ),
        Reply::Hang,
        recorded("session_ended"),
        Reply::Sized(
            200,
            r#"{"status":"success","data":{"status":"stopping"}}"#.to_owned(),
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let Ok(AgentAnswer::Taken(state)) = client.start_agent(&session, &start) else {
        panic!("started");
    };
    assert_eq!(state.stage(), Stage::Starting);
    assert_eq!(
        client.start_agent(&session, &start),
        Ok(AgentAnswer::Refused(Some(
            "A Practice agent worker is still owned; stop it first".to_owned()
        )))
    );
    // It went out and the line closed: it may be at work.
    assert_eq!(
        client.start_agent(&session, &start),
        Ok(AgentAnswer::Unknown)
    );
    assert_eq!(client.stop_agent(&session), Err(LinkError::SessionEnded));
    let Ok(AgentAnswer::Taken(state)) = client.stop_agent(&session) else {
        panic!("stopped");
    };
    assert_eq!(state.stage(), Stage::Stopping);
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 5, "nothing retried");
    let body = |request: &str| -> Value {
        serde_json::from_str(request.split("\r\n\r\n").nth(1).expect("body")).expect("json")
    };
    for request in &seen {
        let path = if body(request).get("symbols").is_some() {
            "start"
        } else {
            "stop"
        };
        assert!(request.starts_with(&format!("POST /api/v1/ai/agent/{path} HTTP/1.1\r\n")));
        assert!(request.contains("X-FlintTrade-Mode: practice\r\n"));
        assert!(request.contains("Authorization: Bearer "));
    }
    assert_eq!(body(&seen[0])["mode"], "practice");
    assert_eq!(body(&seen[0])["symbols"], serde_json::json!(["TCS"]));
    let last = seen.last().expect("the stop");
    assert_eq!(body(last), serde_json::json!({"square_off": true}));
}

#[test]
fn strategies_are_listed_saved_removed_and_brought_back() {
    use super::client::Kept;

    let ok = |data: &str| Reply::Sized(200, format!(r#"{{"status":"success","data":{data}}}"#));
    let fake = Fake::start(vec![
        ok(
            r#"{"strategies":[{"id":7,"name":"EMA cross","latest":2,"platform":"pine","created_ms":1,"updated_ms":2},{"id":3,"name":"Mine","latest":1,"platform":null,"created_ms":1,"updated_ms":1}]}"#,
        ),
        Reply::Sized(
            201,
            r#"{"status":"success","data":{"id":8,"version":1}}"#.to_owned(),
        ),
        ok(r#"{"id":8}"#),
        ok(r#"{"id":8}"#),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let Ok(Kept::Done(list)) = client.strategy_files(&session) else {
        panic!("the list");
    };
    assert_eq!(list.strategies[0].platform.as_deref(), Some("pine"));
    assert_eq!(list.strategies[1].platform, None);
    let Ok(Kept::Done(saved)) = client.save_strategy(&session, br#"{"strategy":{}}"#) else {
        panic!("saved");
    };
    assert_eq!((saved.id, saved.version), (8, 1));
    assert_eq!(client.remove_strategy(&session, 8), Ok(Kept::Done(())));
    assert_eq!(client.restore_strategy(&session, 8), Ok(Kept::Done(())));
    let (seen, _) = fake.finish();
    for (request, line) in seen.iter().zip([
        "GET /api/v1/strategy-files HTTP",
        "POST /api/v1/strategy-files HTTP",
        "DELETE /api/v1/strategy-files/8 HTTP",
        "POST /api/v1/strategy-files/8/restore HTTP",
    ]) {
        assert!(request.starts_with(line), "{request}");
        assert!(!request.to_lowercase().contains("x-flinttrade-mode"));
    }
    assert!(seen[1].ends_with(r#"{"strategy":{}}"#));
}

#[test]
fn a_strategy_is_opened_changed_and_its_versions_are_read() {
    use super::client::{Kept, StrategyChange};
    use flinttrade_strategy::{StrategyFile, file::CandleSize};

    let file = StrategyFile::new("Mine", CandleSize::Minutes(5));
    let ok = |data: serde_json::Value| {
        let body = serde_json::json!({"status": "success", "data": data});
        Reply::Sized(200, body.to_string())
    };
    let opened =
        |version: i64| ok(serde_json::json!({"id": 7, "version": version, "strategy": file}));
    let fake = Fake::start(vec![
        opened(3),
        opened(1),
        ok(
            serde_json::json!({"versions": [{"number": 3, "saved_ms": 9}, {"number": 1, "saved_ms": 2}]}),
        ),
        ok(serde_json::json!({"id": 7, "version": 4})),
        Reply::Sized(
            409,
            r#"{"status":"error","code":"strategy_changed","message":"Not saved.","latest":5}"#
                .to_owned(),
        ),
        Reply::Hang,
    ]);
    let client = fake.client();
    let session = recorded_session();
    for (number, version) in [(None, 3), (Some(1), 1)] {
        let Ok(Kept::Done(opened)) = client.strategy_file(&session, 7, number) else {
            panic!("opened");
        };
        assert_eq!((opened.version, &opened.strategy), (version, &file));
    }
    let Ok(Kept::Done(list)) = client.strategy_versions(&session, 7) else {
        panic!("versions");
    };
    assert_eq!(list.versions[1].number, 1);
    let change = |after| client.change_strategy(&session, 7, after, &file);
    assert!(matches!(
        change(3),
        Ok(Kept::Done(StrategyChange::Saved(saved))) if saved.version == 4
    ));
    assert_eq!(change(4), Ok(Kept::Done(StrategyChange::Newer(5))));
    assert_eq!(change(5), Ok(Kept::Unknown));
    let (seen, _) = fake.finish();
    for (request, line) in seen.iter().zip([
        "GET /api/v1/strategy-files/7 HTTP",
        "GET /api/v1/strategy-files/7/versions/1 HTTP",
        "GET /api/v1/strategy-files/7/versions HTTP",
        "PUT /api/v1/strategy-files/7 HTTP",
    ]) {
        assert!(request.starts_with(line), "{request}");
        assert!(!request.to_lowercase().contains("x-flinttrade-mode"));
    }
    let sent = seen[3].split("\r\n\r\n").nth(1).expect("a body");
    let sent: serde_json::Value = serde_json::from_str(sent).expect("JSON");
    assert_eq!(sent["after"], 3);
    assert_eq!(sent["strategy"]["name"], "Mine");
}

#[test]
fn a_strategy_not_saved_says_why_and_a_lost_answer_is_not_a_refusal() {
    use super::client::Kept;

    let fake = Fake::start(vec![
        Reply::Sized(
            413,
            r#"{"status":"error","code":"origin_too_large","message":"Not saved. Too large."}"#
                .to_owned(),
        ),
        // An engine without these paths, and a strategy that is gone.
        Reply::Sized(
            404,
            r#"{"status":"error","message":"Not Found"}"#.to_owned(),
        ),
        Reply::Sized(
            404,
            r#"{"status":"error","code":"strategy_not_found","message":"Gone."}"#.to_owned(),
        ),
        Reply::Hang,
        Reply::Hang,
        recorded("session_ended"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    assert_eq!(
        client.save_strategy(&session, b"{}"),
        Ok(Kept::Refused(Some("Not saved. Too large.".to_owned())))
    );
    assert_eq!(client.strategy_files(&session), Ok(Kept::NotKept));
    assert_eq!(
        client.remove_strategy(&session, 4),
        Ok(Kept::Refused(Some("Gone.".to_owned())))
    );
    assert_eq!(client.save_strategy(&session, b"{}"), Ok(Kept::Unknown));
    assert!(client.strategy_files(&session).is_err());
    assert_eq!(
        client.save_strategy(&session, b"{}"),
        Err(LinkError::SessionEnded)
    );
}

#[test]
fn a_saved_strategy_is_started_and_stopped_in_practice_only() {
    use super::client::Tested;
    use flinttrade_view::engine::AtWork;

    let ok = |status: u16, data: &str| {
        Reply::Sized(status, format!(r#"{{"status":"ok","data":{data}}}"#))
    };
    let run = |state: &str, more: &str| {
        format!(
            r#"{{"id":2,"strategy":3,"version":null,"name":"Cross","exchange":"NSE","symbol":"ITC","product":"MIS","candle":"5m","started":"2026-12-30T10:00:00.123+05:30","state":"{state}","reason":null,"message":null,"problem":null,"position":{{"side":"buy","units":"3","average_price":"410.5","since":"2026-12-30T10:05:02+05:30"}},"waiting_entries":0,"last_candle":"2026-12-30T10:00:00+05:30","price":"411","profit":"1.5"{more}}}"#
        )
    };
    let fake = Fake::start(vec![
        ok(202, &run("preparing", "")),
        ok(200, &format!(r#"{{"runs":[{}]}}"#, run("running", ""))),
        ok(
            200,
            &run(
                "running",
                r#","orders":[{"state":"filled","side":"buy","units":"3","price":"410.5","reason":"entry","at":"2026-12-30T10:05:02+05:30"},{"state":"skipped","id":"long","code":"no_size","at":"2026-12-30T10:00:02+05:30"}]"#,
            ),
        ),
        ok(200, &run("stopped", "")),
        Reply::Sized(409, r#"{"error":"already_running"}"#.to_owned()),
        Reply::Sized(404, r#"{"error":"Not found"}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let body = br#"{"id":3,"exchange":"NSE","symbol":"ITC"}"#;
    assert!(matches!(
        client.start_strategy_run(&session, body),
        Ok(Tested::Told(run)) if run.state == AtWork::Preparing
    ));
    assert!(matches!(
        client.strategy_runs(&session),
        Ok(Tested::Told(list)) if list.runs[0].orders.is_empty()
    ));
    let Ok(Tested::Told(one)) = client.strategy_run(&session, 2) else {
        panic!("one at work");
    };
    assert_eq!(one.orders.len(), 2);
    assert!(one.position.is_some());
    assert!(matches!(
        client.stop_strategy_run(&session, 2, true),
        Ok(Tested::Told(run)) if run.state == AtWork::Stopped
    ));
    assert!(matches!(
        client.start_strategy_run(&session, body),
        Ok(Tested::Refused(refusal)) if refusal.error == "already_running"
    ));
    assert_eq!(client.strategy_runs(&session), Ok(Tested::NotThere));
    let (seen, _) = fake.finish();
    for (request, line, practice) in [
        (&seen[0], "POST /api/v1/strategy-runs HTTP", true),
        (&seen[1], "GET /api/v1/strategy-runs HTTP", false),
        (&seen[2], "GET /api/v1/strategy-runs/2 HTTP", false),
        (&seen[3], "POST /api/v1/strategy-runs/2/stop HTTP", true),
    ] {
        assert!(request.starts_with(line), "{request}");
        let marked = request
            .to_ascii_lowercase()
            .contains("x-flinttrade-mode: practice");
        assert_eq!(marked, practice, "{request}");
    }
    assert!(seen[3].ends_with(r#"{"close":true}"#));
}

#[test]
fn the_overnight_run_is_read_set_and_stopped() {
    use super::client::Tested;
    use flinttrade_view::engine::OvernightState;

    let told = |state: &str, stopping: bool| {
        Reply::Sized(
            200,
            format!(
                r#"{{"status":"success","data":{{"settings":{{"on":true,"start":"18:00","shares":["NSE:INE154A01025"],"strategies":[3],"forecaster":false,"broker":"upstox","money":"100000"}},"state":"{state}","stopping":{stopping},"latest":null}}}}"#
            ),
        )
    };
    let fake = Fake::start(vec![
        told("waiting", false),
        Reply::Sized(
            400,
            r#"{"error":"overnight_invalid","message":"Something is chosen twice."}"#.to_owned(),
        ),
        told("testing", true),
        Reply::Sized(409, r#"{"error":"not_running"}"#.to_owned()),
        Reply::Sized(
            200,
            r#"{"status":"success","data":{"reports":[]}}"#.to_owned(),
        ),
        Reply::Sized(404, r#"{"error":"Not found"}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let Ok(Tested::Told(overnight)) = client.overnight(&session) else {
        panic!("the run");
    };
    assert_eq!(overnight.state, OvernightState::Waiting);
    assert!(matches!(
        client.set_overnight(&session, &overnight.settings),
        Ok(Tested::Refused(refusal)) if refusal.message.is_some()
    ));
    assert!(matches!(
        client.stop_overnight(&session),
        Ok(Tested::Told(overnight)) if overnight.stopping
    ));
    assert!(matches!(
        client.stop_overnight(&session),
        Ok(Tested::Refused(refusal)) if refusal.error == "not_running"
    ));
    assert!(matches!(
        client.overnight_reports(&session),
        Ok(Tested::Told(kept)) if kept.reports.is_empty()
    ));
    // An older engine.
    assert_eq!(client.overnight(&session), Ok(Tested::NotThere));
    let (seen, _) = fake.finish();
    assert!(seen[1].starts_with("PUT /api/v1/overnight HTTP/1.1"));
    assert!(seen[1].contains(r#""money":"100000""#), "{}", seen[1]);
    assert!(seen[2].starts_with("POST /api/v1/overnight/stop HTTP/1.1"));
    assert!(seen[4].starts_with("GET /api/v1/overnight/reports HTTP/1.1"));
}

#[test]
fn ready_strategies_a_record_and_option_tests_read_as_the_engine_writes_them() {
    use super::client::Tested;
    use crate::option_test::OptionTest;
    use flinttrade_view::option_test::OptionResult;
    let ok = |status: u16, data: &str| {
        Reply::Sized(status, format!(r#"{{"status":"ok","data":{data}}}"#))
    };
    let fake = Fake::start(vec![
        ok(
            200,
            r#"{"tested_on":{"from":"2023-01-11","to":"2025-12-31","shares":["ITC"],"money_each":100000},"strategies":[{"code":"average_cross","name":"Average cross","works":"W","loses":"L","candle":"1d","closes_each_day":false,"text":"T","result":{"passed":false,"failed":["random_entries","many_tries"],"trades":180,"net":329820,"simple":508879,"beats_simple":false,"random_did_better":0.994}}]}"#,
        ),
        ok(
            200,
            r#"{"strategy":3,"versions":[{"version":2,"name":"Cross","settings":{"fast":12},"exchange":"NSE","symbol":"ITC","product":"MIS","from":"2026-12-24T10:05:00+05:30","to":"2026-12-24T10:10:00+05:30","score":{"trades":1,"wins":1,"net":"12.50","charges":"2.10","best":"12.50","worst":"12.50","worst_fall":"0","unknown":0,"open":1,"entries":2,"refused":{"no_size":3}},"trades":[{"is_long":true,"units":"5","opened":"2026-12-24T10:05:00+05:30","entry":"410","closed":"2026-12-24T10:10:00+05:30","exit":null,"charges":"2.10","result":null,"reason":"closed_elsewhere"}]}]}"#,
        ),
        ok(202, r#"{"id":5,"state":"prices"}"#),
        ok(
            200,
            r#"{"id":5,"state":"done","result":{"kind":"options","shape":"short_straddle","net":"-120.5","charges":"80","slippage":"12","won":0,"worst":"-120.5","luck":1.0,"skipped":{"no_entry":2},"untraded_closes":0,"brokerage_left_out":4,"later_brokerage":0,"estimated_charges":0,"rounds":[{"opened_at":"2026-12-24T09:20:00+05:30","closed_at":"2026-12-24T15:15:00+05:30","expiry":"2026-12-29","ended":"time","premium":"9000","gross":"-40.5","charges":"80","net":"-120.5","legs":[{"symbol":"NIFTY29DEC2626000CE","side":"SELL","units":65,"entry":"70","exit":"71","net":"-60"}]}],"as_of":"2027-01-01T10:00:00+05:30"}}"#,
        ),
        ok(
            200,
            r#"{"id":6,"state":"done","result":{"kind":"wheel","net":"100","charges":"8","holding":"-40","shares":0,"skipped":{},"brokerage_left_out":0,"later_brokerage":0,"estimated_charges":0,"steps":[{"at":"2026-12-01T09:30:00+05:30","step":"sold_put","symbol":"ITC29DEC26400PE","price":"4.5","units":1600}]}}"#,
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let Ok(Tested::Told(ready)) = client.ready_strategies(&session) else {
        panic!("the ready strategies");
    };
    assert_eq!(ready.strategies[0].result.failed.len(), 2);
    let Ok(Tested::Told(record)) = client.strategy_record(&session, 3) else {
        panic!("the record");
    };
    let version = &record.versions[0];
    assert_eq!(
        (version.score.open, version.score.refused["no_size"]),
        (1, 3)
    );
    assert_eq!(version.trades[0].exit, None);
    assert!(matches!(
        client.start_option_test(&session, OptionTest::Legs, b"{}"),
        Ok(Tested::Told(test)) if test.id == 5
    ));
    let found = |id| match client.strategy_test::<OptionResult>(&session, id) {
        Ok(Tested::Told(test)) => *test.result.expect("a result"),
        other => panic!("{other:?}"),
    };
    assert!(matches!(
        found(5),
        OptionResult::Options(rounds) if rounds.rounds[0].legs.len() == 1
    ));
    assert!(matches!(found(6), OptionResult::Wheel(wheel) if wheel.steps[0].units == 1600));
}

#[test]
fn a_strategy_test_is_started_followed_and_stopped() {
    use super::client::Tested;
    use flinttrade_view::engine::{DownloadState, TestLabel, TestState};

    let ok = |status: u16, data: &str| {
        Reply::Sized(status, format!(r#"{{"status":"ok","data":{data}}}"#))
    };
    let trade = r#"{"side":"buy","units":"3","entry_time":"2026-12-24T10:05:00+05:30","entry_price":"410.5","exit_time":"2026-12-24T10:10:00+05:30","exit_price":"411","exit_reason":"target"}"#;
    let fake = Fake::start(vec![
        ok(202, r#"{"id":4,"state":"prices"}"#),
        ok(200, r#"{"id":4,"state":"prices","done":2,"of":12}"#),
        ok(
            200,
            &format!(
                r#"{{"id":4,"state":"done","result":{{"instrument":"NSE:INE154A01025","candle":"5m","candles":75,"first":"2026-12-24T10:05:00+05:30","last":"2026-12-24T15:25:00+05:30","trades":[{trade}],"open_units":"0","refused":{{}},"skipped":{{"no_size":2}},"kind":"strategy","comparison":{{"label":"matches_except","same":9,"theirs":10,"ours":10,"outside":1,"still_open":0,"differences":[{{"kind":"exit_price","theirs":{trade},"ours":{trade}}}],"reason":null}}}}}}"#
            ),
        ),
        ok(200, r#"{"id":4,"state":"stopped"}"#),
        Reply::Sized(409, r#"{"error":"test_running"}"#.to_owned()),
        ok(
            202,
            r#"{"bytes":129000000,"state":"downloading","done":1000000}"#,
        ),
        // An engine that does not know the path.
        Reply::Sized(
            404,
            r#"{"status":"error","message":"Not Found"}"#.to_owned(),
        ),
        Reply::Sized(404, r#"{"error":"Not found"}"#.to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    assert!(matches!(
        client.start_strategy_test(&session, br#"{"id":3}"#),
        Ok(Tested::Told(test)) if test.id == 4 && test.state == TestState::Prices
    ));
    assert!(matches!(
        client.strategy_test::<flinttrade_view::engine::TestResult>(&session, 4),
        Ok(Tested::Told(test)) if (test.done, test.of) == (Some(2), Some(12))
    ));
    let Ok(Tested::Told(test)) =
        client.strategy_test::<flinttrade_view::engine::TestResult>(&session, 4)
    else {
        panic!("the result");
    };
    let result = test.result.expect("a result");
    assert_eq!((result.trades.len(), result.skipped["no_size"]), (1, 2));
    let comparison = result.comparison.expect("compared");
    assert_eq!(comparison.label, TestLabel::MatchesExcept);
    assert!(matches!(
        client.stop_strategy_test(&session, 4),
        Ok(Tested::Told(test)) if test.state == TestState::Stopped
    ));
    assert!(matches!(
        client.start_strategy_test(&session, b"{}"),
        Ok(Tested::Refused(refusal)) if refusal.error == "test_running"
    ));
    assert!(matches!(
        client.script_download(&session, true),
        Ok(Tested::Told(download)) if download.state == DownloadState::Downloading
    ));
    for _ in 0..2 {
        assert_eq!(
            client.strategy_test::<flinttrade_view::engine::TestResult>(&session, 4),
            Ok(Tested::NotThere)
        );
    }
    let (seen, _) = fake.finish();
    for (request, line) in seen.iter().zip([
        "POST /api/v1/strategy-tests HTTP",
        "GET /api/v1/strategy-tests/4 HTTP",
        "GET /api/v1/strategy-tests/4 HTTP",
        "DELETE /api/v1/strategy-tests/4 HTTP",
        "POST /api/v1/strategy-tests HTTP",
        "POST /api/v1/strategy-tests/python HTTP",
    ]) {
        assert!(request.starts_with(line), "{request}");
        assert!(!request.to_lowercase().contains("x-flinttrade-mode"));
    }
}

#[test]
fn a_brief_is_read_asked_for_and_handed_back() {
    use super::client::Tested;

    let ok = |data: &str| Reply::Sized(200, format!(r#"{{"status":"success","data":{data}}}"#));
    let kept = r#"{"brief":{"version":"qwen, question 0123456789ab","day":"2026-12-30","known_at":"2026-12-30T08:50:00+05:30","risk":"usual","summary":"Quiet.","pauses":[],"playbooks":[]},"sources":{},"missing":["economic_calendar"]}"#;
    let fake = Fake::start(vec![
        ok("null"),
        ok(
            r#"{"question":"id1","day":"2026-12-30","name":"day_brief","system":"s","user":"{}","schema":{},"sources":{"e1":{"title":"T","symbols":[],"link":null}},"missing":[]}"#,
        ),
        ok(kept),
        Reply::Sized(
            422,
            r#"{"error":"brief_not_usable","message":"why"}"#.to_owned(),
        ),
        Reply::Sized(404, r#"{"error":"Not found"}"#.to_owned()),
    ]);
    let (client, session) = (fake.client(), recorded_session());
    assert_eq!(client.brief(&session), Ok(Tested::Told(None)));
    assert!(matches!(
        client.brief_question(&session, &["ITC".to_owned()]),
        Ok(Tested::Told(question)) if question.sources["e1"].title == "T"
    ));
    assert!(matches!(
        client.brief_answer(&session, "id1", "qwen", "{}"),
        Ok(Tested::Told(kept)) if kept.brief.model() == "qwen"
    ));
    assert!(matches!(
        client.brief_answer(&session, "id1", "qwen", "{}"),
        Ok(Tested::Refused(why)) if why.message.as_deref() == Some("why")
    ));
    assert_eq!(client.brief(&session), Ok(Tested::NotThere));
    let (seen, _) = fake.finish();
    assert!(seen[1].starts_with("POST /api/v1/brief/question HTTP"));
    assert!(seen[1].ends_with(r#"{"shares":["ITC"]}"#), "{}", seen[1]);
    assert!(seen[2].starts_with("POST /api/v1/brief/answer HTTP"));
    assert!(seen[2].contains(r#""question":"id1""#) && seen[2].contains(r#""text":"{}""#));
}

#[test]
fn backups_updates_and_reports_are_read_and_acted_on() {
    use super::client::Local;
    use crate::upkeep::{Act, Part, Standing, body};

    let standing = r#"{"status":"success","data":{"choice":"ask","chosen":false,"can_send":false,"written":null,"waiting":[{"number":"AB12","text":"What: a problem","github_issue":"https://github.com/x"}],"sent":[]}}"#;
    let told = |status: u16, text: &str| Reply::Sized(status, text.to_owned());
    let fake = Fake::start(vec![
        told(200, standing),
        told(
            409,
            r#"{"status":"error","code":"update_needs_a_yes","message":"A market is open now."}"#,
        ),
        // GitHub could not be reached: the engine itself still runs.
        told(
            502,
            r#"{"status":"error","message":"GitHub could not be reached"}"#,
        ),
        told(
            404,
            r#"{"status":"error","message":"There is no report with this number."}"#,
        ),
        told(404, r#"{"status":"error","message":"Not found"}"#),
        told(502, "<html>"),
        told(401, r#"{"status":"error","message":"Sign in first."}"#),
        told(
            401,
            r#"{"status":"error","code":"pin_wrong","message":"Not changed. Wrong PIN."}"#,
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let act = |name| Act {
        name,
        body: body(&[]),
    };
    let ask = |part: Part, act: Option<Act>| part.ask(&client, &session, act.as_ref());
    let refused = |code: Option<&str>, why: &str| {
        Ok(Local::Refused {
            code: code.map(str::to_owned),
            why: why.to_owned(),
        })
    };

    let Ok(Local::Told(Standing::Reports(reports))) = ask(Part::Reports, None) else {
        panic!("no reports");
    };
    assert_eq!(reports.waiting.len(), 1);
    assert_eq!(
        ask(Part::Updates, Some(act("install"))),
        refused(Some("update_needs_a_yes"), "A market is open now.")
    );
    assert_eq!(
        ask(Part::Updates, Some(act("look"))),
        refused(None, "GitHub could not be reached")
    );
    assert_eq!(
        ask(Part::Reports, Some(act("delete"))),
        refused(None, "There is no report with this number.")
    );
    assert_eq!(ask(Part::Backup, None), Ok(Local::NotThere));
    assert_eq!(ask(Part::Backup, None), Err(LinkError::NotRunning));
    assert_eq!(ask(Part::Backup, None), Err(LinkError::SessionEnded));
    assert_eq!(
        ask(Part::Erase, Some(act("start"))),
        refused(Some("pin_wrong"), "Not changed. Wrong PIN.")
    );

    let (seen, _) = fake.finish();
    assert!(seen[0].starts_with("GET /v1/reports "));
    assert!(seen[1].starts_with("POST /v1/updates/install "));
    assert!(seen[1].contains("application/json"));
    assert!(seen[4].starts_with("GET /v1/backups "));
}

#[test]
fn a_part_is_missing_only_when_the_host_says_this_version_has_none() {
    use flinttrade_view::engine::NOT_IN_THIS_VERSION;
    // The words are the host's own.
    let host = include_str!("../../../../../crates/host/src/proxy.rs");
    assert!(host.contains(NOT_IN_THIS_VERSION));
    let absent = format!(r#"{{"message":"{NOT_IN_THIS_VERSION}","status":"error"}}"#);
    let fake = Fake::start(vec![
        Reply::Sized(503, absent.clone()),
        // Closed for a moment, and an engine that has it.
        Reply::Sized(503, r#"{"status":"error","message":"Closing"}"#.to_owned()),
        Reply::Sized(403, absent),
    ]);
    let missing = fake.client().missing(&recorded_session());
    assert!(missing.automation);
    assert!(!missing.evaluation && !missing.agent);
    fake.finish();
}

const VAULT: &str = r#"{"status":"success","data":{"accounts":[{"adapter_id":"upstox","account_id":"AB1234567","label":"upstox","has_session":true,"is_primary":true},{"adapter_id":"dhan","account_id":"99","has_session":false}]}}"#;
const CATALOGUE: &str =
    r#"{"status":"success","data":{"brokers":[{"adapter_id":"upstox","display_name":"Upstox"}]}}"#;

#[test]
fn a_stop_is_left_and_cancelled_at_the_broker_once_and_marked_live() {
    use crate::cancel_order::CancelAnswer;
    use crate::kept_stops::{CancelKept, Form, KeptCheck, LeaveAnswer, testing};
    let told = |status: u16, text: String| Reply::Sized(status, text);
    let fake = Fake::start(vec![
        told(200, VAULT.to_owned()),
        told(200, CATALOGUE.to_owned()),
        told(200, testing::answer().to_string()),
        // This broker has no daily loss exit of its own.
        told(501, "{}".to_owned()),
        told(
            409,
            r#"{"status":"error","code":"exit_already_waiting","message":"Not sent. Orders already wait to close it."}"#.to_owned(),
        ),
        told(
            200,
            r#"{"status":"success","order_id":"G1","cancel_confirmed":false}"#.to_owned(),
        ),
        told(200, VAULT.to_owned()),
        told(200, CATALOGUE.to_owned()),
        // An engine that keeps none.
        told(404, "{}".to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let read = client.kept_exits(&session).expect("read");
    let account = &read.accounts()[0];
    // Its label is only the broker's code, which nobody typed.
    assert_eq!(account.name, "Upstox ••••4567");
    let (position, can) = read
        .position(&account.id, "NSE:SBIN:CNC")
        .expect("the position");
    let leave = Form {
        stop: "780".to_owned(),
        ..Form::of(position)
    }
    .read(&account.id, position, can)
    .expect("a stop");
    assert_eq!(
        client.leave_exit(&session, &leave),
        Ok(LeaveAnswer::Refused(
            "Not sent. Orders already wait to close it.".to_owned()
        ))
    );
    let cancel = CancelKept {
        account: account.id.clone(),
        order_id: "G1".to_owned(),
    };
    assert_eq!(
        client.cancel_kept(&session, &cancel),
        Ok(CancelAnswer::Asked)
    );
    assert_eq!(client.kept_exits(&session), Ok(KeptCheck::NotLive));

    let (seen, _) = fake.finish();
    assert!(seen[2].starts_with("POST /api/v1/orders/kept-exits "));
    assert!(seen[3].starts_with("POST /api/v1/orders/loss-exit "));
    assert!(!seen[3].contains(r#""on""#));
    assert!(seen[4].starts_with("POST /api/v1/orders/kept-exit "));
    assert!(seen[5].starts_with("POST /api/v1/orders/kept-exit-cancel "));
    for one in &seen[4..6] {
        assert!(one.to_lowercase().contains("live"), "{one}");
        assert!(one.contains(r#""account_id":"AB1234567""#), "{one}");
    }
}

#[test]
fn the_brokers_daily_loss_exit_is_turned_once_and_marked_live() {
    use crate::loss_exit::{Told, Turn};
    let told = |status: u16, text: &str| Reply::Sized(status, text.to_owned());
    let fake = Fake::start(vec![
        told(
            200,
            r#"{"status":"success","asked_for":true,"read":true,"at_broker":null,"waiting_for":null}"#,
        ),
        told(
            503,
            r#"{"status":"error","code":"loss_exit_not_ended","message":"Not changed."}"#,
        ),
        told(401, "{}"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let turn = |on| {
        let account = crate::kept_stops::testing::account();
        client.turn_loss_exit(&session, &Turn { account, on })
    };
    assert!(matches!(turn(true), Ok(Some(Told::Stands(told))) if told.asked_for));
    assert_eq!(
        turn(false),
        Ok(Some(Told::Refused("Not changed.".to_owned())))
    );
    assert_eq!(turn(true), Err(LinkError::SessionEnded));
    let (seen, _) = fake.finish();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].starts_with("POST /api/v1/orders/loss-exit "));
    assert!(seen[0].contains(r#""on":true"#) && seen[1].contains(r#""on":false"#));
    assert!(seen.iter().all(|one| one.to_lowercase().contains("live")));
}

#[test]
fn live_orders_are_read_for_each_signed_in_account_and_a_failure_hides_nothing() {
    let told = |status: u16, text: &str| Reply::Sized(status, text.to_owned());
    let brackets = r#"{"status":"success","brackets":[{"id":"b","symbol":"SBIN","exchange":"NSE","exit_action":"SELL","exit":"stop_loss","price":"790","trigger_price":"800","quantity":10,"filled":10,"unprotected":10,"state":"unprotected","code":"exit_rejected"}]}"#;
    let fake = Fake::start(vec![
        told(200, VAULT),
        told(200, CATALOGUE),
        told(
            503,
            r#"{"status":"error","code":"orders_unavailable","message":"The orders at the broker could not be read. Try again in a moment."}"#,
        ),
        told(200, brackets),
        told(200, VAULT),
        told(200, CATALOGUE),
        told(
            409,
            r#"{"status":"error","code":"live_only","message":"Practice orders always get a clear answer."}"#,
        ),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let read = client.live_check(&session).expect("read");
    let LiveCheck::Accounts(all) = &read else {
        panic!("not live");
    };
    assert_eq!(all.len(), 1, "the one that is signed out is not asked");
    assert_eq!(all[0].name, "Upstox ••••4567");
    assert_eq!(
        read.unread().map(|(_, why)| why).collect::<Vec<_>>(),
        ["The orders at the broker could not be read. Try again in a moment."]
    );
    assert_eq!(read.alert().expect("shown").words(), "No stop: 10 units");
    assert_eq!(client.live_check(&session), Ok(LiveCheck::NotLive));

    let (seen, _) = fake.finish();
    assert!(seen[2].starts_with("POST /api/v1/orders/unclear "));
    assert!(seen[2].contains(r#""account_id":"AB1234567""#));
    assert!(seen[3].starts_with("POST /api/v1/orders/brackets "));
}

#[test]
fn a_word_on_an_order_is_sent_once_and_a_lost_answer_is_not_a_yes() {
    let told = |status: u16, text: &str| Reply::Sized(status, text.to_owned());
    let fake = Fake::start(vec![
        told(
            200,
            r#"{"status":"success","message":"Settled.","still_unclear":0}"#,
        ),
        told(
            409,
            r#"{"status":"error","code":"orders_changed","message":"The orders at the broker have changed since you looked. Look again."}"#,
        ),
        told(200, "<html>"),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let word = Word {
        account: AccountId {
            adapter: "upstox".into(),
            account: "A1".into(),
        },
        id: "a-1".into(),
        seen: vec!["7".into()],
        found: None,
    };
    assert_eq!(
        client.settle_order(&session, &word),
        Ok(Some(Ok("Settled.".into())))
    );
    assert!(matches!(
        client.settle_order(&session, &word),
        Ok(Some(Err(why))) if why.contains("Look again")
    ));
    assert_eq!(client.settle_order(&session, &word), Ok(None));
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 3);
    assert!(seen[0].starts_with("POST /api/v1/orders/settle "));
    assert!(seen[0].contains(r#""found":null"#));
}

#[test]
fn a_step_to_live_and_back_swaps_the_session_and_keeps_the_name() {
    let live = r#"{"status":"success","data":{"token":"second","mode":"live",
        "live_mode_unlocked":true,"expires_at":"2026-12-31T08:00:00+05:30"}}"#;
    let back = r#"{"status":"success","data":{"token":"third","mode":"practice",
        "live_mode_unlocked":false,"expires_at":"2026-12-31T08:00:00+05:30"}}"#;
    let fake = Fake::start(vec![
        Reply::Sized(200, live.to_owned()),
        Reply::Sized(200, back.to_owned()),
        Reply::Sized(200, live.to_owned()),
        Reply::Hang,
    ]);
    let client = fake.client();
    let mut first = Session::for_tests("first");
    first.username = Some("asha".to_owned());
    let second = client.go_live(&first, b"4821", None).expect("live");
    assert_eq!(second.username.as_deref(), Some("asha"));
    assert!(second.expires.is_some());
    let third = client.go_practice(&second).expect("practice");
    assert_eq!(third.username.as_deref(), Some("asha"));
    let fourth = client
        .go_live(&third, b"4821", Some(false))
        .expect("live again");
    // The engine may have ended the session before the answer was lost.
    assert_eq!(
        client.go_live(&fourth, b"4821", None).map(|_| ()),
        Err(StepError::Lost)
    );
    let (seen, connections) = fake.finish();
    assert_eq!(connections, 4, "nothing retried");
    assert!(seen[0].starts_with("POST /v1/auth/live HTTP/1.1"));
    assert!(seen[0].contains("Bearer first"));
    assert!(seen[0].ends_with(r#"{"pin":"4821"}"#));
    assert!(seen[2].ends_with(&format!(
        r#"{{"pin":"4821","risk_notice":"{DATE}","undertaking_signed":false}}"#
    )));
    assert!(seen[1].starts_with("POST /v1/auth/mode HTTP/1.1"));
    assert!(seen[1].contains("Bearer second"));
    assert!(seen[1].ends_with(r#"{"mode":"practice"}"#));
}

#[test]
fn a_refused_step_says_what_to_do_next() {
    let error = |status, code: &str, message: &str| {
        let body = serde_json::json!({"status": "error", "code": code, "message": message});
        Reply::Sized(status, body.to_string())
    };
    let wanted = [
        (error(401, "", "Invalid PIN."), StepError::Wrong),
        (error(401, "", "Session expired."), StepError::SessionEnded),
        (error(403, "totp_required", "x"), StepError::NoAuthenticator),
        (error(409, "pin_not_set", "x"), StepError::NoPin),
        (error(423, "", "x"), StepError::Locked),
        (error(429, "", "x"), StepError::TooManyTries),
        (
            error(503, "", "Try again."),
            StepError::Refused(Some("Try again.".to_owned())),
        ),
        (Reply::Sized(502, "{}".to_owned()), StepError::Lost),
        (Reply::Sized(200, "{}".to_owned()), StepError::Lost),
    ];
    let (replies, wanted): (Vec<_>, Vec<_>) = wanted.into_iter().unzip();
    let fake = Fake::start(replies);
    let client = fake.client();
    let session = recorded_session();
    for want in wanted {
        assert_eq!(
            client.go_live(&session, b"4821", None).map(|_| ()),
            Err(want)
        );
    }
    fake.finish();
}

#[test]
fn a_new_password_answers_with_the_session_to_use_and_a_pin_with_nothing() {
    let changed = r#"{"status":"success","data":{"token":"next","mode":"practice",
        "expires_at":"2027-01-02T02:30:00+00:00"}}"#;
    let wrong = r#"{"status":"error","message":"Invalid password."}"#;
    let fake = Fake::start(vec![
        Reply::Sized(200, changed.to_owned()),
        Reply::Sized(
            200,
            r#"{"status":"success","data":{"has_pin":true}}"#.to_owned(),
        ),
        Reply::Sized(401, wrong.to_owned()),
    ]);
    let client = fake.client();
    let first = recorded_session();
    let next = client
        .change_password(&first, b"old one", b"", b"new one")
        .expect("changed");
    client.set_pin(&next, b"new one", b"482915").expect("set");
    assert_eq!(
        client.set_pin(&next, b"old one", b"482915"),
        Err(StepError::Wrong)
    );
    let (seen, _) = fake.finish();
    assert!(seen[0].starts_with("POST /v1/auth/password HTTP/1.1"));
    assert!(seen[0].ends_with(r#"{"password":"old one","new_password":"new one"}"#));
    assert!(seen[1].starts_with("POST /v1/auth/pin/set HTTP/1.1"));
    assert!(seen[1].contains("Bearer next"));
    assert!(seen[1].ends_with(r#"{"password":"new one","pin":"482915"}"#));
}

#[test]
fn a_new_authenticator_is_made_with_the_password_and_confirmed_with_a_code() {
    let made = r#"{"status":"success","data":{
        "totp_uri":"otpauth://totp/FlintTrade:asha?secret=ABCD2345&issuer=FlintTrade",
        "backup_codes":["11112222","33334444"]}}"#;
    let restarted = r#"{"status":"error","code":"password_required","message":"x"}"#;
    let fake = Fake::start(vec![
        Reply::Sized(200, made.to_owned()),
        Reply::Sized(409, restarted.to_owned()),
        Reply::Sized(200, "{}".to_owned()),
    ]);
    let client = fake.client();
    let session = recorded_session();
    let new = client
        .new_authenticator(&session, &typed_phrase(), b"")
        .expect("made");
    assert_eq!(new.key.as_str(), "ABCD2345");
    assert_eq!(new.backup_codes.len(), 2);
    assert!(!format!("{new:?}").contains("ABCD"));
    let confirm = || client.confirm_authenticator(&session, b"123456");
    assert_eq!(confirm(), Err(StepError::AskPassword));
    assert_eq!(confirm(), Ok(()));
    let (seen, _) = fake.finish();
    assert!(seen[2].starts_with("POST /v1/auth/totp/enable HTTP/1.1"));
    assert!(seen[2].ends_with(r#"{"totp_code":"123456"}"#));
}
