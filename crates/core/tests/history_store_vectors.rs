//! Replays the history store's golden vectors, recorded from the Python
//! historical-data package before the cut-over
//! (`scripts/record_core_vectors/history_store.py`), against
//! `flinttrade_core::history`'s watchlist, jobs, tracker, contracts and cache
//! modules. The watchlist's database operations replay in
//! `crates/store/tests/watchlist.rs`.
//!
//! Values JSON cannot hold are written `{"$v": kind, ...}`. A case holding text
//! with an unpaired surrogate, or one whose answer is Python refusing a value
//! of the wrong type, is left to the Python replay
//! (`packages/core/native/tests/test_native_history_store.py`), which runs
//! every case through the bindings.

use std::path::Path;

use serde_json::Value;

use flinttrade_core::history::cache::{self, MixedTimes, PastLastDay};
use flinttrade_core::history::contracts;
use flinttrade_core::history::jobs::{self, Admission, Eta};
use flinttrade_core::history::tracker::{self, RateWindow};
use flinttrade_core::history::watchlist::{self, Request};
use flinttrade_core::journal::isotime::fromisoformat;

fn load(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/historical")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).expect("read vectors")).expect("parse")
}

fn float(value: &Value) -> f64 {
    match value {
        Value::Number(n) => n.as_f64().expect("number"),
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Object(tag) => match tag["text"].as_str() {
            Some("nan") => f64::NAN,
            Some("inf") => f64::INFINITY,
            Some("-inf") => f64::NEG_INFINITY,
            other => panic!("float tag {other:?}"),
        },
        other => panic!("not a float: {other}"),
    }
}

fn int(value: &Value) -> i64 {
    match value {
        Value::Bool(b) => i64::from(*b),
        other => other.as_i64().expect("int"),
    }
}

fn same(a: f64, b: f64) -> bool {
    (a.is_nan() && b.is_nan()) || (a == b && a.is_sign_negative() == b.is_sign_negative())
}

fn holds_bad_text(value: &Value) -> bool {
    match value {
        Value::Object(map) => {
            map.get("$v").and_then(Value::as_str) == Some("str") || map.values().any(holds_bad_text)
        }
        Value::Array(items) => items.iter().any(holds_bad_text),
        _ => false,
    }
}

fn texts(value: &Value) -> Vec<String> {
    value
        .as_array()
        .expect("list")
        .iter()
        .map(|v| v.as_str().expect("text").to_owned())
        .collect()
}

