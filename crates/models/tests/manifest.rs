//! A model loads only when its bytes, input and outputs match its manifest,
//! and scores only well-formed rows.

use flinttrade_models::{Manifest, ModelError, TabularModel};
use serde_json::{Value, json};

const MANIFEST: &str = include_str!("vectors/regime_forest.manifest.json");
const ONNX: &[u8] = include_bytes!("vectors/regime_forest.onnx");

fn manifest() -> Value {
    serde_json::from_str(MANIFEST).expect("manifest parses")
}

fn load(manifest: &Value) -> Result<TabularModel, ModelError> {
    TabularModel::load(&manifest.to_string(), ONNX)
}

fn model() -> TabularModel {
    TabularModel::load(MANIFEST, ONNX).expect("model loads")
}

#[test]
fn the_fixture_manifest_reads_back() {
    let parsed = Manifest::from_json(MANIFEST).expect("manifest parses");
    assert_eq!(parsed.name, "regime_forest");
    assert_eq!(parsed.input.features.len(), 5);
    let again: Value = serde_json::to_value(&parsed).expect("manifest serialises");
    assert_eq!(again, manifest());
}

#[test]
fn changed_bytes_are_refused() {
    let mut bytes = ONNX.to_vec();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    let err = TabularModel::load(MANIFEST, &bytes).expect_err("changed bytes");
    assert!(matches!(err, ModelError::DigestMismatch { .. }), "{err}");
}

#[test]
fn a_different_pin_is_refused() {
    let mut m = manifest();
    m["onnx_sha256"] = json!("0".repeat(64));
    assert!(matches!(load(&m), Err(ModelError::DigestMismatch { .. })));
}

#[test]
fn a_malformed_pin_is_refused() {
    let mut m = manifest();
    let upper = m["onnx_sha256"].as_str().expect("digest").to_uppercase();
    m["onnx_sha256"] = json!(upper);
    assert!(matches!(load(&m), Err(ModelError::InvalidManifest(_))));
}

#[test]
fn another_schema_is_refused() {
    let mut m = manifest();
    m["schema"] = json!(2);
    assert!(matches!(load(&m), Err(ModelError::UnsupportedSchema(2))));
}

#[test]
fn unknown_fields_are_refused() {
    let mut m = manifest();
    m["input"]["scale"] = json!(1.0);
    assert!(matches!(load(&m), Err(ModelError::ManifestJson(_))));
}

#[test]
fn another_dtype_is_refused() {
    let mut m = manifest();
    m["input"]["dtype"] = json!("float64");
    assert!(matches!(load(&m), Err(ModelError::ManifestJson(_))));
}

#[test]
fn a_missing_feature_is_refused() {
    let mut m = manifest();
    m["input"]["features"]
        .as_array_mut()
        .expect("features")
        .pop();
    let err = load(&m).expect_err("four features for a five-feature model");
    assert!(
        matches!(
            err,
            ModelError::FeatureCount {
                expected: 4,
                found: 5
            }
        ),
        "{err}"
    );
}

#[test]
fn a_repeated_feature_is_refused() {
    let mut m = manifest();
    m["input"]["features"][1] = json!("rsi_14");
    assert!(matches!(load(&m), Err(ModelError::InvalidManifest(_))));
}

#[test]
fn another_input_name_is_refused() {
    let mut m = manifest();
    m["input"]["name"] = json!("rows");
    assert!(matches!(load(&m), Err(ModelError::InputName { .. })));
}

#[test]
fn a_missing_output_is_refused() {
    let mut m = manifest();
    m["output"]["probabilities"] = json!("scores");
    assert!(matches!(load(&m), Err(ModelError::MissingOutput(_))));
}

#[test]
fn a_label_count_that_differs_is_refused() {
    let mut m = manifest();
    m["output"]["labels"].as_array_mut().expect("labels").pop();
    let err = load(&m).expect_err("two labels for three classes");
    assert!(
        matches!(
            err,
            ModelError::LabelCount {
                expected: 2,
                found: 3
            }
        ),
        "{err}"
    );
}

#[test]
fn rows_of_the_wrong_width_are_refused() {
    let err = model().score(&[vec![0.5; 4]]).expect_err("short row");
    assert!(
        matches!(
            err,
            ModelError::RowWidth {
                row: 0,
                expected: 5,
                found: 4
            }
        ),
        "{err}"
    );
}

#[test]
fn values_that_are_not_finite_in_f32_are_refused() {
    let model = model();
    for bad in [f64::NAN, f64::INFINITY, 1e39] {
        let row = [0.5, 0.0, 0.01, 0.02, bad];
        let err = model.score(&[row]).expect_err("not finite");
        assert!(matches!(&err, ModelError::NotFinite { row: 0, feature } if feature == "return_5"));
    }
}

#[test]
fn no_rows_score_to_nothing() {
    let rows: [Vec<f64>; 0] = [];
    assert!(model().score(&rows).expect("no rows").is_empty());
}

#[test]
fn named_rows_need_every_feature_once() {
    let model = model();
    let full = [
        ("rsi_14", 0.5),
        ("ema_ratio", 0.0),
        ("atr_norm", 0.01),
        ("bb_width", 0.02),
        ("return_5", 0.0),
    ];
    let scored = model.score_named(full).expect("full row");
    assert_eq!(scored.probabilities.len(), 3);
    let sum: f32 = scored.probabilities.iter().sum();
    assert!((sum - 1.0).abs() < 1e-5, "probabilities sum to {sum}");

    let err = model
        .score_named(full[..4].iter().copied())
        .expect_err("missing");
    assert!(matches!(&err, ModelError::MissingFeature(name) if name == "return_5"));

    let mut extra = full.to_vec();
    extra.push(("pcr", 1.0));
    let err = model.score_named(extra).expect_err("unknown");
    assert!(matches!(&err, ModelError::UnknownFeature(name) if name == "pcr"));

    let mut twice = full.to_vec();
    twice.push(("rsi_14", 0.4));
    let err = model.score_named(twice).expect_err("twice");
    assert!(matches!(&err, ModelError::RepeatedFeature(name) if name == "rsi_14"));
}
