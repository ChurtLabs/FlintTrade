//! The signal model trained on a dataset's rows with Perpetual: only the
//! training rows are fitted, and the written files load back under the
//! manifest's digest.

use std::fs;

use flinttrade_datasets::{
    CLASSES, Candle, DatasetError, Source, Spec, SplitDates, rows, train, write_model,
};
use flinttrade_models::features::{FEATURE_NAMES, LabelRule};
use flinttrade_models::{ModelError, PerpetualModel, TrainConfig};
use sha2::{Digest, Sha256};
use time::macros::{date, time};
use time::{Duration, PrimitiveDateTime};

/// Fifteen weekdays of 15-minute bars from 10:00 IST: a seeded walk with a
/// slow swing, so every class shows up in every split.
fn candles() -> Vec<Candle> {
    let mut state: u64 = 0x0dd_5eed;
    let mut next = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        #[allow(clippy::cast_precision_loss)]
        let unit = (state >> 11) as f64 / (1u64 << 53) as f64;
        unit - 0.5
    };
    let mut price = 48_000.0_f64;
    let mut out = Vec::new();
    let mut day = date!(2026 - 03 - 02);
    let mut n = 0.0_f64;
    for _ in 0..15 {
        while matches!(
            day.weekday(),
            time::Weekday::Saturday | time::Weekday::Sunday
        ) {
            day = day.next_day().expect("day");
        }
        for slot in 0..20 {
            let at = PrimitiveDateTime::new(day, time!(10:00)) + Duration::minutes(15 * slot);
            let open = price;
            let swing = (n / 9.0).sin() * 0.004;
            let close = (price * (1.0 + swing + next() * 0.004) * 100.0).round() / 100.0;
            #[allow(clippy::cast_possible_truncation)]
            let volume = 40_000 + ((next() + 0.5) * 20_000.0) as i64;
            out.push(Candle {
                at,
                open,
                high: ((open.max(close) + (next() + 0.5) * 8.0) * 100.0).round() / 100.0,
                low: ((open.min(close) - (next() + 0.5) * 8.0) * 100.0).round() / 100.0,
                close,
                volume,
            });
            price = close;
            n += 1.0;
        }
        day = day.next_day().expect("day");
    }
    out
}

fn spec() -> Spec {
    Spec {
        source: Source {
            table: "ohlcv_15m".into(),
            symbol: "NIFTY".into(),
            exchange: "NSE_INDEX".into(),
        },
        labels: LabelRule {
            lookahead: 4,
            threshold_pct: 0.1,
            buy_threshold_pct: None,
            sell_threshold_pct: None,
        },
        splits: SplitDates {
            validation_from: date!(2026 - 03 - 13),
            test_from: date!(2026 - 03 - 18),
        },
    }
}

#[test]
fn a_dataset_trains_a_model_that_loads_back_under_its_digest() {
    let rows = rows(&candles(), &spec()).expect("rows");
    let trained = train(&rows, "signal_model", &TrainConfig::default()).expect("trains");
    let manifest = &trained.model.manifest;
    assert_eq!(manifest.features, FEATURE_NAMES);
    assert_eq!(manifest.labels, CLASSES);
    for accuracy in [
        trained.train_accuracy,
        trained.validation_accuracy,
        trained.test_accuracy,
    ] {
        assert!((0.0..=1.0).contains(&accuracy), "{accuracy}");
    }
    // A boosted model fits its own training rows better than chance.
    assert!(trained.train_accuracy > 0.4, "{}", trained.train_accuracy);

    let dir = tempfile::tempdir().expect("tempdir");
    let (model_path, manifest_path) =
        write_model(&trained.model, dir.path(), "signal_model").expect("writes");
    assert_eq!(model_path, dir.path().join("signal_model.perpetual.json"));
    assert_eq!(manifest_path, dir.path().join("signal_model.manifest.json"));
    let bytes = fs::read(&model_path).expect("model file");
    let digest: String = Sha256::digest(&bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(digest, manifest.model_sha256);
    let text = fs::read_to_string(&manifest_path).expect("manifest file");
    let loaded = PerpetualModel::load(&text, &bytes).expect("loads");
    let values: Vec<[f64; 18]> = rows.test.iter().map(|row| row.features).collect();
    assert_eq!(
        loaded.score(&values).expect("scores"),
        trained.model.model().score(&values).expect("scores")
    );
    // No temporary file is left behind.
    let names: Vec<String> = fs::read_dir(dir.path())
        .expect("folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(names.len(), 2, "{names:?}");

    // A changed model file no longer loads under the manifest.
    fs::write(&model_path, b"{}").expect("overwrite");
    let changed = fs::read(&model_path).expect("model file");
    assert!(matches!(
        PerpetualModel::load(&text, &changed),
        Err(ModelError::DigestMismatch { .. })
    ));
}

#[test]
fn training_ignores_validation_and_test_rows() {
    let rows = rows(&candles(), &spec()).expect("rows");
    let mut changed = rows.clone();
    for row in changed.validation.iter_mut().chain(changed.test.iter_mut()) {
        row.features = [0.0; 18];
    }
    let config = TrainConfig::default();
    let first = train(&rows, "signal_model", &config).expect("trains");
    let second = train(&changed, "signal_model", &config).expect("trains");
    assert_eq!(first.model.model_json, second.model.model_json);
    assert_eq!(first.train_accuracy, second.train_accuracy);
}

#[test]
fn a_model_name_that_leaves_the_folder_is_refused() {
    let rows = rows(&candles(), &spec()).expect("rows");
    let trained = train(&rows, "signal_model", &TrainConfig::default()).expect("trains");
    let dir = tempfile::tempdir().expect("tempdir");
    for stem in ["", ".", "..", "../up", "a/b", ".hidden", "a\0b"] {
        assert!(
            matches!(
                write_model(&trained.model, dir.path(), stem),
                Err(DatasetError::ModelName(_))
            ),
            "{stem:?}"
        );
    }
    assert_eq!(fs::read_dir(dir.path()).expect("folder").count(), 0);
}
