//! Scan figures and conditions on recorded bars
//! (`vectors/scan/conditions.json`): worked-out answers that must not move.

use std::collections::HashMap;
use std::path::Path;

use flinttrade_core::scan::condition::{Condition, Indicator, Operator, Threshold};
use flinttrade_core::scan::evaluate::{Bars, Params, evaluate};
use flinttrade_core::scan::figures;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
struct Vectors {
    series: HashMap<String, Series>,
    figures: Vec<Value>,
    conditions: Vec<Case>,
}

#[derive(Deserialize)]
struct Series {
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    volume: Vec<f64>,
}

#[derive(Debug, Deserialize)]
struct Case {
    series: String,
    indicator: String,
    operator: String,
    value: Level,
    params: HashMap<String, f64>,
    want: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(untagged)]
enum Level {
    One(f64),
    Pair(f64, f64),
}

struct Given<'a>(&'a HashMap<String, f64>);

impl Params for Given<'_> {
    fn given(&self, key: &str) -> Option<Option<f64>> {
        Some(self.0.get(key).copied())
    }
}

fn load() -> Vectors {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/scan/conditions.json");
    let text = std::fs::read_to_string(path).expect("read the scan vectors");
    serde_json::from_str(&text).expect("the scan vectors are JSON")
}

#[test]
fn figures_as_recorded() {
    let cases = load().figures;
    assert!(cases.len() > 150, "{}", cases.len());
    for case in &cases {
        let values =
            |key: &str| -> Vec<f64> { serde_json::from_value(case[key].clone()).expect("numbers") };
        let bars = |key: &str| -> usize {
            serde_json::from_value(case[key].clone()).expect("a number of bars")
        };
        // A figure that is not a number is written as null.
        let got = match case["fn"].as_str().expect("a figure") {
            "rsi" => json!(figures::rsi(&values("closes"), bars("period"))),
            "ema" => json!(figures::ema(&values("values"), bars("period"))),
            "macd" => {
                let closes = values("closes");
                let m = figures::macd(&closes, bars("fast"), bars("slow"), bars("signal"));
                json!([m.line, m.signal, m.line_before, m.signal_before])
            }
            "atr" => {
                let (highs, lows) = (values("highs"), values("lows"));
                json!(figures::atr(
                    &highs,
                    &lows,
                    &values("closes"),
                    bars("period")
                ))
            }
            "bollinger_width" => {
                json!(figures::bollinger_width(&values("closes"), bars("period")))
            }
            other => panic!("unknown figure {other}"),
        };
        assert_eq!(numbers(&got), numbers(&case["want"]), "{case}");
    }
}

/// The numbers of an answer, whole or not, bit for bit.
fn numbers(value: &Value) -> Vec<Option<u64>> {
    match value {
        Value::Array(all) => all.iter().flat_map(numbers).collect(),
        one => vec![one.as_f64().map(f64::to_bits)],
    }
}

#[test]
fn conditions_as_recorded() {
    let vectors = load();
    assert!(vectors.conditions.len() > 400);
    for case in &vectors.conditions {
        let series = &vectors.series[&case.series];
        let bars = Bars {
            open: &series.open,
            high: &series.high,
            low: &series.low,
            close: &series.close,
            volume: &series.volume,
        };
        let condition = Condition {
            indicator: Indicator::from_code(&case.indicator).expect("an indicator"),
            operator: Operator::from_code(&case.operator).expect("an operator"),
            threshold: match case.value {
                Level::One(level) => Threshold::One(level),
                Level::Pair(low, high) => Threshold::Pair(low, high),
            },
        };
        let holds = evaluate(&condition, &bars, &Given(&case.params)).unwrap_or(false);
        assert_eq!(holds, case.want, "{case:?}");
    }
}
