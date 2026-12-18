//! Golden vectors: the Rust feature rows, labels and splits against Python's.
//!
//! `scripts/record_models_vectors/features.py` runs `engineer_features`,
//! `generate_labels` and `walk_forward_split_bounds` from
//! `flinttrade_ai.signals` and records what each returns or raises.

use flinttrade_models::features::{
    Bar, FEATURE_NAMES, FeatureError, LabelRule, MarketData, engineer_features, generate_labels,
    walk_forward_split_bounds,
};
use serde::Deserialize;
use serde_json::Value;

/// The largest gap allowed between a Rust feature and Python's. The port
/// does the same float operations in the same order, so the gap measured
/// when recording was 0; this only allows for a different C library pow.
const TOLERANCE: f64 = 1e-9;

#[derive(Deserialize)]
struct Document {
    features: Vec<FeatureCase>,
    labels: Labels,
    labels_zero_close: ZeroClose,
    splits: Vec<SplitCase>,
}

#[derive(Deserialize)]
struct RawBar {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    volume: f64,
}

#[derive(Deserialize)]
struct FeatureCase {
    name: String,
    bars: Vec<RawBar>,
    pcr: Option<Vec<f64>>,
    max_pain: Option<Vec<f64>>,
    iv_percentile: Option<Vec<f64>>,
    names: Option<Vec<String>>,
    rows: Option<Vec<Vec<f64>>>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct Labels {
    closes: Vec<f64>,
    cases: Vec<serde_json::Map<String, Value>>,
}

#[derive(Deserialize)]
struct ZeroClose {
    closes: Vec<f64>,
    error: String,
}

#[derive(Deserialize)]
struct SplitCase {
    count: usize,
    test_ratio: f64,
    lookahead: usize,
    bounds: Option<(usize, usize)>,
    error: Option<String>,
}

fn document() -> Document {
    serde_json::from_str(include_str!("vectors/features.json")).expect("features.json")
}

/// A recorded number: JSON numbers as they are, non-finite ones as text.
fn number(value: &Value) -> f64 {
    match value {
        Value::Number(number) => number.as_f64().expect("f64"),
        Value::String(text) => match text.as_str() {
            "nan" => f64::NAN,
            "inf" => f64::INFINITY,
            "-inf" => f64::NEG_INFINITY,
            other => panic!("unknown number {other}"),
        },
        other => panic!("not a number: {other}"),
    }
}

fn gap(left: f64, right: f64) -> f64 {
    if left.to_bits() == right.to_bits() {
        0.0
    } else {
        (left - right).abs() / right.abs().max(1.0)
    }
}

#[test]
fn feature_rows_match_python() {
    let mut largest = 0.0_f64;
    let mut checked = 0;
    for case in document().features {
        let bars: Vec<Bar> = case
            .bars
            .iter()
            .map(|bar| Bar {
                open: bar.open,
                high: bar.high,
                low: bar.low,
                close: bar.close,
                volume: bar.volume,
            })
            .collect();
        let market = MarketData {
            pcr: case.pcr.as_deref(),
            max_pain: case.max_pain.as_deref(),
            iv_percentile: case.iv_percentile.as_deref(),
        };
        let result = engineer_features(&bars, market);
        if let Some(error) = case.error {
            assert_eq!(error, "ZeroDivisionError", "{}", case.name);
            assert!(
                matches!(result, Err(FeatureError::ZeroClose { .. })),
                "{}: {result:?}",
                case.name
            );
            continue;
        }
        let rows = result.unwrap_or_else(|error| panic!("{}: {error}", case.name));
        let expected = case.rows.expect("rows");
        assert_eq!(rows.len(), expected.len(), "{}", case.name);
        if let Some(names) = case.names.filter(|names| !names.is_empty()) {
            assert_eq!(names, FEATURE_NAMES, "{}", case.name);
        }
        for (index, (row, want)) in rows.iter().zip(&expected).enumerate() {
            assert_eq!(want.len(), FEATURE_NAMES.len());
            for (column, (got, want)) in row.iter().zip(want).enumerate() {
                let difference = gap(*got, *want);
                largest = largest.max(difference);
                assert!(
                    difference <= TOLERANCE,
                    "{} row {index} {}: {got} != {want}",
                    case.name,
                    FEATURE_NAMES[column]
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 8_000, "only {checked} values");
    // The port is exact today; a gap means an operation changed order.
    assert!(largest <= TOLERANCE, "largest gap {largest:e}");
}

#[test]
fn labels_match_python() {
    let document = document();
    let closes = document.labels.closes;
    for case in document.labels.cases {
        let defaults = LabelRule::default();
        let rule = LabelRule {
            lookahead: case
                .get("lookahead")
                .and_then(Value::as_u64)
                .map_or(defaults.lookahead, |value| {
                    usize::try_from(value).expect("usize")
                }),
            threshold_pct: case
                .get("threshold_pct")
                .map_or(defaults.threshold_pct, number),
            buy_threshold_pct: case.get("buy_threshold_pct").map(number),
            sell_threshold_pct: case.get("sell_threshold_pct").map(number),
        };
        let result = generate_labels(&closes, rule);
        match (case.get("labels"), case.get("error")) {
            (Some(Value::Array(labels)), None) => {
                let got: Vec<u64> = result
                    .expect("labels")
                    .iter()
                    .map(|label| u64::from(label.class()))
                    .collect();
                let want: Vec<u64> = labels.iter().map(|v| v.as_u64().expect("u64")).collect();
                assert_eq!(got, want, "{case:?}");
            }
            (None, Some(Value::String(error))) => {
                assert_eq!(result.expect_err("refused").to_string(), *error, "{case:?}");
            }
            other => panic!("bad case {other:?}"),
        }
    }
    let zero = document.labels_zero_close;
    assert_eq!(zero.error, "ZeroDivisionError");
    assert!(matches!(
        generate_labels(&zero.closes, LabelRule::default()),
        Err(FeatureError::ZeroClose { index: 25 })
    ));
}

#[test]
fn splits_match_python() {
    for case in document().splits {
        let result = walk_forward_split_bounds(case.count, case.test_ratio, case.lookahead);
        match (case.bounds, case.error) {
            (Some(bounds), None) => assert_eq!(result, Ok(bounds)),
            (None, Some(error)) => {
                assert_eq!(result.expect_err("refused").to_string(), error);
            }
            _ => panic!("bad split case"),
        }
    }
}
