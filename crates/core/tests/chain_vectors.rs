//! The option-chain analytics against the cases in `vectors/chain/`.
//!
//! Whole numbers compare exactly, floats to a part in 10¹²: room for the
//! order of additions.

use std::path::Path;

use flinttrade_core::options::RiskFreeRate;
use flinttrade_core::options::chain::ChainRow;
use flinttrade_core::options::chain::analytics::{self, OiRow};
use flinttrade_core::options::chain::gamma;
use flinttrade_core::options::chain::portfolio::{self, PositionIn};
use flinttrade_core::options::chain::positioning;
use flinttrade_core::options::chain::smile;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

fn cases(name: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/vectors/chain")
        .join(name);
    let all: Value = serde_json::from_str(&std::fs::read_to_string(&path).expect("read vectors"))
        .expect("parse");
    all["cases"].as_array().expect("cases").clone()
}

/// A float from vector JSON, where `{"$f": "nan"}` stands for what JSON
/// cannot hold.
fn float(value: &Value) -> f64 {
    match value {
        Value::Object(map) => match map["$f"].as_str() {
            Some("nan") => f64::NAN,
            Some("inf") => f64::INFINITY,
            Some("-inf") => f64::NEG_INFINITY,
            other => panic!("bad float tag {other:?}"),
        },
        _ => value
            .as_f64()
            .unwrap_or_else(|| panic!("not a number: {value}")),
    }
}

fn arg<T: DeserializeOwned>(case: &Value, key: &str) -> T {
    serde_json::from_value(case["args"][key].clone()).unwrap_or_else(|e| panic!("{key}: {e}"))
}

fn json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("serialise")
}

/// Whether two values are the same: floats nearly (NaN equal to NaN), whole
/// numbers exactly, the rest structurally.
fn same(want: &Value, got: &Value) -> bool {
    match (want, got) {
        (Value::Number(a), Value::Number(b)) => {
            if a.is_f64() || b.is_f64() {
                let (x, y) = (float(want), float(got));
                (x - y).abs() <= 1e-12 * x.abs().max(1.0)
            } else {
                a == b
            }
        }
        (Value::Object(a), Value::Number(_)) if a.contains_key("$f") => {
            float(want).is_nan() && float(got).is_nan()
        }
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y))
        }
        (Value::Object(a), Value::Object(b)) => {
            a.len() == b.len() && a.iter().all(|(k, v)| b.get(k).is_some_and(|w| same(v, w)))
        }
        _ => want == got,
    }
}

fn is_error(case: &Value) -> bool {
    case["want"].get("error").is_some()
}

fn message(case: &Value) -> &str {
    case["want"]["message"].as_str().expect("message")
}

fn check(case: &Value, got: &Value) {
    let want = &case["want"];
    assert!(
        same(want, got),
        "{} {}\n want {want}\n  got {got}",
        case["fn"],
        serde_json::to_string(&case["args"])
            .unwrap_or_default()
            .chars()
            .take(400)
            .collect::<String>()
    );
}

fn rows(case: &Value, key: &str) -> Vec<ChainRow> {
    arg(case, key)
}

#[test]
fn positioning_as_recorded() {
    let mut seen = 0;
    for case in cases("positioning.json") {
        let got = match case["fn"].as_str().expect("fn") {
            "pcr" => json(&positioning::pcr(&rows(&case, "rows")).expect("fits")),
            "oi_change" => json(
                &positioning::oi_change(&rows(&case, "current"), &rows(&case, "previous"))
                    .expect("fits"),
            ),
            "oi_profile" => {
                let previous: Option<Vec<ChainRow>> = arg(&case, "previous");
                json(
                    &positioning::oi_profile(&rows(&case, "current"), previous.as_deref())
                        .expect("fits"),
                )
            }
            other => panic!("unknown fn {other}"),
        };
        check(&case, &got);
        seen += 1;
    }
    assert_eq!(seen, 72);
}

#[test]
fn analytics_as_recorded() {
    let mut seen = 0;
    for case in cases("analytics.json") {
        let chain: Vec<OiRow> = if case["args"].get("rows").is_some() {
            arg(&case, "rows")
        } else {
            Vec::new()
        };
        match case["fn"].as_str().expect("fn") {
            "unusual_oi" => check(
                &case,
                &json(&analytics::unusual_oi(&chain, arg(&case, "threshold"))),
            ),
            "oi_trend" => {
                let history: Vec<Vec<OiRow>> = arg(&case, "history");
                let asked: usize = arg(&case, "n_sessions");
                // None asked for is all of them.
                let skipped = if asked == 0 {
                    0
                } else {
                    history.len().saturating_sub(asked)
                };
                check(
                    &case,
                    &json(&analytics::oi_trend(&history[skipped..]).expect("fits")),
                );
            }
            other => panic!("unknown fn {other}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 68);
}

#[test]
fn smile_as_recorded() {
    let mut seen = 0;
    for case in cases("smile.json") {
        let got = match case["fn"].as_str().expect("fn") {
            "iv_smile" => json(&smile::iv_smile(&rows(&case, "rows"), arg(&case, "spot"))),
            "iv_percentile" => {
                let history: Vec<f64> = arg(&case, "history");
                json(&smile::iv_percentile(arg(&case, "current"), &history))
            }
            other => panic!("unknown fn {other}"),
        };
        check(&case, &got);
        seen += 1;
    }
    assert_eq!(seen, 40);
}

#[test]
fn gamma_as_recorded() {
    let mut seen = 0;
    for case in cases("gamma.json") {
        match case["fn"].as_str().expect("fn") {
            "gamma_density" => {
                let rate = case["args"]["rate"].as_object().map(|r| {
                    let day = time::Date::parse(
                        r["from"].as_str().expect("from"),
                        time::macros::format_description!("[year]-[month]-[day]"),
                    )
                    .expect("date");
                    RiskFreeRate::new(r["rate"].as_f64().expect("rate"), day).expect("rate")
                });
                let got = gamma::gamma_density(
                    &rows(&case, "rows"),
                    arg(&case, "atm_strike"),
                    arg(&case, "spot"),
                    arg(&case, "days"),
                    rate,
                );
                match got {
                    Ok(density) => check(&case, &json(&density)),
                    Err(error) => {
                        assert!(is_error(&case));
                        assert_eq!(message(&case), error.code());
                    }
                }
            }
            other => panic!("unknown fn {other}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 38);
}

#[test]
fn portfolio_as_recorded() {
    let mut seen = 0;
    for case in cases("portfolio.json") {
        match case["fn"].as_str().expect("fn") {
            "exposures" => {
                let positions: Vec<PositionIn> = arg(&case, "positions");
                check(&case, &json(&portfolio::exposures(&positions)));
            }
            other => panic!("unknown fn {other}"),
        }
        seen += 1;
    }
    assert_eq!(seen, 14);
}
