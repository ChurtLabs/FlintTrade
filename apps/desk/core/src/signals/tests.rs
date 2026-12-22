use super::testing::{MANIFEST, MODEL};
use super::*;
use flinttrade_core::ist::IstDateTime;
use time::{Date, Duration, Month, Time};
const FOREST_MANIFEST: &str =
    include_str!("../../../../../crates/models/tests/vectors/regime_forest.manifest.json");
const FOREST_ONNX: &[u8] =
    include_bytes!("../../../../../crates/models/tests/vectors/regime_forest.onnx");

/// `n` one-minute candles from 10:00 IST on 14 Dec 2026, a slow wave with
/// a drift and a volume that varies, so the features move.
fn candles(n: usize) -> Vec<Candle> {
    let day = Date::from_calendar_date(2026, Month::December, 14).expect("day");
    let start = IstDateTime::new(day, Time::from_hms(10, 0, 0).expect("time"));
    (0..n)
        .map(|i| {
            #[allow(clippy::cast_precision_loss)]
            let x = i as f64;
            let mid = 26_000.0 + 40.0 * (x / 7.0).sin() + 0.8 * x;
            let open = mid - 3.0 * (x / 3.0).cos();
            let close = mid + 3.0 * (x / 5.0).sin();
            Candle {
                time: IstDateTime::from_offset(
                    start.as_offset() + Duration::minutes(i64::try_from(i).expect("minutes")),
                ),
                open,
                high: open.max(close) + 4.0,
                low: open.min(close) - 4.0,
                close,
                volume: 1_000 + (i as u64 % 7) * 150,
            }
        })
        .collect()
}

use super::testing::model;

#[test]
fn the_signal_model_loads_with_its_digest_and_name() {
    let m = model();
    assert_eq!(m.name(), "signal_perpetual");
    assert_eq!(
        m.sha256(),
        hex(&Sha256::digest(MODEL)),
        "the manifest pins the model text"
    );
    assert_eq!(m.identity(), hex(&Sha256::digest(MANIFEST.as_bytes())));
    assert_eq!(Signal::of_label("BUY"), Some(Signal::Long));
    assert_eq!(Signal::of_label("SELL"), Some(Signal::Short));
    assert_eq!(Signal::of_label("HOLD"), Some(Signal::Flat));
    assert_eq!(Signal::of_label("buy"), None);
}

#[test]
fn each_bar_gets_the_models_own_call_after_the_warm_up() {
    let m = model();
    let bars = candles(90);
    let calls = m.score(&bars).expect("scored");
    assert_eq!(calls.len(), bars.len());
    assert!(calls[..WARM_UP].iter().all(Option::is_none));
    assert!(calls[WARM_UP..].iter().all(Option::is_some));
    // The same rows scored straight with the scorer give the same calls.
    let rows = features::engineer_features(
        &bars.iter().map(bar).collect::<Vec<_>>(),
        MarketData::default(),
    )
    .expect("features");
    let direct = PerpetualModel::load(MANIFEST, MODEL)
        .expect("model")
        .score(&rows.iter().map(|r| r.to_vec()).collect::<Vec<_>>())
        .expect("scored");
    let labels = ["SELL", "HOLD", "BUY"];
    for (call, prediction) in calls[WARM_UP..].iter().zip(&direct) {
        assert_eq!(*call, Signal::of_label(labels[prediction.best]));
    }
    // The wave gives the model something to call either way.
    assert!(calls.contains(&Some(Signal::Long)), "{calls:?}");
    assert!(calls.contains(&Some(Signal::Short)), "{calls:?}");
    // Too few candles: no calls at all.
    assert!(
        m.score(&bars[..MIN_BARS - 1])
            .expect("scored")
            .iter()
            .all(Option::is_none)
    );
}

#[test]
fn a_model_that_is_not_the_signal_model_or_does_not_match_is_refused() {
    let forest = SignalModel::load(FOREST_MANIFEST, FOREST_ONNX).expect_err("not a signal model");
    assert!(matches!(forest, Refusal::NotSignalModel(_)), "{forest}");
    let mut changed = MODEL.to_vec();
    let last = changed.len() - 1;
    changed[last] = if changed[last] == b' ' { b'\n' } else { b' ' };
    let tampered = SignalModel::load(MANIFEST, &changed).expect_err("changed bytes");
    assert!(
        matches!(tampered, Refusal::Model(ModelError::DigestMismatch { .. })),
        "{tampered}"
    );
    // Labels other than SELL, HOLD and BUY.
    let relabelled = MANIFEST.replace("\"HOLD\"", "\"WAIT\"");
    let refused = SignalModel::load(&relabelled, MODEL).expect_err("relabelled");
    assert!(matches!(refused, Refusal::NotSignalModel(_)), "{refused}");
    // A feature the signal model does not read.
    let renamed = MANIFEST.replace("\"rsi_14\"", "\"rsi_15\"");
    let refused = SignalModel::load(&renamed, MODEL).expect_err("renamed feature");
    assert!(matches!(refused, Refusal::NotSignalModel(_)), "{refused}");
    // Model text that is not the Perpetual model its manifest pins.
    let refused = SignalModel::load(MANIFEST, FOREST_ONNX).expect_err("ONNX bytes");
    assert!(
        matches!(refused, Refusal::Model(ModelError::DigestMismatch { .. })),
        "{refused}"
    );
}

