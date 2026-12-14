//! Groww account reads: golden vectors recorded from the gateway's Python
//! reads before they moved to this crate.
//!
//! `scripts/record_core_vectors/groww_reads.py` wrote
//! `tests/vectors/brokers/groww_reads.json`. Each case holds a Groww record
//! as tagged JSON (see `flinttrade_core::brokers::groww_reads`) and what the
//! Python read answered (`python`); an error is `{"error": code}`. A trade's
//! input is `[row, missing]`, `missing` being the gateway's marker object. A
//! case where the Rust read deliberately differs names its Known-failures register row in
//! docs/RUST.md (`register`) and holds the Rust answer (`expected`).
//!
//! Python writes a dict as a JSON object when its keys are text and sorted,
//! else as a `dict` tag with its items; the Rust reads always answer the tag.
//! Both are read here as the same ordered items before they are compared.
//! Python's `str()` of a list, a dict or a foreign object is left to Python
//! as a `str_of` tag, which agrees with any text here (the Python replay test
//! compares the text itself).

use std::path::Path;

use flinttrade_core::brokers::groww_reads::{GrowwRead, ReadError};
use serde_json::{Map, Value, json};

const TAG: &str = "$py";

fn vectors() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/brokers/groww_reads.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("{}", path.display()));
    serde_json::from_str(&text).expect("vector JSON")
}

/// A JSON object key as the Python key it stands for: the encoder writes a
/// real key spelt `$py` and any number of `$` with one more `$`.
fn unescaped(key: &str) -> &str {
    match key.strip_prefix(TAG) {
        Some(rest) if !rest.is_empty() && rest.bytes().all(|b| b == b'$') => &key[..key.len() - 1],
        _ => key,
    }
}

/// Every dict, plain object or `dict` tag, as its ordered items; a tag's
/// `hint` (for the Python replay test) is dropped.
fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Object(map) => match map.get(TAG).and_then(Value::as_str) {
            None => {
                let items: Vec<Value> = map
                    .iter()
                    .map(|(key, item)| json!([unescaped(key), canonical(item)]))
                    .collect();
                json!({ TAG: "dict", "items": items })
            }
            Some("dict") => {
                let items = map
                    .get("items")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().map(canonical).collect::<Vec<_>>())
                    .unwrap_or_default();
                json!({ TAG: "dict", "items": items })
            }
            Some(_) => {
                let mut tag = map.clone();
                tag.remove("hint");
                Value::Object(tag)
            }
        },
        _ => value.clone(),
    }
}

fn answer(read: GrowwRead, input: &Value) -> Value {
    match read.read(input) {
        Ok(value) => canonical(&value),
        Err(error) => canonical(&json!({ "error": error.code() })),
    }
}

fn is_str_of(value: &Value) -> bool {
    value.get(TAG).and_then(Value::as_str) == Some("str_of")
}

/// Whether the Rust answer agrees with the wanted one, as the module docs say.
fn agrees(got: &Value, want: &Value) -> bool {
    if is_str_of(got) {
        return want.is_string() || is_str_of(want);
    }
    match (got, want) {
        (Value::Array(g), Value::Array(w)) => {
            g.len() == w.len() && g.iter().zip(w).all(|(a, b)| agrees(a, b))
        }
        (Value::Object(g), Value::Object(w)) => {
            g.len() == w.len()
                && g.iter()
                    .all(|(key, item)| w.get(key).is_some_and(|other| agrees(item, other)))
        }
        _ => got == want,
    }
}

#[test]
fn groww_reads_replay_their_golden_vectors() {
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
        let read = GrowwRead::from_code(kind).expect("known read");
        let got = answer(read, &case["input"]);
        let python = canonical(&case["python"]);
        let expected = match case.get("register").and_then(Value::as_str) {
            Some(key) => {
                assert!(
                    register.contains(&format!("`{key}`")),
                    "register row `{key}` is missing from docs/RUST.md"
                );
                let expected = canonical(&case["expected"]);
                if agrees(&expected, &python) {
                    failures.push(format!(
                        "{kind} ({note}) names `{key}` but agrees with Python"
                    ));
                }
                expected
            }
            None => python,
        };
        if !agrees(&got, &expected) {
            failures.push(format!("{kind} ({note}): expected {expected} got {got}"));
        }
        let count = counts.entry(kind.to_owned()).or_insert(json!(0));
        *count = json!(count.as_u64().unwrap_or(0) + 1);
    }
    assert!(
        failures.is_empty(),
        "{} of {} cases differ:\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n")
    );
    assert_eq!(Value::Object(counts), data["counts"]);
    for read in GrowwRead::ALL {
        let count = data["counts"][read.code()].as_u64().unwrap_or(0);
        assert!(count >= 60, "{} has only {count} cases", read.code());
    }
    assert!(cases.len() >= 1000, "only {} cases", cases.len());
}

#[test]
fn every_read_round_trips_its_code() {
    for read in GrowwRead::ALL {
        assert_eq!(GrowwRead::from_code(read.code()), Some(*read));
    }
    assert_eq!(GrowwRead::from_code("ORDER"), None);
    assert_eq!(GrowwRead::from_code(""), None);
}

#[test]
fn a_trade_takes_its_row_and_the_missing_marker() {
    assert_eq!(
        GrowwRead::Trade.read(&json!({"trading_symbol": "X"})),
        Err(ReadError::Invalid)
    );
    let missing = json!({"$py": "foreign", "id": 0});
    let row = json!({
        "trading_symbol": "RELIANCE", "exchange": "NSE", "segment": "CASH",
        "transaction_type": "BUY", "quantity": 1, "price": 2, "product": "CNC",
        "trade_date_time": "t",
    });
    let answer = GrowwRead::Trade
        .read(&json!([row, missing]))
        .expect("a trade");
    assert_eq!(answer["items"][0], json!(["tradeid", missing]));
}

#[test]
fn a_net_position_keeps_the_type_python_made() {
    let net = |credit: Value, debit: Value| {
        let row = json!({
            "credit_quantity": credit, "debit_quantity": debit,
            "exchange": "NSE", "segment": "CASH",
        });
        GrowwRead::Position.read(&row).expect("a position")["items"][0][1].clone()
    };
    assert_eq!(net(json!(10), json!(4)), json!(6));
    assert_eq!(net(json!(10), json!(4.5)), json!(5.5));
    assert_eq!(net(json!("10"), json!(4)), json!("6"));
}
