//! Replays the engine answers recorded from the real Flask handlers by
//! `scripts/record_view_vectors/engine_routes.py`: every answer reads into
//! its type and writes back as the same JSON, and the System view model
//! words each one.

use std::path::PathBuf;

use flinttrade_view::engine::{
    ActionLogPage, Alive, Answer, AuditDay, AuthStatus, Condition, Health, Latency, Refusal,
    SignedIn,
};
use flinttrade_view::system::{self, Tone};
use flinttrade_view::words::system as w;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// One recorded answer: the HTTP status and the JSON body.
struct Recorded {
    status: u16,
    body: Value,
}

fn recorded(name: &str) -> Recorded {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "tests",
        "vectors",
        "engine",
        &format!("{name}.json"),
    ]
    .iter()
    .collect();
    let text = std::fs::read_to_string(&path).expect("vector file");
    let value: Value = serde_json::from_str(&text).expect("vector JSON");
    let status = value["status"]
        .as_u64()
        .and_then(|status| u16::try_from(status).ok())
        .expect("status");
    Recorded {
        status,
        body: value["body"].clone(),
    }
}

/// Reads the body as `T` and checks it writes back as the same JSON.
fn round_trip<T: DeserializeOwned + Serialize>(name: &str) -> (u16, T) {
    let answer = recorded(name);
    let value: T = serde_json::from_value(answer.body.clone())
        .unwrap_or_else(|error| panic!("{name}: {error}"));
    let back = serde_json::to_value(&value).expect("serialise");
    assert_eq!(back, answer.body, "{name} does not round-trip");
    (answer.status, value)
}

#[test]
fn every_recorded_answer_round_trips() {
    let (status, alive) = round_trip::<Alive>("alive");
    assert_eq!((status, alive.status.as_str()), (200, "ok"));

    let (status, fresh) = round_trip::<Answer<AuthStatus>>("auth_status_new");
    assert_eq!(status, 200);
    assert!(!fresh.data.is_setup);

    let (status, account) = round_trip::<Answer<AuthStatus>>("auth_status");
    assert_eq!(status, 200);
    let account = account.data;
    assert!(account.is_setup && account.has_pin && !account.is_locked);
    assert!(!account.totp_enabled);

    let (status, signed_in) = round_trip::<Answer<SignedIn>>("sign_in");
    assert_eq!(status, 200);
    assert_eq!(signed_in.data.username.as_deref(), Some("recorder"));
    assert_eq!(signed_in.data.mode, "practice");
    // The session never reaches a log line.
    let debug = format!("{:?}", signed_in.data);
    assert!(!debug.contains(&signed_in.data.token), "{debug}");

    for name in ["sign_in_refused", "not_signed_in", "session_ended"] {
        let (status, refusal) = round_trip::<Refusal>(name);
        assert_eq!(status, 401, "{name}");
        assert_eq!(refusal.status, "error");
    }

    let (status, signed_out) = round_trip::<Answer<Value>>("sign_out");
    assert_eq!(status, 200);
    assert_eq!(signed_out.status, "success");

    let (status, health) = round_trip::<Health>("health");
    assert_eq!(status, 503, "a degraded engine answers 503 with its health");
    assert_eq!(health.status, Condition::Degraded);

    let (status, unmeasured) = round_trip::<Health>("health_unmeasured");
    assert_eq!(status, 503);
    assert_eq!(unmeasured.status, Condition::Error);

    let (status, latency) = round_trip::<Answer<Latency>>("latency");
    assert_eq!(status, 200);
    assert_eq!(latency.data.len(), 2);
    let (_, empty) = round_trip::<Answer<Latency>>("latency_empty");
    assert!(empty.data.is_empty());

    let (status, log) = round_trip::<Answer<ActionLogPage>>("action_log");
    assert_eq!(status, 200);
    assert_eq!(log.data.entries.len(), 4);

    let (status, day) = round_trip::<Answer<AuditDay>>("audit_events");
    assert_eq!(status, 200);
    assert_eq!(day.data.total, 4);
    let (_, quiet) = round_trip::<Answer<AuditDay>>("audit_events_empty");
    assert!(quiet.data.logs.is_empty());
}

