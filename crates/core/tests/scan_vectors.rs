//! Replays the scan-condition golden vectors recorded from the Python market
//! scanner (`scripts/record_core_vectors/scan.py`) against
//! `flinttrade_core::scan`.
//!
//! A case expects its `rust` answer where it names a register row, and its
//! `python` answer otherwise. Series whose bars Python could not read with
//! `float()` are left to the Python replay (`test_native_scan.py`), since
//! reading the bars stays in Python.

use std::collections::HashMap;
use std::path::Path;

use flinttrade_core::scan::condition::{
    self, CheckFault, Condition, Indicator, Operator, Threshold,
};
use flinttrade_core::scan::evaluate::{self, Bars, Params, Stop};
use flinttrade_core::scan::{figures, rank};
use serde_json::{Map, Value, json};

struct Columns {
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    volume: Vec<f64>,
}

impl Columns {
    fn bars(&self) -> Bars<'_> {
        Bars {
            open: &self.open,
            high: &self.high,
            low: &self.low,
            close: &self.close,
            volume: &self.volume,
        }
    }
}

struct Vectors {
    series: HashMap<String, Option<Columns>>,
    cases: Vec<Value>,
}

/// Python's `float()` of a value the vectors hold.
fn py_float(value: &Value) -> Result<f64, &'static str> {
    match value {
        Value::Number(n) => Ok(n.as_f64().expect("number")),
        Value::Bool(b) => Ok(f64::from(u8::from(*b))),
        Value::String(s) => s.trim().parse().map_err(|_| "ValueError"),
        Value::Object(map) => match map.get("$py").and_then(Value::as_str) {
            Some("float") => Ok(match map["value"].as_str().expect("float text") {
                "nan" => f64::NAN,
                "inf" => f64::INFINITY,
                "-inf" => f64::NEG_INFINITY,
                other => other.parse().expect("float"),
            }),
            Some("int") => {
                let text = map["value"].as_str().expect("int text");
                // An int past the float range raises OverflowError in float().
                let f: f64 = text.parse().expect("int");
                if f.is_finite() {
                    Ok(f)
                } else {
                    Err("OverflowError")
                }
            }
            _ => Err("TypeError"),
        },
        _ => Err("TypeError"),
    }
}

/// Python's `int()` of a value the vectors hold, refused past 64 bits as the
/// bindings refuse it (`scan-params-64-bit`).
fn py_int(value: &Value) -> Result<i64, &'static str> {
    match value {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Ok(i);
            }
            let f = n.as_f64().expect("number");
            #[allow(clippy::cast_possible_truncation)]
            let t = f.trunc() as i64;
            Ok(t)
        }
        Value::Bool(b) => Ok(i64::from(*b)),
        Value::String(s) => s.trim().parse().map_err(|_| "ValueError"),
        Value::Object(map) => match map.get("$py").and_then(Value::as_str) {
            Some("float") => match map["value"].as_str() {
                Some("nan") => Err("ValueError"),
                _ => Err("OverflowError"),
            },
            Some("int") => Err("OverflowError"),
            _ => Err("TypeError"),
        },
        _ => Err("TypeError"),
    }
}

fn load() -> Vectors {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/scan/conditions.json");
    let text = std::fs::read_to_string(path).expect("read scan vectors");
    let file: Value = serde_json::from_str(&text).expect("scan vectors are JSON");
    let mut series = HashMap::new();
    for (name, entry) in file["series"].as_object().expect("series") {
        let columns = entry["numeric"].as_bool().expect("numeric").then(|| {
            let bars = entry["bars"].as_array().expect("bars");
            let col = |key: &str| -> Vec<f64> {
                bars.iter()
                    .map(|b| {
                        let v = b.get(key).unwrap_or(&Value::Null);
                        if key == "volume" && v.is_null() {
                            0.0
                        } else {
                            py_float(v).expect("numeric bar")
                        }
                    })
                    .collect()
            };
            Columns {
                open: col("open"),
                high: col("high"),
                low: col("low"),
                close: col("close"),
                volume: col("volume"),
            }
        });
        series.insert(name.clone(), columns);
    }
    Vectors {
        series,
        cases: file["cases"].as_array().expect("cases").clone(),
    }
}

fn expected(case: &Value) -> &Value {
    case.get("rust").unwrap_or(&case["python"])
}

/// Floats compared bit for bit, NaN equal to NaN.
fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

fn floats(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .expect("array")
        .iter()
        .map(|v| py_float(v).expect("float"))
        .collect()
}

fn threshold(value: &Value) -> Threshold {
    match value.get("tuple") {
        Some(pair) => {
            let p = floats(pair);
            assert_eq!(p.len(), 2);
            Threshold::Pair(p[0], p[1])
        }
        None => Threshold::One(py_float(value).expect("threshold")),
    }
}

