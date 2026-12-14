//! Kotak Neo account reads: golden vectors recorded from the gateway's Python
//! reads before they moved to this crate.
//!
//! `scripts/record_core_vectors/kotakneo_reads.py` wrote
//! `tests/vectors/brokers/kotakneo_reads.json`. Each case holds a Neo record
//! as tagged JSON (see `flinttrade_core::brokers::kotakneo_reads`) and what
//! the Python read answered (`python`); an error is `{"error": code}`. A case
//! where the Rust read deliberately differs names its Known-failures register
//! row in docs/RUST.md (`register`) and holds the Rust answer (`expected`).
//!
//! Python writes a dict as a JSON object when its keys are text and sorted,
//! else as a `dict` tag with its items; the Rust reads always answer the tag.
//! Both are read here as the same ordered items before they are compared.

use std::path::Path;

use flinttrade_core::brokers::kotakneo_reads::{KotakNeoRead, ReadError};
use serde_json::{Map, Value, json};

const TAG: &str = "$py";

fn vectors() -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/brokers/kotakneo_reads.json");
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

/// Every dict, plain object or `dict` tag, as its ordered items.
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
            Some(_) => value.clone(),
        },
        _ => value.clone(),
    }
}

fn answer(read: KotakNeoRead, input: &Value) -> Value {
    match read.read(input) {
        Ok(value) => canonical(&value),
        Err(error) => canonical(&json!({ "error": error.code() })),
    }
}

#[test]
fn kotakneo_reads_replay_their_golden_vectors() {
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
        let read = KotakNeoRead::from_code(kind).expect("known read");
        let got = answer(read, &case["input"]);
        let python = canonical(&case["python"]);
        let expected = match case.get("register").and_then(Value::as_str) {
            Some(key) => {
                assert!(
                    register.contains(&format!("`{key}`")),
                    "register row `{key}` is missing from docs/RUST.md"
                );
                let expected = canonical(&case["expected"]);
                assert_ne!(
                    python, expected,
                    "{kind} ({note}) names `{key}` but agrees with Python"
                );
                expected
            }
            None => python,
        };
        if got != expected {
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
    for read in KotakNeoRead::ALL {
        let count = data["counts"][read.code()].as_u64().unwrap_or(0);
        assert!(count >= 60, "{} has only {count} cases", read.code());
    }
    assert!(cases.len() >= 300, "only {} cases", cases.len());
}

#[test]
fn every_read_round_trips_its_code() {
    for read in KotakNeoRead::ALL {
        assert_eq!(KotakNeoRead::from_code(read.code()), Some(*read));
    }
    assert_eq!(KotakNeoRead::from_code("ORDER"), None);
    assert_eq!(KotakNeoRead::from_code(""), None);
}

#[test]
fn a_trade_takes_its_row_and_both_keywords() {
    assert_eq!(
        KotakNeoRead::Trade.read(&json!({"nOrdNo": "1"})),
        Err(ReadError::Invalid)
    );
    assert_eq!(
        KotakNeoRead::Trade.read(&json!([{}, null])),
        Err(ReadError::Invalid)
    );
}

#[test]
fn a_position_rounds_half_even_and_keeps_its_order() {
    let row = json!({
        "trdSym": "ACME-EQ", "exSeg": "nse_cm", "prod": "CNC",
        "cfBuyQty": "0", "flBuyQty": "8", "cfSellQty": "0", "flSellQty": "0",
        "cfBuyAmt": "0", "buyAmt": "17", "cfSellAmt": "0", "sellAmt": "0",
        "genNum": "1", "genDen": "1", "prcNum": "1", "prcDen": "1",
        "multiplier": "1", "precision": "2",
    });
    let answer = KotakNeoRead::Position.read(&row).expect("a position");
    let items = answer["items"].as_array().expect("items");
    let keys: Vec<&str> = items.iter().filter_map(|pair| pair[0].as_str()).collect();
    assert_eq!(
        keys,
        [
            "symbol",
            "exchange",
            "product",
            "quantity",
            "buy_quantity",
            "sell_quantity",
            "day_buy_quantity",
            "day_sell_quantity",
            "carry_forward_buy_quantity",
            "carry_forward_sell_quantity",
            "average_price",
            "pnl",
            "buy_avg",
            "sell_avg",
            "accounting_complete",
        ]
    );
    // 17 / 8 = 2.125, which rounds to the even 2.12.
    assert_eq!(items[10], json!(["average_price", "2.12"]));
    assert_eq!(items[11], json!(["pnl", "0.00"]));
}