#[test]
#[allow(clippy::too_many_lines)]
fn store_cases_replay() {
    let cases = load("store");
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for case in &cases {
        let kind = case["kind"].as_str().expect("kind");
        let input = &case["input"];
        let python = &case["python"];
        if holds_bad_text(input) {
            continue;
        }
        let label = format!("{kind} {} {input}", case["note"]);
        match kind {
            "tracker_normalise" => {
                let got = tracker::normalise(input["expiry"].as_str().expect("expiry"));
                assert_eq!(got, python.as_str().expect("answer"), "{label}");
            }
            "tracker_aliases" => {
                let got = tracker::aliases(input["expiry"].as_str().expect("expiry"));
                assert_eq!(got, texts(python), "{label}");
            }
            "job_progress_pct" => {
                let got = jobs::progress_pct(int(&input["completed"]), int(&input["total"]));
                assert!(same(got, float(python)), "{label}: {got}");
            }
            "job_next_id" => {
                let got = jobs::job_id(int(&input["counter"]) + 1);
                assert_eq!(got, python.as_str().expect("id"), "{label}");
            }
            "job_tick" => replay_tick(input, python, &label),
            "job_start" => {
                let job = |key: &str| python[key].clone();
                if input["accepting"] == Value::Bool(false) {
                    assert_eq!(job("error"), jobs::RETIRED_ERROR, "{label}");
                    assert_eq!(job("message"), jobs::RETIRED_MESSAGE, "{label}");
                    assert_eq!(job("status"), jobs::REFUSED, "{label}");
                    continue;
                }
                let disk = &input["disk"];
                let admission = jobs::admit(
                    disk[0].as_bool().expect("ok"),
                    float(&disk[1]),
                    float(&input["min"]),
                );
                match admission {
                    Admission::Refused {
                        free_disk_mb,
                        message,
                    } => {
                        assert_eq!(job("status"), jobs::REFUSED, "{label}");
                        assert_eq!(job("message"), message, "{label}");
                        assert!(same(free_disk_mb, float(&job("free_disk_mb"))), "{label}");
                    }
                    Admission::Queued { free_disk_mb } => {
                        assert_eq!(job("status"), jobs::QUEUED, "{label}");
                        assert!(same(free_disk_mb, float(&job("free_disk_mb"))), "{label}");
                    }
                }
            }
            "job_disk" => {
                if input["free_bytes"].is_null() {
                    continue; // An unreadable path: Python's own OSError handling.
                }
                let (ok, free) = jobs::disk_check(int(&input["free_bytes"]), float(&input["min"]));
                assert_eq!(Value::Bool(ok), python[0], "{label}");
                assert!(same(free, float(&python[1])), "{label}: {free}");
            }
            "job_states" => {
                let statuses = texts(&input["statuses"]);
                let got = jobs::state_counts(&statuses);
                let want: Vec<(String, usize)> = python
                    .as_object()
                    .expect("counts")
                    .iter()
                    .map(|(k, v)| {
                        (
                            k.clone(),
                            usize::try_from(v.as_u64().expect("n")).expect("n"),
                        )
                    })
                    .collect();
                let got: Vec<(String, usize)> =
                    got.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
                let mut want_sorted = want.clone();
                want_sorted.sort();
                let mut got_sorted = got.clone();
                got_sorted.sort();
                assert_eq!(got_sorted, want_sorted, "{label}");
                assert_eq!(
                    got.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
                    jobs::STATES,
                    "{label}"
                );
            }
            "rate_limiter" => replay_rate(input, python, &label),
            "contracts_checksum" => {
                if python.get("raises").is_some() {
                    continue; // Python refusing a value that is not text.
                }
                let symbols: Vec<String> = match &input["symbols"] {
                    Value::String(text) => text.chars().map(String::from).collect(),
                    other => texts(other),
                };
                assert_eq!(
                    contracts::checksum(&symbols),
                    python.as_str().expect("digest"),
                    "{label}"
                );
            }
            "contracts_stale" => {
                let now = fromisoformat(input["now"].as_str().expect("now")).expect("now");
                let hours = float(&input["max_age_hours"]);
                let stale: Vec<String> = texts(&input["entries"])
                    .into_iter()
                    .filter(|entry| contracts::is_stale(Some(entry), &now, hours))
                    .collect();
                assert_eq!(stale, texts(python), "{label}");
            }
            "contracts_needs_sync" => {
                let now = fromisoformat(input["now"].as_str().expect("now")).expect("now");
                let got = contracts::is_stale(
                    input["last"].as_str(),
                    &now,
                    float(&input["max_age_hours"]),
                );
                assert_eq!(Value::Bool(got), *python, "{label}");
            }
            "cache_ttl" => {
                let intraday = cache::is_intraday(input["interval"].as_str().expect("interval"));
                let want = if intraday {
                    &input["intraday"]
                } else {
                    &input["daily"]
                };
                assert_eq!(want, python, "{label}");
            }
            "cache_fresh" => {
                let now = fromisoformat(input["now"].as_str().expect("now")).expect("now");
                let last = input["last_fetch"]
                    .as_str()
                    .map(|t| fromisoformat(t).expect("time"));
                let ttl = if cache::is_intraday(input["interval"].as_str().expect("interval")) {
                    float(&input["intraday"])
                } else {
                    float(&input["daily"])
                };
                match cache::is_fresh(last.as_ref(), &now, ttl) {
                    Ok(fresh) => assert_eq!(Value::Bool(fresh), *python, "{label}"),
                    Err(MixedTimes) => assert_eq!(python["raises"], "TypeError", "{label}"),
                }
            }
            "cache_fetch_start" => {
                let head = input["head"]
                    .as_str()
                    .map(|t| fromisoformat(t).expect("time"));
                let got = cache::fetch_start(
                    head.as_ref(),
                    input["start"].as_str().expect("start"),
                    input["end"].as_str().expect("end"),
                );
                match got {
                    Ok(day) => assert_eq!(day, python.as_str().expect("day"), "{label}"),
                    Err(PastLastDay) => {
                        assert_eq!(python["raises"], "OverflowError", "{label}");
                        assert_eq!(python["message"], "date value out of range", "{label}");
                    }
                }
            }
            "download_plan" => {
                let items: Vec<(String, String, String)> = input["items"]
                    .as_array()
                    .expect("items")
                    .iter()
                    .map(|item| {
                        let t = texts(item);
                        (t[0].clone(), t[1].clone(), t[2].clone())
                    })
                    .collect();
                let plan = watchlist::download_plan(&items);
                let symbols: Vec<Vec<String>> = python["symbols"]
                    .as_array()
                    .expect("symbols")
                    .iter()
                    .map(texts)
                    .collect();
                let got: Vec<Vec<String>> = plan
                    .symbols
                    .iter()
                    .map(|(s, e)| vec![s.clone(), e.clone()])
                    .collect();
                assert_eq!(got, symbols, "{label}");
                assert_eq!(plan.intervals, texts(&python["intervals"]), "{label}");
                assert_eq!(Some(plan.total as u64), python["total"].as_u64(), "{label}");
            }
            "watchlist_ops" => continue, // crates/store/tests/watchlist.rs
            other => panic!("unknown kind {other}"),
        }
        *seen.entry(kind.to_owned()).or_default() += 1;
    }
    for kind in [
        "tracker_normalise",
        "tracker_aliases",
        "job_progress_pct",
        "job_tick",
        "job_start",
        "rate_limiter",
        "contracts_checksum",
        "contracts_stale",
        "cache_fresh",
        "cache_fetch_start",
        "download_plan",
    ] {
        assert!(
            seen.get(kind).copied().unwrap_or(0) > 0,
            "no {kind} cases replayed"
        );
    }
}