fn condition_of(value: &Value) -> Condition {
    Condition {
        indicator: Indicator::from_code(value["indicator"].as_str().expect("indicator"))
            .expect("code"),
        operator: Operator::from_code(value["operator"].as_str().expect("operator")).expect("code"),
        threshold: threshold(&value["value"]),
    }
}

struct JsonParams<'a>(&'a Map<String, Value>);

impl Params for JsonParams<'_> {
    type Error = &'static str;

    fn int(&mut self, key: &'static str, default: i64) -> Result<i64, &'static str> {
        self.0.get(key).map_or(Ok(default), py_int)
    }

    fn float(&mut self, key: &'static str, default: f64) -> Result<f64, &'static str> {
        self.0.get(key).map_or(Ok(default), py_float)
    }
}

fn evaluate_one(cond: &Value, columns: &Columns) -> Result<bool, &'static str> {
    let condition = condition_of(cond);
    let params = cond["params"].as_object().expect("params");
    evaluate::evaluate(&condition, &columns.bars(), &mut JsonParams(params)).map_err(|stop| {
        match stop {
            Stop::Raise(raise) => raise.class(),
            Stop::Param(class) => class,
        }
    })
}

fn answer(result: Result<bool, &'static str>) -> Value {
    match result {
        Ok(b) => json!(b),
        Err(class) => json!({"error": class}),
    }
}

/// A float as Python's `repr` writes the simple values the label cases use.
fn label(cond: &Value) -> String {
    let (ind, op) = (
        cond["indicator"].as_str().expect("ind"),
        cond["operator"].as_str().expect("op"),
    );
    let r = |v: f64| format!("{v:?}");
    match threshold(&cond["value"]) {
        Threshold::Pair(lo, hi) if op == "between" => {
            format!("{ind} between {} and {}", r(lo), r(hi))
        }
        Threshold::Pair(lo, hi) => format!("{ind} {op} ({}, {})", r(lo), r(hi)),
        Threshold::One(v) => format!("{ind} {op} {}", r(v)),
    }
}

#[test]
fn checks_match_python() {
    let v = load();
    let mut seen = 0;
    for case in v.cases.iter().filter(|c| c["kind"] == "check") {
        let input = &case["input"];
        let python = &case["python"];
        let fault = if python.get("error").is_some() {
            let message = python["messages"][0].as_str().expect("message");
            if message.contains("Unknown indicator") {
                Some(CheckFault::UnknownIndicator)
            } else if message.contains("Unknown operator") {
                Some(CheckFault::UnknownOperator)
            } else if message.contains("requires value") {
                Some(CheckFault::BetweenNeedsPair)
            } else {
                // A field pydantic refused before the condition check ran.
                continue;
            }
        } else {
            None
        };
        let is_pair = python
            .get("value")
            .and_then(|v| v.get("tuple"))
            .map_or_else(
                || input["value"].as_array().is_some_and(|a| a.len() == 2),
                |t| t.as_array().is_some_and(|a| a.len() == 2),
            );
        let got = condition::check(
            input["indicator"].as_str(),
            input["operator"].as_str(),
            is_pair,
        );
        assert_eq!(got.err(), fault, "{case}");
        seen += 1;
    }
    assert!(seen > 25, "{seen}");
}

#[test]
fn figures_match_python() {
    let v = load();
    let mut seen = 0;
    for case in v.cases.iter().filter(|c| c["kind"] == "calc") {
        let input = &case["input"];
        let int = |key: &str| input[key].as_i64().expect("period");
        let got: Value = match input["fn"].as_str().expect("fn") {
            "rsi" => figures::rsi(&floats(&input["closes"]), int("period"))
                .map_or_else(|r| json!({"error": r.class()}), fj),
            "ema" => figures::ema(&floats(&input["values"]), int("period")).map_or_else(
                |r| json!({"error": r.class()}),
                |vals| Value::Array(vals.into_iter().map(fj).collect()),
            ),
            "macd" => figures::macd(&floats(&input["closes"]), int("fast"), int("slow"), int("signal"))
                .map_or_else(
                    |r| json!({"error": r.class()}),
                    |m| json!({"tuple": [fj(m.line), fj(m.signal), fj(m.line_before), fj(m.signal_before)]}),
                ),
            "atr" => figures::atr(
                &floats(&input["highs"]),
                &floats(&input["lows"]),
                &floats(&input["closes"]),
                int("period"),
            )
            .map_or_else(|r| json!({"error": r.class()}), fj),
            "bollinger_width" => fj(figures::bollinger_width(&floats(&input["closes"]), int("period"), 2.0)),
            other => panic!("unknown figure {other}"),
        };
        assert!(
            same_json(&got, expected(case)),
            "{}\n got {got}",
            case_head(case)
        );
        seen += 1;
    }
    assert!(seen > 500, "{seen}");
}

