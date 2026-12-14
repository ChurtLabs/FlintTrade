//! Replays the indicator vectors recorded from the Python indicator copies
//! (since removed; the vectors stay as the record of their numbers), and
//! checks the port against TA-Lib, an independent reference recorded at the
//! same time (TA-Lib is never a dependency; only its numbers are kept).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use flinttrade_core::indicators::catalogue::{self, Bars, Params, STREAM_CODES, Series};
use flinttrade_core::indicators::pivots::{PivotMethod, pivot_levels};
use flinttrade_core::indicators::volume::session_anchors;
use serde_json::Value;

/// Relative tolerance of the plan: |a - b| <= 1e-9 * max(1, |a|, |b|).
const TOLERANCE: f64 = 1e-9;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors/indicators")
}

fn load(name: &str) -> Value {
    let text = fs::read_to_string(dir().join(name)).expect("vector file");
    serde_json::from_str(&text).expect("vector json")
}

fn floats(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .expect("array")
        .iter()
        .map(|v| v.as_f64().unwrap_or(f64::NAN))
        .collect()
}

struct Data {
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    volume: Vec<f64>,
    minute: Option<Vec<u16>>,
    day: Option<Vec<i64>>,
}

fn series() -> BTreeMap<String, Data> {
    let file = load("series.json");
    let mut out = BTreeMap::new();
    for s in file["series"].as_array().expect("series") {
        let ints = |key: &str| -> Option<Vec<i64>> {
            s.get(key).map(|v| {
                v.as_array()
                    .expect("ints")
                    .iter()
                    .map(|x| x.as_i64().expect("int"))
                    .collect()
            })
        };
        out.insert(
            s["name"].as_str().expect("name").to_owned(),
            Data {
                open: floats(&s["open"]),
                high: floats(&s["high"]),
                low: floats(&s["low"]),
                close: floats(&s["close"]),
                volume: floats(&s["volume"]),
                minute: ints("minute").map(|m| {
                    m.into_iter()
                        .map(|x| u16::try_from(x).expect("minute"))
                        .collect()
                }),
                day: ints("day"),
            },
        );
    }
    out
}

fn params(value: &Value) -> Vec<(String, f64)> {
    value
        .as_object()
        .expect("params")
        .iter()
        .map(|(k, v)| (k.clone(), v.as_f64().expect("number")))
        .collect()
}

fn close_enough(a: f64, b: f64, tolerance: f64) -> bool {
    if a.is_nan() || b.is_nan() {
        return a.is_nan() && b.is_nan();
    }
    (a - b).abs() <= tolerance * 1f64.max(a.abs()).max(b.abs())
}

fn anchors(case: &Value, data: &Data) -> Option<Vec<bool>> {
    match case.get("anchors").and_then(Value::as_str) {
        Some("session") => Some(session_anchors(
            data.minute.as_ref().expect("minutes"),
            &[555],
        )),
        Some("date") => {
            let day = data.day.as_ref().expect("days");
            Some(
                (0..day.len())
                    .map(|i| i > 0 && day[i] != day[i - 1])
                    .collect(),
            )
        }
        _ => None,
    }
}

fn run(
    case: &Value,
    all: &BTreeMap<String, Data>,
    stream: bool,
) -> flinttrade_core::indicators::IndicatorResult<catalogue::Outputs> {
    let data = &all[case["series"].as_str().expect("series name")];
    let anchors = anchors(case, data);
    let bars = Bars {
        open: &data.open,
        high: &data.high,
        low: &data.low,
        close: &data.close,
        volume: &data.volume,
        anchors: anchors.as_deref(),
    };
    let owned = params(&case["params"]);
    let pairs: Vec<(&str, f64)> = owned.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let code = case["code"].as_str().expect("code");
    if stream {
        catalogue::stream(code, &bars, Params(&pairs))
    } else {
        catalogue::compute(code, &bars, Params(&pairs))
    }
}

fn label(case: &Value) -> String {
    format!(
        "{} on {} with {}",
        case["code"], case["series"], case["params"]
    )
}

fn check_outputs(case: &Value, got: &catalogue::Outputs) -> Vec<String> {
    let want = case["outputs"].as_object().expect("outputs");
    let mut problems = Vec::new();
    assert_eq!(got.len(), want.len(), "{}: output count", label(case));
    for (name, series) in got {
        let expected = &want[*name];
        match series {
            Series::Values(values) => {
                let expected = floats(expected);
                assert_eq!(
                    values.len(),
                    expected.len(),
                    "{}: {name} length",
                    label(case)
                );
                for (i, (a, b)) in values.iter().zip(&expected).enumerate() {
                    if !close_enough(*a, *b, TOLERANCE) {
                        problems.push(format!("{} {name}[{i}]: rust {a} python {b}", label(case)));
                        break;
                    }
                }
            }
            Series::Flags(flags) => {
                let expected: Vec<bool> = expected
                    .as_array()
                    .expect("flags")
                    .iter()
                    .map(|v| v.as_bool().expect("bool"))
                    .collect();
                if *flags != expected {
                    problems.push(format!("{} {name}: flags differ", label(case)));
                }
            }
        }
    }
    problems
}

fn same_bits(a: &catalogue::Outputs, b: &catalogue::Outputs) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|((na, sa), (nb, sb))| {
            na == nb
                && match (sa, sb) {
                    (Series::Values(x), Series::Values(y)) => {
                        x.len() == y.len()
                            && x.iter().zip(y).all(|(p, q)| {
                                p.to_bits() == q.to_bits() || (p.is_nan() && q.is_nan())
                            })
                    }
                    (Series::Flags(x), Series::Flags(y)) => x == y,
                    _ => false,
                }
        })
}