#[test]
fn health_reads_as_the_panel_lists_it() {
    let (_, health) = round_trip::<Health>("health");
    let view = system::health(&health);
    assert_eq!(view.overall.value, w::DEGRADED);
    assert_eq!(view.overall.tone, Tone::Warn);
    assert_eq!(view.read_at.as_deref(), Some("16 Dec 2026, 11:00:00 IST"));
    let lines: Vec<(&str, &str, Option<&str>, Tone)> = view
        .lines
        .iter()
        .map(|line| {
            (
                line.label,
                line.value.as_str(),
                line.detail.as_deref(),
                line.tone,
            )
        })
        .collect();
    assert_eq!(
        lines,
        vec![
            (
                w::BROKER_SESSIONS,
                "1 of 2 signed in",
                Some("Not signed in: kotak-family"),
                Tone::Warn
            ),
            (w::STORAGE, w::NOT_CHECKED, None, Tone::Plain),
            (w::DISK, "640.0 GB of 1,000.0 GB (64.0%)", None, Tone::Good),
            (w::MEMORY, "12.0 GB of 32.0 GB (37.5%)", None, Tone::Good),
            (w::ENGINE_MEMORY, "412 MB", None, Tone::Plain),
            (w::PROCESSOR, "23.4% · 16 cores", None, Tone::Good),
            (
                w::GRAPHICS_MEMORY,
                "6.0 GB of 16.0 GB (37.0%)",
                Some("NVIDIA RTX A4000"),
                Tone::Good
            ),
            (
                w::NETWORK,
                "Sent 1.15 GB · Received 9.20 GB",
                None,
                Tone::Plain
            ),
        ]
    );
}

#[test]
fn unmeasured_health_never_reads_as_zero() {
    let (_, health) = round_trip::<Health>("health_unmeasured");
    let view = system::health(&health);
    assert_eq!(view.overall.value, w::FAULT);
    assert_eq!(view.overall.tone, Tone::Bad);
    for line in &view.lines {
        assert!(!line.value.starts_with('0'), "{line:?}");
    }
    let disk = view
        .lines
        .iter()
        .find(|line| line.label == w::DISK)
        .expect("disk line");
    assert_eq!((disk.value.as_str(), disk.tone), (w::FAULT, Tone::Bad));
    for label in [w::MEMORY, w::PROCESSOR, w::GRAPHICS_MEMORY, w::NETWORK] {
        let line = view
            .lines
            .iter()
            .find(|line| line.label == label)
            .expect("line");
        assert_eq!(line.value, w::NOT_MEASURED, "{label}");
    }
}

#[test]
fn latency_reads_by_broker_with_the_slow_marks() {
    let (_, latency) = round_trip::<Answer<Latency>>("latency");
    let rows = system::latency(&latency.data);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].broker, "DHAN");
    assert_eq!(rows[0].orders, "5");
    assert_eq!(rows[0].average, "47.6 ms");
    assert_eq!(rows[0].p50, "44.7 ms");
    assert_eq!(rows[0].p99, "52.3 ms");
    assert_eq!(rows[0].tone, Tone::Plain);
    assert_eq!(rows[1].broker, "KOTAKNEO");
    assert_eq!(rows[1].p95, "80.1 ms");

    let mut slow = latency.data.clone();
    if let Some(stats) = slow.get_mut("DHAN") {
        stats.p99_ms = 250.0;
    }
    if let Some(stats) = slow.get_mut("KOTAKNEO") {
        stats.p99_ms = 750.0;
    }
    let rows = system::latency(&slow);
    assert_eq!(rows[0].tone, Tone::Warn);
    assert_eq!(rows[1].tone, Tone::Bad);
}

#[test]
fn the_action_log_reads_in_words_and_ist() {
    let (_, log) = round_trip::<Answer<ActionLogPage>>("action_log");
    let rows = system::actions(&log.data);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].time, "16 Dec 2026, 10:30:08 IST");
    assert_eq!(rows[0].action, "Broker session renewed");
    assert_eq!(rows[0].by, w::BY_ENGINE);
    assert_eq!(rows[0].details, "broker: dhan");
    assert_eq!(rows[1].action, "Kill switch on");
    assert_eq!(rows[1].tone, Tone::Bad);
    assert_eq!(rows[2].action, "Mode changed");
    assert_eq!(rows[2].details, "from: explore · to: practice");
    assert_eq!(rows[3].action, "Signed in");
    assert_eq!(rows[3].by, "recorder");
    assert_eq!(rows[3].time, "16 Dec 2026, 10:30:05 IST");
}

#[test]
fn the_order_audit_reads_in_words_and_rupees() {
    let (_, day) = round_trip::<Answer<AuditDay>>("audit_events");
    let rows = system::audit(&day.data);
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].event, "Kill switch on");
    assert_eq!(rows[0].details, "Day loss limit");
    assert_eq!(rows[0].tone, Tone::Bad);
    assert_eq!(rows[0].time, "16 Dec 2026, 10:30:16 IST");
    assert_eq!(rows[1].event, "Safety check");
    assert_eq!(rows[1].tone, Tone::Bad);
    assert!(
        rows[1].details.starts_with("L3 refused · "),
        "{}",
        rows[1].details
    );
    assert!(rows[1].details.ends_with("Most open lots reached"));
    assert_eq!(rows[2].event, "Order placed");
    assert_eq!(rows[2].details, "BUY 75 NIFTY26DEC24000CE at ₹112.35");
    assert_eq!(rows[3].tone, Tone::Plain);
    assert!(rows[3].details.starts_with("L2 passed"));
}
