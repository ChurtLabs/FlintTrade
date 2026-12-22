//! Perpetual models: training, the manifest's digest and checks, and
//! scoring.

use flinttrade_models::perpetual::{
    MAX_BUDGET, NATIVE_MANIFEST_SCHEMA, NativeKind, NativeManifest, PERPETUAL_VERSION,
};
use flinttrade_models::{ModelError, PerpetualModel, TrainConfig, TrainedModel, perpetual};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const FEATURES: [&str; 4] = ["trend", "momentum", "noise_a", "noise_b"];
const LABELS: [&str; 3] = ["SELL", "HOLD", "BUY"];

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

/// A repeatable stream of numbers in [0, 1).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        #[allow(clippy::cast_precision_loss)]
        let top = (self.0 >> 11) as f64;
        top / (1_u64 << 53) as f64
    }
}

/// Rows whose label follows `trend` and `momentum`; the two noise columns
/// carry nothing.
fn rows(count: usize, seed: u64) -> (Vec<Vec<f64>>, Vec<usize>) {
    let mut rng = Lcg(seed);
    let mut rows = Vec::with_capacity(count);
    let mut classes = Vec::with_capacity(count);
    for _ in 0..count {
        let row: Vec<f64> = (0..FEATURES.len())
            .map(|_| rng.next() * 2.0 - 1.0)
            .collect();
        let score = row[0] + 0.5 * row[1];
        classes.push(if score > 0.4 {
            2
        } else if score < -0.4 {
            0
        } else {
            1
        });
        rows.push(row);
    }
    (rows, classes)
}

fn trained() -> TrainedModel {
    let (rows, classes) = rows(600, 7);
    perpetual::train(
        "signal_model",
        &names(&FEATURES),
        &names(&LABELS),
        &rows,
        &classes,
        &TrainConfig::default(),
    )
    .expect("model trains")
}