#[test]
fn replays_python_cases() {
    let all = series();
    let mut problems = Vec::new();
    let mut count = 0;
    for file in [
        "cases_synthetic.json",
        "cases_nifty.json",
        "cases_ramp.json",
        "cases_short.json",
    ] {
        for case in load(file)["cases"].as_array().expect("cases") {
            count += 1;
            let got = run(case, &all, false);
            if case.get("error").is_some() {
                if got.is_ok() {
                    problems.push(format!("{}: Python refuses, Rust does not", label(case)));
                }
                continue;
            }
            match got {
                Ok(got) => problems.extend(check_outputs(case, &got)),
                Err(e) => problems.push(format!("{}: Rust refused with {}", label(case), e.code())),
            }
        }
    }
    assert!(count > 150, "only {count} cases");
    assert!(
        problems.is_empty(),
        "{} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

#[test]
fn incremental_equals_batch_on_every_case() {
    let all = series();
    let mut checked = 0;
    for file in [
        "cases_synthetic.json",
        "cases_nifty.json",
        "cases_ramp.json",
        "cases_short.json",
    ] {
        for case in load(file)["cases"].as_array().expect("cases") {
            if !STREAM_CODES.contains(&case["code"].as_str().expect("code")) {
                continue;
            }
            let batch = run(case, &all, false);
            let stream = run(case, &all, true);
            match (batch, stream) {
                (Ok(b), Ok(s)) => {
                    assert!(
                        same_bits(&b, &s),
                        "{}: stream differs from batch",
                        label(case)
                    );
                    checked += 1;
                }
                (Err(_), _) => {}
                (Ok(_), Err(e)) => panic!("{}: stream refused with {}", label(case), e.code()),
            }
        }
    }
    assert!(checked > 40, "only {checked} stream cases");
}

#[test]
fn refuses_what_python_refuses_and_bad_periods() {
    let all = series();
    for case in load("errors.json")["cases"].as_array().expect("cases") {
        assert!(
            run(case, &all, false).is_err(),
            "{}: Rust accepts",
            label(case)
        );
    }
}

#[test]
fn pivot_levels_match_python() {
    for case in load("pivots.json")["cases"].as_array().expect("cases") {
        let method =
            PivotMethod::from_code(case["method"].as_str().expect("method")).expect("known");
        let got = pivot_levels(
            case["high"].as_f64().expect("high"),
            case["low"].as_f64().expect("low"),
            case["close"].as_f64().expect("close"),
            case["open"].as_f64(),
            method,
        )
        .expect("levels");
        let levels = &case["levels"];
        let mut pairs = vec![("pivot", Some(got.pivot)), ("r4", got.r4), ("s4", got.s4)];
        for (i, name) in ["r1", "r2", "r3"].iter().enumerate() {
            pairs.push((name, Some(got.r[i])));
        }
        for (i, name) in ["s1", "s2", "s3"].iter().enumerate() {
            pairs.push((name, Some(got.s[i])));
        }
        for (name, value) in pairs {
            let want = levels.get(name).and_then(Value::as_f64);
            match (value, want) {
                (Some(a), Some(b)) => {
                    assert!(close_enough(a, b, TOLERANCE), "{case} {name}: {a} vs {b}")
                }
                (None, None) => {}
                _ => panic!("{case} {name}: presence differs"),
            }
            // The screener rounds to two places (Python's round, half to
            // even on the binary value); the port leaves rounding to the
            // caller, so the rounded level is within half a paisa of it.
            if let (Some(a), Some(r)) = (value, case["rounded"].get(name).and_then(Value::as_f64)) {
                assert!(
                    (a - r).abs() <= 0.005 + 1e-9,
                    "{case} {name}: rounded {a} vs {r}"
                );
            }
        }
    }
}

#[test]
fn agrees_with_talib() {
    let all = series();
    let file = load("talib.json");
    let mut checked = 0;
    let mut problems = Vec::new();
    for case in file["cases"].as_array().expect("cases") {
        let skip: Vec<u64> = case["skip"]
            .as_array()
            .expect("skip")
            .iter()
            .map(|v| v.as_u64().expect("index"))
            .collect();
        let got = run(case, &all, false).expect("computes");
        let output = case["output"].as_str().expect("output");
        let Some((_, Series::Values(values))) = got.iter().find(|(n, _)| *n == output) else {
            panic!("{}: no output {output}", label(case));
        };
        let reference = floats(&case["talib"]);
        let tail = usize::try_from(case["tail"].as_u64().expect("tail")).expect("tail");
        let tolerance = case["tolerance"].as_f64().expect("tolerance");
        let start = values.len().saturating_sub(tail);
        let mut compared = 0;
        for i in start..values.len() {
            let (a, b) = (values[i], reference[i]);
            if a.is_nan() || b.is_nan() || skip.contains(&(i as u64)) {
                continue;
            }
            if !close_enough(a, b, tolerance) {
                problems.push(format!(
                    "{} {output}[{i}]: rust {a} talib {b} ({})",
                    label(case),
                    case["note"]
                ));
                break;
            }
            compared += 1;
        }
        if compared <= 20 && problems.is_empty() {
            problems.push(format!("{}: only {compared} values compared", label(case)));
        }
        checked += 1;
    }
    assert!(
        problems.is_empty(),
        "{} problems:\n{}",
        problems.len(),
        problems.join("\n")
    );
    assert!(checked >= 40, "only {checked} TA-Lib cases");
}