fn case_head(case: &Value) -> String {
    let text = case.to_string();
    text.chars().take(600).collect()
}

/// A float as the vectors write it.
fn fj(value: f64) -> Value {
    if value.is_nan() {
        json!({"$py": "float", "value": "nan"})
    } else if value.is_infinite() {
        json!({"$py": "float", "value": if value > 0.0 { "inf" } else { "-inf" }})
    } else {
        serde_json::Number::from_f64(value).map_or(Value::Null, Value::Number)
    }
}

/// JSON equality with floats compared bit for bit.
fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            same(x.as_f64().expect("x"), y.as_f64().expect("y"))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_json(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, p)| y.get(k).is_some_and(|q| same_json(p, q)))
        }
        _ => a == b,
    }
}

#[test]
fn evaluations_match_python() {
    let v = load();
    let (mut seen, mut registered) = (0, 0);
    for case in v.cases.iter().filter(|c| c["kind"] == "evaluate") {
        let name = case["input"]["series"].as_str().expect("series");
        let Some(columns) = v.series[name].as_ref() else {
            continue;
        };
        let got = answer(evaluate_one(&case["input"]["condition"], columns));
        assert_eq!(&got, expected(case), "{}", case_head(case));
        seen += 1;
        if case.get("register").is_some() {
            assert_eq!(case["register"], "scan-params-64-bit");
            registered += 1;
        }
    }
    assert!(seen > 8000, "{seen}");
    assert!(registered > 100, "{registered}");
}

#[test]
fn combinations_match_python() {
    let v = load();
    let mut seen = 0;
    for case in v.cases.iter().filter(|c| c["kind"] == "combine") {
        let name = case["input"]["series"].as_str().expect("series");
        let conds = case["input"]["conditions"].as_array().expect("conditions");
        let held: Vec<bool> = match v.series[name].as_ref() {
            Some(columns) => conds
                .iter()
                .map(|c| evaluate_one(c, columns).unwrap_or(false))
                .collect(),
            // Bars Python could not read: every condition raised.
            None => vec![false; conds.len()],
        };
        let combined = evaluate::combine(&held);
        let labels: Vec<String> = combined.held.iter().map(|&i| label(&conds[i])).collect();
        let got = json!([combined.matched, labels, fj(combined.score)]);
        assert!(
            same_json(&got, expected(case)),
            "{}\n got {got}",
            case_head(case)
        );
        seen += 1;
    }
    assert!(seen > 100, "{seen}");
}

#[test]
fn scans_match_python() {
    let v = load();
    let mut seen = 0;
    for case in v.cases.iter().filter(|c| c["kind"] == "scan") {
        let config = &case["input"]["config"];
        let conds = config["conditions"].as_array().expect("conditions");
        let symbols = case["input"]["symbols"].as_object().expect("symbols");
        let mut found: Vec<(String, rank::Row, Vec<String>)> = Vec::new();
        for symbol in config["custom_symbols"].as_array().expect("custom symbols") {
            let symbol = symbol.as_str().expect("symbol");
            let source = symbols[symbol].as_str().expect("source");
            if source == "raise" {
                continue;
            }
            let Some(columns) = v.series[source].as_ref() else {
                continue;
            };
            if columns.close.is_empty() {
                continue;
            }
            let held: Vec<bool> = conds
                .iter()
                .map(|c| evaluate_one(c, columns).unwrap_or(false))
                .collect();
            let combined = evaluate::combine(&held);
            if !combined.matched {
                continue;
            }
            let n = columns.close.len();
            let row = rank::row(rank::Hit {
                last_close: columns.close[n - 1],
                close_before: (n >= 2).then(|| columns.close[n - 2]),
                score: combined.score,
            });
            let labels = combined.held.iter().map(|&i| label(&conds[i])).collect();
            found.push((symbol.to_owned(), row, labels));
        }
        let keys: Vec<(f64, Vec<u32>)> = found
            .iter()
            .map(|(s, r, _)| (r.score, s.chars().map(u32::from).collect()))
            .collect();
        let got: Vec<Value> = rank::order(&keys)
            .into_iter()
            .map(|i| {
                let (symbol, row, labels) = &found[i];
                json!({
                    "symbol": symbol,
                    "exchange": "NSE",
                    "ltp": fj(row.ltp),
                    "change_pct": fj(row.change_pct),
                    "matched_conditions": labels,
                    "score": fj(row.score),
                    "scan_time": "<scan_time>",
                })
            })
            .collect();
        assert!(
            same_json(&Value::Array(got.clone()), expected(case)),
            "{}\n got {got:?}",
            case_head(case)
        );
        seen += 1;
    }
    assert!(seen >= 8, "{seen}");
}