fn manifest_value(model: &TrainedModel) -> Value {
    serde_json::to_value(&model.manifest).expect("manifest serialises")
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn a_trained_model_learns_the_rule() {
    let model = trained();
    let (held_out, classes) = rows(400, 99);
    let scored = model.model().score(&held_out).expect("rows score");
    let right = scored
        .iter()
        .zip(&classes)
        .filter(|(row, class)| row.best == **class)
        .count();
    #[allow(clippy::cast_precision_loss)]
    let accuracy = right as f64 / classes.len() as f64;
    assert!(accuracy > 0.85, "held-out accuracy {accuracy}");
}

#[test]
fn the_manifest_pins_the_model_text() {
    let model = trained();
    let manifest = &model.manifest;
    assert_eq!(manifest.schema, NATIVE_MANIFEST_SCHEMA);
    assert_eq!(manifest.name, "signal_model");
    assert_eq!(manifest.kind, NativeKind::Perpetual);
    assert_eq!(manifest.perpetual_version, PERPETUAL_VERSION);
    assert_eq!(manifest.features, names(&FEATURES));
    assert_eq!(manifest.labels, names(&LABELS));
    assert_eq!(manifest.model_sha256, sha256(model.model_json.as_bytes()));
    assert!((manifest.training.budget - 0.5).abs() < f32::EPSILON);
    assert_eq!(manifest.training.seed, 0);

    // The manifest's written form reads back to the same manifest.
    let text = manifest.to_json().expect("manifest writes");
    assert!(text.ends_with('\n'));
    assert_eq!(
        &NativeManifest::from_json(&text).expect("reads back"),
        manifest
    );
    let keys: Vec<String> = manifest_value(&model)
        .as_object()
        .expect("an object")
        .keys()
        .cloned()
        .collect();
    assert_eq!(
        keys,
        [
            "features",
            "kind",
            "labels",
            "model_sha256",
            "name",
            "perpetual_version",
            "schema",
            "training"
        ]
    );
}

#[test]
fn a_saved_model_scores_as_the_trained_one() {
    let model = trained();
    let text = model.manifest.to_json().expect("manifest writes");
    let loaded = PerpetualModel::load(&text, model.model_json.as_bytes()).expect("model loads");
    let (rows, _) = rows(50, 3);
    let fresh = model.model().score(&rows).expect("rows score");
    let again = loaded.score(&rows).expect("rows score");
    assert_eq!(fresh, again);
    for row in &again {
        assert_eq!(row.probabilities.len(), LABELS.len());
        let total: f64 = row.probabilities.iter().sum();
        assert!((total - 1.0).abs() < 1e-9, "probabilities add to {total}");
        assert!(row.probabilities.iter().all(|p| (0.0..=1.0).contains(p)));
        let top = row
            .probabilities
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        assert!((row.probabilities[row.best] - top).abs() < f64::EPSILON);
    }
}

#[test]
fn the_same_rows_train_the_same_model() {
    let first = trained();
    let second = trained();
    let (rows, _) = rows(80, 11);
    assert_eq!(
        first.model().score(&rows).expect("first scores"),
        second.model().score(&rows).expect("second scores")
    );
    assert_eq!(first.model_json, second.model_json);
    assert_eq!(first.manifest, second.manifest);
}

#[test]
fn changed_bytes_are_refused() {
    let model = trained();
    let text = model.manifest.to_json().expect("manifest writes");
    let mut bytes = model.model_json.clone().into_bytes();
    let last = bytes.len() - 1;
    bytes[last] = b' ';
    let err = PerpetualModel::load(&text, &bytes).expect_err("changed bytes");
    assert!(matches!(err, ModelError::DigestMismatch { .. }), "{err}");
}

#[test]
fn a_manifest_that_is_not_complete_is_refused() {
    let model = trained();
    let base = manifest_value(&model);
    let refused = |change: &dyn Fn(&mut Value)| {
        let mut value = base.clone();
        change(&mut value);
        NativeManifest::from_json(&value.to_string()).expect_err("refused")
    };
    assert!(matches!(
        refused(&|m| m["schema"] = json!(2)),
        ModelError::UnsupportedSchema(2)
    ));
    assert!(matches!(
        refused(&|m| m["kind"] = json!("lightgbm")),
        ModelError::ManifestJson(_)
    ));
    assert!(matches!(
        refused(&|m| m["extra"] = json!(true)),
        ModelError::ManifestJson(_)
    ));
    for digest in ["0".repeat(63), "A".repeat(64), "g".repeat(64)] {
        assert!(matches!(
            refused(&|m| m["model_sha256"] = json!(digest)),
            ModelError::InvalidManifest(_)
        ));
    }
    assert!(matches!(
        refused(&|m| m["labels"] = json!(["BUY"])),
        ModelError::InvalidManifest(_)
    ));
    assert!(matches!(
        refused(&|m| m["features"] = json!([])),
        ModelError::InvalidManifest(_)
    ));
    assert!(matches!(
        refused(&|m| m["features"] = json!(["trend", "trend"])),
        ModelError::InvalidManifest(_)
    ));
    assert!(matches!(
        refused(&|m| m["name"] = json!("")),
        ModelError::InvalidManifest(_)
    ));
    assert!(matches!(
        refused(&|m| m["perpetual_version"] = json!("")),
        ModelError::InvalidManifest(_)
    ));
    for budget in [json!(0.0), json!(-1.0), json!(MAX_BUDGET + 1.0)] {
        assert!(matches!(
            refused(&|m| m["training"]["budget"] = budget.clone()),
            ModelError::InvalidManifest(_)
        ));
    }
}

#[test]
fn a_model_that_does_not_fit_its_manifest_is_refused() {
    let model = trained();
    let bytes = model.model_json.as_bytes();

    // Two labels for a model with three boosters.
    let mut two = manifest_value(&model);
    two["labels"] = json!(["DOWN", "UP"]);
    let err = PerpetualModel::load(&two.to_string(), bytes).expect_err("label count");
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

    // A model that splits on `trend` cannot be read as a one-feature model
    // that has only `noise_b`... unless it never split; it does here.
    let mut one = manifest_value(&model);
    one["features"] = json!(["noise_b"]);
    let err = PerpetualModel::load(&one.to_string(), bytes).expect_err("feature count");
    assert!(
        matches!(err, ModelError::FeatureCount { expected: 1, .. }),
        "{err}"
    );
}

/// Set the first split node's `field` to `value` anywhere in the model.
fn break_first_split(value: &mut Value, field: &str, to: &Value) -> bool {
    match value {
        Value::Object(map) => {
            if map.get("is_leaf") == Some(&Value::Bool(false)) && map.contains_key(field) {
                map.insert(field.to_owned(), to.clone());
                return true;
            }
            map.values_mut()
                .any(|child| break_first_split(child, field, to))
        }
        Value::Array(items) => items
            .iter_mut()
            .any(|child| break_first_split(child, field, to)),
        _ => false,
    }
}

#[test]
fn a_malformed_tree_is_refused_even_with_a_matching_digest() {
    let model = trained();
    for (field, to) in [
        ("split_feature", json!(400)),
        ("left_child", json!(1_000_000)),
        ("right_child", json!(1_000_000)),
    ] {
        let mut text: Value = serde_json::from_str(&model.model_json).expect("model parses");
        assert!(
            break_first_split(&mut text, field, &to),
            "no split node for {field}"
        );
        let bytes = text.to_string().into_bytes();
        let mut manifest = model.manifest.clone();
        manifest.model_sha256 = sha256(&bytes);
        let err = PerpetualModel::from_manifest(manifest, &bytes).expect_err(field);
        assert!(
            matches!(err, ModelError::FeatureCount { .. } | ModelError::Model(_)),
            "{field}: {err}"
        );
    }
}

#[test]
fn text_that_is_not_a_model_is_refused() {
    let model = trained();
    for bytes in [&b"{}"[..], b"not json", &[0xff, 0xfe]] {
        let mut manifest = model.manifest.clone();
        manifest.model_sha256 = sha256(bytes);
        let err = PerpetualModel::from_manifest(manifest, bytes).expect_err("not a model");
        assert!(matches!(err, ModelError::Model(_)), "{err}");
    }
}

#[test]
fn bad_rows_are_refused() {
    let model = trained();
    let scorer = model.model();
    let err = scorer.score(&[vec![0.0; 3]]).expect_err("short row");
    assert!(matches!(
        err,
        ModelError::RowWidth {
            row: 0,
            expected: 4,
            found: 3
        }
    ));
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let err = scorer
            .score(&[vec![0.0; 4], vec![0.0, bad, 0.0, 0.0]])
            .expect_err("not finite");
        assert!(
            matches!(&err, ModelError::NotFinite { row: 1, feature } if feature == "momentum"),
            "{err}"
        );
    }
    assert!(scorer.score::<Vec<f64>>(&[]).expect("no rows").is_empty());
}

