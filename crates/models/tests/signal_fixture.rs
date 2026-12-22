//! The test signal model in `tests/vectors`: a small Perpetual model on the
//! signal model's own 18 features and labels, trained on made-up one-minute
//! candles. The desk's tests score charts with it, as they would score with
//! an adopted signal model; nothing in the app loads it.
//!
//! The files are made by [`record_the_signal_test_model`], which is ignored
//! and writes them only when asked:
//!
//! ```text
//! cargo test -p flinttrade-models --test signal_fixture -- --ignored record
//! ```
//!
//! Training runs on one thread with a fixed seed, so the same candles give
//! the same model text.

use std::path::{Path, PathBuf};

use flinttrade_models::features::{self, Bar, FEATURE_NAMES, LabelRule, MarketData, WARM_UP};
use flinttrade_models::perpetual::{MANIFEST_SUFFIX, MODEL_SUFFIX};
use flinttrade_models::{PerpetualModel, TrainConfig, TrainedModel, perpetual};

/// The test model's name and file stem in `tests/vectors`.
const NAME: &str = "signal_perpetual";

const LABELS: [&str; 3] = ["SELL", "HOLD", "BUY"];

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

/// `count` one-minute candles near 26,000: two slow waves, a drift and some
/// noise, so the five-bar return swings either way of the label thresholds.
fn candles(count: usize) -> Vec<Bar> {
    let mut rng = Lcg(3);
    let mut close = 26_000.0;
    (0..count)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let x = i as f64;
            let open = close;
            close = 26_000.0
                + 40.0 * (x / 7.0).sin()
                + 25.0 * (x / 23.0).sin()
                + 0.2 * x
                + 6.0 * (rng.next() - 0.5);
            Bar {
                open,
                high: open.max(close) + 2.0 + 3.0 * rng.next(),
                low: open.min(close) - 2.0 - 3.0 * rng.next(),
                close,
                volume: 1_000.0 + (1_500.0 * rng.next()).floor(),
            }
        })
        .collect()
}

/// The label rule for one-minute bars: five bars ahead, 0.05 % either way.
const RULE: LabelRule = LabelRule {
    lookahead: 5,
    threshold_pct: 0.05,
    buy_threshold_pct: None,
    sell_threshold_pct: None,
};

/// The training rows and their classes, built by the trainer's own rules.
fn rows() -> (Vec<Vec<f64>>, Vec<usize>) {
    let bars = candles(1_200);
    let rows = features::engineer_features(&bars, MarketData::default()).expect("features");
    let closes: Vec<f64> = bars.iter().map(|bar| bar.close).collect();
    let labels = features::generate_labels(&closes, RULE).expect("labels");
    let classes: Vec<usize> = labels.iter().map(|l| usize::from(l.class())).collect();
    let rows = rows[..classes.len()].iter().map(|r| r.to_vec()).collect();
    (rows, classes)
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

fn train() -> TrainedModel {
    let (rows, classes) = rows();
    perpetual::train(
        NAME,
        &names(&FEATURE_NAMES),
        &names(&LABELS),
        &rows,
        &classes,
        &TrainConfig {
            budget: 0.5,
            seed: 7,
            threads: Some(1),
            // Few rounds keep the file small; it only has to call.
            iteration_limit: Some(10),
            timeout_seconds: None,
        },
    )
    .expect("the test signal model trains")
}

fn vectors() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/vectors")
}

fn committed() -> (String, Vec<u8>) {
    let manifest = std::fs::read_to_string(vectors().join(format!("{NAME}{MANIFEST_SUFFIX}")))
        .expect("the test model's manifest");
    let model = std::fs::read(vectors().join(format!("{NAME}{MODEL_SUFFIX}")))
        .expect("the test model's file");
    (manifest, model)
}

#[test]
#[ignore = "writes tests/vectors; run by hand to record the test signal model"]
fn record_the_signal_test_model() {
    let trained = train();
    std::fs::write(
        vectors().join(format!("{NAME}{MODEL_SUFFIX}")),
        &trained.model_json,
    )
    .expect("model written");
    std::fs::write(
        vectors().join(format!("{NAME}{MANIFEST_SUFFIX}")),
        trained.manifest.to_json().expect("manifest"),
    )
    .expect("manifest written");
}

#[test]
fn the_test_signal_model_is_a_trained_signal_model() {
    let (manifest, model) = committed();
    assert!(model.len() < 64 * 1024, "{} bytes", model.len());
    let loaded = PerpetualModel::load(&manifest, &model).expect("the test model loads");
    assert_eq!(loaded.manifest().name, NAME);
    assert_eq!(loaded.features(), names(&FEATURE_NAMES));
    assert_eq!(loaded.labels(), names(&LABELS));

    // It learned the rows it was trained on, and calls every class.
    let (rows, classes) = rows();
    let scored = loaded.score(&rows).expect("rows score");
    let right = scored
        .iter()
        .zip(&classes)
        .filter(|(row, class)| row.best == **class)
        .count();
    assert!(right * 10 > rows.len() * 6, "{right} of {}", rows.len());
    for class in 0..LABELS.len() {
        assert!(scored.iter().any(|row| row.best == class), "class {class}");
    }
    assert_eq!(WARM_UP, 20, "the rows start where the trainer's do");
}

/// The committed files are the recipe's own, on the platform that recorded
/// them: other platforms' maths libraries may round a last bit apart.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn the_test_signal_model_is_what_the_recipe_trains() {
    let (manifest, model) = committed();
    let trained = train();
    assert_eq!(trained.model_json.as_bytes(), &model[..]);
    assert_eq!(trained.manifest.to_json().expect("manifest"), manifest);
}