fn replay_tick(input: &Value, python: &Value, label: &str) {
    let job = &python["job"];
    let started = (!input["started_at"].is_null()).then(|| float(&input["started_at"]));
    let tick = jobs::tick(
        started,
        float(&input["now"]),
        int(&input["completed"]),
        int(&input["total"]),
        int(&input["recheck_every"]),
    );
    assert_eq!(
        Some(tick.total.unwrap_or(7)),
        job["total"].as_i64(),
        "{label}"
    );
    let eta = match tick.eta {
        Eta::ZeroRate => {
            assert_eq!(python["raises"]["raises"], "ZeroDivisionError", "{label}");
            assert_eq!(python["raises"]["message"], "division by zero", "{label}");
            assert!(!tick.recheck, "{label}");
            return;
        }
        Eta::Keep => 123.4,
        Eta::Seconds(seconds) => seconds,
    };
    assert!(python["raises"].is_null(), "{label}");
    assert!(same(eta, float(&job["eta_seconds"])), "{label}: {eta}");
    assert_eq!(Value::Bool(tick.recheck), python["checked"], "{label}");
    let disk = &input["disk"];
    let aborted = tick.recheck && disk[0] == Value::Bool(false);
    assert_eq!(Value::Bool(aborted), python["aborted"], "{label}");
    if aborted {
        let free = float(&disk[1]);
        assert_eq!(job["status"], jobs::ABORTED, "{label}");
        assert_eq!(
            job["message"],
            jobs::abort_message(free, float(&input["min"])),
            "{label}"
        );
        assert!(
            same(jobs::free_disk_mb(free), float(&job["free_disk_mb"])),
            "{label}"
        );
    } else {
        assert_eq!(job["status"], jobs::RUNNING, "{label}");
    }
}