/// The manifest of a signal model saved before Perpetual replaced
/// LightGBM, as the engine wrote it beside its ONNX copy.
const LIGHTGBM_MANIFEST: &str = r#"{
  "schema": 1,
  "name": "signal_model",
  "kind": "lightgbm",
  "onnx_sha256": "572c815fdc1fd47554da13118d663628ff8e24eb51ce2a9bba86b0e55893699f",
  "input": {"name": "features", "dtype": "float32", "features": ["return_1"]},
  "output": {"probabilities": "probabilities", "labels": ["SELL", "HOLD", "BUY"]}
}"#;

#[test]
fn a_lightgbm_model_saved_as_onnx_asks_to_be_trained_again() {
    let refused = SignalModel::load(LIGHTGBM_MANIFEST, b"onnx bytes").expect_err("outdated");
    assert!(
        matches!(&refused, Refusal::Outdated { kind } if kind == "lightgbm"),
        "{refused}"
    );
    assert!(
        refused.to_string().contains("train the signal model again"),
        "{refused}"
    );

    // As the engine left it in a workspace: the old ONNX copy and manifest,
    // and no Perpetual copy. Refused for what it is, not as a missing file.
    let dir = workspace("outdated");
    let files = ModelFiles::in_workspace(&dir);
    std::fs::write(dir.join(MODEL_FOLDER).join("signal_model.onnx"), b"onnx").expect("onnx");
    std::fs::write(&files.manifest, LIGHTGBM_MANIFEST).expect("manifest");
    assert!(matches!(
        read_adopted(&files),
        Adopted::Refused(r) if matches!(*r, Refusal::Outdated { .. })
    ));
    // Training again writes the Perpetual copy and its manifest over it.
    std::fs::write(&files.model, MODEL).expect("model");
    std::fs::write(&files.manifest, MANIFEST).expect("manifest");
    assert!(read_adopted(&files).model().is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

fn workspace(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "flinttrade-desk-signals-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(MODEL_FOLDER)).expect("models folder");
    dir
}

#[test]
fn the_adopted_model_is_read_from_the_workspaces_models_folder() {
    let dir = workspace("read");
    let files = ModelFiles::in_workspace(&dir);
    assert_eq!(
        files.model,
        dir.join("models").join("signal_model.perpetual.json")
    );
    assert_eq!(
        files.manifest,
        dir.join("models").join("signal_model.manifest.json")
    );
    assert!(matches!(read_adopted(&files), Adopted::Missing));
    assert_eq!(manifest_digest(&files), None);

    // A manifest with no model copy beside it is refused, not missing.
    std::fs::write(&files.manifest, MANIFEST).expect("manifest");
    assert!(matches!(
        read_adopted(&files),
        Adopted::Refused(r) if matches!(*r, Refusal::Unreadable { .. })
    ));
    std::fs::write(&files.model, MODEL).expect("model");
    let adopted = read_adopted(&files);
    let m = adopted.model().expect("ready");
    assert_eq!(m.identity(), manifest_digest(&files).expect("digest"));
    assert_eq!(m.identity(), model().identity());
    assert_ne!(m.identity(), m.sha256());

    // A manifest that is not JSON.
    std::fs::write(&files.manifest, "not json").expect("manifest");
    assert!(matches!(
        read_adopted(&files),
        Adopted::Refused(r) if matches!(*r, Refusal::Model(_))
    ));

    // A manifest larger than the desk reads.
    let big = " ".repeat(usize::try_from(MAX_MANIFEST_BYTES).expect("size") + 1);
    std::fs::write(&files.manifest, big).expect("manifest");
    assert!(matches!(
        read_adopted(&files),
        Adopted::Refused(r) if matches!(*r, Refusal::TooLarge { .. })
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_charts_calls_are_kept_until_a_candle_closes_or_the_model_changes() {
    let m = model();
    let all = candles(60);
    let mut kept = BarSignals::default();
    assert!(!kept.warming_up());
    assert!(kept.update(Some(&m), &all[..40], 100));
    assert!(!kept.update(Some(&m), &all[..40], 100), "nothing changed");
    assert!(kept.at(100 + WARM_UP as u64 - 1).is_none());
    assert!(kept.at(100 + WARM_UP as u64).is_some());
    assert!(kept.at(99).is_none() && kept.at(140).is_none());
    assert_eq!(kept.latest(), kept.at(139));
    assert_eq!(kept.iter().count(), 40 - WARM_UP);
    assert!(kept.iter().all(|(i, c)| kept.at(i) == Some(c)));
    // A candle closes.
    assert!(kept.update(Some(&m), &all[..41], 100));
    assert_eq!(kept.iter().count(), 41 - WARM_UP);
    // Too few candles to warm up on.
    assert!(kept.update(Some(&m), &all[..10], 100));
    assert!(kept.warming_up());
    // No model: no calls.
    assert!(kept.update(None, &all[..41], 100));
    assert!(kept.latest().is_none() && !kept.warming_up());
}

mod journey;