#[test]
fn training_refuses_what_it_cannot_learn_from() {
    let (rows, classes) = rows(60, 5);
    let features = names(&FEATURES);
    let labels = names(&LABELS);
    let config = TrainConfig::default();
    let train = |rows: &[Vec<f64>], classes: &[usize], labels: &[String], config: &TrainConfig| {
        perpetual::train("m", &features, labels, rows, classes, config).expect_err("refused")
    };
    assert!(matches!(
        train(&[], &[], &labels, &config),
        ModelError::Train(_)
    ));
    assert!(matches!(
        train(&rows, &classes[1..], &labels, &config),
        ModelError::Train(_)
    ));
    let mut out_of_range = classes.clone();
    out_of_range[4] = 3;
    assert!(matches!(
        train(&rows, &out_of_range, &labels, &config),
        ModelError::Train(_)
    ));
    let mut nan = rows.clone();
    nan[2][3] = f64::NAN;
    assert!(matches!(
        train(&nan, &classes, &labels, &config),
        ModelError::NotFinite { row: 2, .. }
    ));
    assert!(matches!(
        train(&rows, &classes, &names(&["ONLY"]), &config),
        ModelError::InvalidManifest(_)
    ));
    for budget in [0.0, -0.5, f32::NAN, MAX_BUDGET * 2.0] {
        let config = TrainConfig { budget, ..config };
        assert!(matches!(
            train(&rows, &classes, &labels, &config),
            ModelError::InvalidManifest(_)
        ));
    }
    let err =
        perpetual::train("", &features, &labels, &rows, &classes, &config).expect_err("no name");
    assert!(matches!(err, ModelError::InvalidManifest(_)));
}

#[test]
fn named_features_score_in_manifest_order() {
    let model = trained();
    let scorer = model.model();
    let (rows, _) = rows(1, 21);
    let named = FEATURES.iter().copied().zip(rows[0].iter().copied()).rev();
    let by_name = scorer.score_named(named).expect("named row scores");
    assert_eq!(by_name, scorer.score(&rows).expect("row scores")[0]);

    let missing = scorer
        .score_named([("trend", 0.0)])
        .expect_err("missing features");
    assert!(matches!(missing, ModelError::MissingFeature(_)));
    let unknown = scorer
        .score_named([("volume", 0.0)])
        .expect_err("unknown feature");
    assert!(matches!(unknown, ModelError::UnknownFeature(_)));
    let twice = scorer
        .score_named([("trend", 0.0), ("trend", 1.0)])
        .expect_err("repeated feature");
    assert!(matches!(twice, ModelError::RepeatedFeature(_)));
}

#[test]
fn feature_importance_finds_the_signal() {
    let model = trained();
    let shares = model.model().feature_importance();
    assert_eq!(shares.len(), FEATURES.len());
    let total: f64 = shares.iter().sum();
    assert!((total - 1.0).abs() < 1e-9, "shares add to {total}");
    assert!(shares[0] > shares[2] && shares[0] > shares[3], "{shares:?}");
    assert!(shares[1] > shares[2] && shares[1] > shares[3], "{shares:?}");
}

#[test]
fn two_labels_train_a_binary_model() {
    let (rows, classes) = rows(300, 13);
    let binary: Vec<usize> = classes
        .iter()
        .map(|class| usize::from(*class == 2))
        .collect();
    let model = perpetual::train(
        "up_or_not",
        &names(&FEATURES),
        &names(&["NOT_UP", "UP"]),
        &rows,
        &binary,
        &TrainConfig {
            budget: 1.0,
            seed: 4,
            ..TrainConfig::default()
        },
    )
    .expect("binary model trains");
    assert_eq!(model.manifest.training.seed, 4);
    let scored = model.model().score(&rows).expect("rows score");
    let right = scored
        .iter()
        .zip(&binary)
        .filter(|(row, class)| row.best == **class)
        .count();
    assert!(right * 10 > rows.len() * 9, "{right} of {}", rows.len());
}
