//! Golden vectors: tract's scores against the Python joblib models'.
//!
//! `scripts/record_models_vectors/tabular.py` trains one model of each kind
//! through FlintTrade's Python code, reloads it with joblib, exports it to
//! ONNX and records feature rows with the joblib model's probabilities.
//! Each test here loads the ONNX file with its manifest and scores the same
//! rows.

use flinttrade_models::{ModelKind, TabularModel};
use serde::Deserialize;

/// The largest gap allowed between a tract probability and the joblib one.
/// The trees compare and add in 32-bit floats; Python adds in 64-bit.
const TOLERANCE: f64 = 1e-5;

#[derive(Deserialize)]
struct Vectors {
    rows: Vec<Vec<f64>>,
    probabilities: Vec<Vec<f64>>,
}

struct Fixture {
    manifest: &'static str,
    onnx: &'static [u8],
    vectors: &'static str,
}

macro_rules! fixture {
    ($name:literal) => {
        Fixture {
            manifest: include_str!(concat!("vectors/", $name, ".manifest.json")),
            onnx: include_bytes!(concat!("vectors/", $name, ".onnx")),
            vectors: include_str!(concat!("vectors/", $name, ".vectors.json")),
        }
    };
}

/// The first index of the largest value, as Python's `max` over indices picks.
fn argmax(values: &[f64]) -> usize {
    let mut best = 0;
    for (ix, value) in values.iter().enumerate() {
        if *value > values[best] {
            best = ix;
        }
    }
    best
}

/// Score the fixture's rows and return the largest gap from joblib.
fn replay(fixture: &Fixture, kind: ModelKind, labels: &[&str]) -> f64 {
    let model = TabularModel::load(fixture.manifest, fixture.onnx).expect("model loads");
    assert_eq!(model.manifest().kind, kind);
    assert_eq!(model.labels(), labels);
    let vectors: Vectors = serde_json::from_str(fixture.vectors).expect("vectors parse");
    assert!(!vectors.rows.is_empty());
    assert_eq!(vectors.rows.len(), vectors.probabilities.len());

    let scored = model.score(&vectors.rows).expect("rows score");
    assert_eq!(scored.len(), vectors.rows.len());
    let mut worst = 0.0_f64;
    for (row, (got, want)) in scored.iter().zip(&vectors.probabilities).enumerate() {
        assert_eq!(got.probabilities.len(), want.len(), "row {row}");
        for (class, (g, w)) in got.probabilities.iter().zip(want).enumerate() {
            let gap = (f64::from(*g) - w).abs();
            assert!(
                gap <= TOLERANCE,
                "row {row} class {class}: tract {g}, joblib {w}"
            );
            worst = worst.max(gap);
        }
        assert_eq!(
            got.best,
            argmax(want),
            "row {row}: the predicted class differs"
        );
    }

    // A row at a time gives the same scores as the batch.
    for (row, batch) in vectors.rows.iter().zip(&scored) {
        let single = model.score(&[row]).expect("one row scores");
        assert_eq!(single[0].best, batch.best);
        assert_eq!(single[0].probabilities.len(), batch.probabilities.len());
        // Batched and single-row runs may sum in a different order, so the
        // last float bit can differ between them on some CPUs.
        for (s, b) in single[0].probabilities.iter().zip(&batch.probabilities) {
            assert!((s - b).abs() <= 1e-6, "single {s}, batch {b}");
        }
    }
    worst
}

#[test]
fn signal_lightgbm_matches_joblib() {
    let worst = replay(
        &fixture!("signal_lightgbm"),
        ModelKind::LightGbm,
        &["SELL", "HOLD", "BUY"],
    );
    assert!(worst <= TOLERANCE);
}

#[test]
fn advisor_catboost_matches_joblib() {
    let worst = replay(
        &fixture!("advisor_catboost"),
        ModelKind::CatBoost,
        &["SELL", "HOLD", "BUY"],
    );
    assert!(worst <= TOLERANCE);
}

#[test]
fn regime_forest_matches_joblib() {
    let worst = replay(
        &fixture!("regime_forest"),
        ModelKind::RandomForest,
        &["BEAR", "SIDEWAYS", "BULL"],
    );
    assert!(worst <= TOLERANCE);
}

#[test]
fn named_features_score_in_manifest_order() {
    let fixture = fixture!("signal_lightgbm");
    let model = TabularModel::load(fixture.manifest, fixture.onnx).expect("model loads");
    let vectors: Vectors = serde_json::from_str(fixture.vectors).expect("vectors parse");
    let row = &vectors.rows[0];
    // Hand the features over back to front; the manifest puts them in order.
    let named = model
        .features()
        .iter()
        .map(String::as_str)
        .zip(row.iter().copied())
        .rev();
    let by_name = model.score_named(named).expect("named row scores");
    let by_order = model.score(&[row]).expect("row scores");
    assert_eq!(by_name, by_order[0]);
}
