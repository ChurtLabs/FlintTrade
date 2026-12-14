//! Delta Exchange account reads: golden vectors recorded from the gateway's Python
//! reads before they moved to this crate.
//!
//! `scripts/record_core_vectors/delta_reads.py` wrote
//! `tests/vectors/brokers/delta_reads.json`. Each case holds a Delta record
//! as tagged JSON (see `flinttrade_core::brokers::delta_reads`) and what the
//! Python read answered (`python`); an error is `{"error": code}`, with the
//! refused `value` for a mapping refusal. A case where the Rust read
//! deliberately differs names its Known-failures register row in
//! docs/RUST.md (`register`) and holds the Rust answer (`expected`).
//!
//! Python writes a dict as a JSON object when its keys are text and sorted,
//! else as a `dict` tag with its items; the Rust reads always answer the tag.
//! Both are read here as the same ordered items before they are compared.
//! Python's `str()` of a list, a dict or a foreign object is left to Python
//! as a `str_of` tag, which agrees with any text here (the Python replay test
//! compares the text itself).

use std::path::Path;

use flinttrade_core::brokers::delta_reads::{DeltaRead, ReadError};
use serde_json::{Map, Value, json};

const TAG: &str = "$py";

fn vectors() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/brokers/delta_reads.json");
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

fn answer(read: DeltaRead, input: &Value) -> Value {
    match read.read(input) {
        Ok(value) => canonical(&value),
        Err(ReadError::Refused(refusal)) => {
            canonical(&json!({ "error": refusal.code(), "value": refusal.value }))
        }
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
fn delta_reads_replay_their_golden_vectors() {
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
        let read = DeltaRead::from_code(kind).expect("known read");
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
    for read in DeltaRead::ALL {
        let count = data["counts"][read.code()].as_u64().unwrap_or(0);
        assert!(count >= 60, "{} has only {count} cases", read.code());
    }
    assert!(cases.len() >= 1000, "only {} cases", cases.len());
}

#[test]
fn every_read_round_trips_its_code() {
    for read in DeltaRead::ALL {
        assert_eq!(DeltaRead::from_code(read.code()), Some(*read));
    }
    assert_eq!(DeltaRead::from_code("ORDER"), None);
    assert_eq!(DeltaRead::from_code(""), None);
}

fn item(answer: &Value, key: &str) -> Option<Value> {
    answer["items"]
        .as_array()
        .and_then(|items| items.iter().find(|pair| pair[0] == key))
        .map(|pair| pair[1].clone())
}

#[test]
fn counts_are_exact_whole_numbers() {
    let size = format!("1{}", "0".repeat(40));
    let order = DeltaRead::Order
        .read(&json!({"size": size, "unfilled_size": "1"}))
        .expect("an order");
    assert_eq!(item(&order, "filled_quantity"), Some(json!("9".repeat(40))));
    assert_eq!(
        DeltaRead::Order.read(&json!({"size": "+1"})),
        Err(ReadError::Invalid)
    );
    let position = DeltaRead::Position
        .read(&json!({"size": "-007"}))
        .expect("a position");
    assert_eq!(item(&position, "quantity"), Some(json!("-7")));
}

#[test]
fn a_side_keeps_its_refusal_code() {
    match DeltaRead::Fill.read(&json!({"size": 1, "side": "long"})) {
        Err(ReadError::Refused(refusal)) => {
            assert_eq!(
                (refusal.code(), refusal.value.as_str()),
                ("unknown_side", "long")
            );
        }
        other => panic!("{other:?}"),
    }
    let fill = DeltaRead::Fill
        .read(&json!({"size": 1, "side": ""}))
        .expect("a fill");
    assert_eq!(item(&fill, "action"), Some(json!("")));
}
