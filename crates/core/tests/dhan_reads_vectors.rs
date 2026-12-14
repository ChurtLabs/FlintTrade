//! Dhan account reads: golden vectors recorded from the gateway's Python reads
//! before they moved to this crate.
//!
//! `scripts/record_core_vectors/dhan_reads.py` wrote
//! `tests/vectors/brokers/dhan_reads.json`. Each case holds a Dhan record as
//! tagged JSON (see `flinttrade_core::brokers::dhan_reads`), what the Python
//! read answered (`python`) and what the Rust read answers (`expected`). An
//! error is `{"error": code}`, with the refused `value` for a mapping refusal
//! and Dhan's `broker_code` and `broker_message` for a rejection.
//!
//! The two agree except in three ways that are not differences: Python's
//! rejection carries its error `text`, which the gateway builds from the
//! rejection; and Python's `str()` of a list, dict or other object is left to
//! Python as a `str_of` tag. Any other difference names a row of the
//! Known-failures register in docs/RUST.md.

use std::path::Path;

use flinttrade_core::brokers::dhan_reads::{DhanRead, ReadError};
use serde_json::{Map, Value, json};

fn vectors() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/brokers/dhan_reads.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{}", path.display()));
    serde_json::from_str(&text).expect("vector JSON")
}

fn answer(read: DhanRead, input: &Value) -> Value {
    match read.read(input) {
        Ok(record) => Value::Object(record),
        Err(error) => {
            let mut out = Map::new();
            out.insert("error".to_owned(), Value::from(error.code()));
            match error {
                ReadError::Refused(refusal) => {
                    out.insert("value".to_owned(), Value::from(refusal.value));
                }
                ReadError::Rejection {
                    broker_code,
                    broker_message,
                    ..
                } => {
                    out.insert("broker_code".to_owned(), broker_code);
                    out.insert("broker_message".to_owned(), broker_message);
                }
                ReadError::Invalid | ReadError::Overflow | ReadError::IntText(_) => {}
            }
            Value::Object(out)
        }
    }
}

fn is_str_of(value: &Value) -> bool {
    value.get("$py").and_then(Value::as_str) == Some("str_of")
}

/// Whether Python's answer and the Rust one agree, as the module docs say.
fn agrees(python: &Value, expected: &Value) -> bool {
    if is_str_of(expected) {
        return python.is_string();
    }
    match (python, expected) {
        (Value::Object(p), Value::Object(e)) => {
            let rejection = p.get("error") == Some(&json!("dhan_api_rejection"));
            let keys = p.keys().filter(|key| !(rejection && *key == "text"));
            keys.clone().count() == e.len()
                && keys
                    .into_iter()
                    .all(|key| e.get(key).is_some_and(|value| agrees(&p[key], value)))
        }
        (Value::Array(p), Value::Array(e)) => {
            p.len() == e.len() && p.iter().zip(e).all(|(a, b)| agrees(a, b))
        }
        _ => python == expected,
    }
}

#[test]
fn dhan_reads_replay_their_golden_vectors() {
    let register =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/RUST.md"))
            .expect("read docs/RUST.md");
    let data = vectors();
    let cases = data["cases"].as_array().expect("cases");
    let mut failures = Vec::new();
    let mut counts = Map::new();
    for case in cases {
        let kind = case["kind"].as_str().expect("kind");
        let note = case["note"].as_str().expect("note");
        let read = DhanRead::from_code(kind).expect("known read");
        let got = answer(read, &case["input"]);
        if got.get("error").is_none() {
            // The Python test checks the order; serde_json's map sorts keys.
            for key in got.as_object().expect("record").keys() {
                assert!(
                    read.fields().contains(&key.as_str()),
                    "{kind} ({note}) answers {key}, which fields() does not list"
                );
            }
        }
        if got != case["expected"] {
            failures.push(format!(
                "{kind} ({note}): expected {} got {got}",
                case["expected"]
            ));
        }
        match case.get("register").and_then(Value::as_str) {
            Some(key) => {
                assert!(
                    register.contains(&format!("`{key}`")),
                    "register row `{key}` is missing from docs/RUST.md"
                );
                assert!(
                    !agrees(&case["python"], &case["expected"]),
                    "{kind} ({note}) names `{key}` but agrees with Python"
                );
            }
            None => assert!(
                agrees(&case["python"], &case["expected"]),
                "{kind} ({note}) differs from Python without a register row"
            ),
        }
        let count = counts.entry(kind.to_owned()).or_insert(json!(0));
        *count = json!(count.as_u64().unwrap_or(0) + 1);
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(Value::Object(counts), data["counts"]);
    for read in DhanRead::ALL {
        let count = data["counts"][read.code()].as_u64().unwrap_or(0);
        assert!(count >= 60, "{} has only {count} cases", read.code());
    }
    assert!(cases.len() >= 300, "only {} cases", cases.len());
}

#[test]
fn every_read_round_trips_its_code() {
    for read in DhanRead::ALL {
        assert_eq!(DhanRead::from_code(read.code()), Some(*read));
    }
    assert_eq!(DhanRead::from_code("ORDER"), None);
    assert_eq!(DhanRead::from_code(""), None);
}

#[test]
fn a_rejection_keeps_dhan_s_own_words() {
    let answer = DhanRead::Funds.read(&json!({
        "status": "failure",
        "remarks": {"error_code": "DH-901", "error_message": "Invalid token"},
    }));
    assert_eq!(
        answer,
        Err(ReadError::Rejection {
            broker_code: json!("DH-901"),
            broker_message: json!("Invalid token"),
            message: json!("Invalid token"),
        })
    );
}