fn replay_rate(input: &Value, python: &Value, label: &str) {
    let mut window = RateWindow::new(
        int(&input["per_second"]),
        int(&input["per_day"]),
        float(&input["start"]),
    );
    let steps = input["steps"].as_array().expect("steps");
    let answers = python.as_array().expect("answers");
    for (step, answer) in steps.iter().zip(answers) {
        let now = float(step);
        match window.admit(now) {
            Ok(sleep) => {
                let slept = answer["slept"].as_array().map(|s| float(&s[0]));
                assert_eq!(sleep.is_some(), slept.is_some(), "{label} at {now}");
                if let (Some(a), Some(b)) = (sleep, slept) {
                    assert!(same(a, b), "{label}: slept {a}, Python {b}");
                }
                window.record(now + 0.01);
            }
            Err(refusal) => {
                let class = match refusal {
                    tracker::RateRefusal::DailyLimit(_) => "RuntimeError",
                    tracker::RateRefusal::NoWindow => "IndexError",
                };
                assert_eq!(answer["raises"], class, "{label}");
                assert_eq!(answer["message"], refusal.message(), "{label}");
            }
        }
        assert_eq!(
            Some(window.requests_today()),
            answer["today"].as_i64(),
            "{label}"
        );
    }
}

#[test]
fn watchlist_route_bodies_replay() {
    let mut replayed = 0;
    for row in load("watchlist_routes") {
        let method = row["method"].as_str().expect("method");
        if row["path"] != "/v1/historify/watchlist" || method == "GET" {
            continue;
        }
        let body: Value =
            serde_json::from_str(row["body"].as_str().expect("tagged body")).expect("body");
        let label = format!("{method} {}", row["note"]);
        let got = watchlist::read_request(&body, method == "POST");
        if let Some(class) = row.get("raises") {
            assert_eq!(class, "AttributeError", "{label}");
            assert_eq!(
                got,
                Request::Fault(row["message"].as_str().expect("m").to_owned()),
                "{label}"
            );
        } else {
            let answer: Value =
                serde_json::from_str(row["answer"].as_str().expect("answer")).expect("json");
            match row["status"].as_u64() {
                Some(400) => assert_eq!(
                    got,
                    Request::Refused(match answer["message"].as_str().expect("message") {
                        "symbol is required" => "symbol is required",
                        _ => "exchange is required",
                    }),
                    "{label}"
                ),
                Some(201) => {
                    let Request::Item {
                        symbol,
                        exchange,
                        interval,
                    } = got
                    else {
                        panic!("{label}: {got:?}");
                    };
                    let data = &answer["data"];
                    assert_eq!(watchlist::key_text(&symbol), data["symbol"], "{label}");
                    assert_eq!(watchlist::key_text(&exchange), data["exchange"], "{label}");
                    assert_eq!(interval.as_deref(), data["interval"].as_str(), "{label}");
                }
                Some(200) => assert!(
                    matches!(got, Request::Item { interval: None, .. }),
                    "{label}"
                ),
                other => panic!("{label}: status {other:?}"),
            }
        }
        replayed += 1;
    }
    assert!(replayed > 30, "only {replayed} route bodies");
}

#[test]
fn download_status_codes() {
    assert_eq!(jobs::start_status("queued", None), 202);
    assert_eq!(jobs::start_status("refused", None), 507);
    assert_eq!(
        jobs::start_status("refused", Some(jobs::RETIRED_ERROR)),
        503
    );
    assert_eq!(jobs::start_status("error", Some(jobs::RETIRED_ERROR)), 503);
    assert_eq!(jobs::start_status("queued", Some("other")), 202);
}
