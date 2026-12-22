//! The adopted signal model's call on each bar: long, short or flat.
//!
//! The engine keeps the signal model it trades with in the workspace's
//! models folder, as `signal_model.joblib`, and writes the model's own
//! Perpetual text and a FlintTrade model manifest beside it
//! (`signal_model.perpetual.json`, `signal_model.manifest.json`) whenever it
//! saves one: when a model is adopted, and when a retraining is accepted and
//! replaces the old one. That Perpetual copy is the adopted model here. The
//! desk reads the two files ([`read_adopted`]), checks them with
//! [`flinttrade_models::PerpetualModel`] (the text must hash to the
//! manifest's digest and its boosters must fit the manifest's features and
//! labels) and scores the chart's closed candles with it, on this computer
//! and without Python ([`SignalModel::score`]).
//!
//! A signal model saved before Perpetual replaced LightGBM left an ONNX
//! copy and an ONNX manifest. The desk no longer reads those: it refuses
//! them as [`Refusal::Outdated`], which asks for the signal model to be
//! trained again.
//!
//! The features are the signal model's own 18 ([`features::FEATURE_NAMES`]),
//! built from the candles by the trainer's rules as ported to
//! [`features::engineer_features`], so a bar is scored on the same row the
//! trainer would build. The put-call ratio, max-pain distance and IV
//! percentile are zero, as in the datasets the model is trained on, until
//! the option-chain history feeds them. Features and probabilities are
//! floating point: model inputs and scores, never money.
//!
//! A call is the model's most likely class at the bar's close: `BUY` reads
//! as [`Signal::Long`], `SELL` as [`Signal::Short`] and `HOLD` as
//! [`Signal::Flat`]. A call is a reading, never an order: nothing here
//! reaches the order gate.

use std::fmt;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use flinttrade_models::features::{
    self, Bar, FEATURE_NAMES, FeatureError, MIN_BARS, MarketData, WARM_UP,
};
use flinttrade_models::perpetual::{MANIFEST_SUFFIX, MODEL_SUFFIX, NativeManifest};
use flinttrade_models::{ModelError, PerpetualModel};
use sha2::{Digest as _, Sha256};

use crate::candles::Candle;

/// The folder in the workspace that holds the engine's saved models.
pub const MODEL_FOLDER: &str = "models";

/// The signal model's file stem in [`MODEL_FOLDER`].
pub const MODEL_STEM: &str = "signal_model";

/// The largest manifest read, as the engine's own model-file check takes.
pub const MAX_MANIFEST_BYTES: u64 = 1 << 20;

/// The largest Perpetual model text read.
pub const MAX_MODEL_BYTES: u64 = 64 << 20;

/// The model's call on one bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Signal {
    /// `BUY`: the model expects the price to rise.
    Long,
    /// `SELL`: the model expects it to fall.
    Short,
    /// `HOLD`: neither.
    Flat,
}

impl Signal {
    /// The call for a signal model's class label, if it is one.
    #[must_use]
    pub fn of_label(label: &str) -> Option<Self> {
        match label {
            "BUY" => Some(Self::Long),
            "SELL" => Some(Self::Short),
            "HOLD" => Some(Self::Flat),
            _ => None,
        }
    }
}

/// Why the adopted model's files could not be used.
#[derive(Debug)]
pub enum Refusal {
    /// A file could not be read.
    Unreadable {
        /// Which file.
        file: PathBuf,
        /// What the system said.
        error: std::io::Error,
    },
    /// A file is larger than the desk reads.
    TooLarge {
        /// Which file.
        file: PathBuf,
    },
    /// The manifest or the model failed its checks.
    Model(ModelError),
    /// A signal model saved before Perpetual replaced LightGBM: an ONNX
    /// manifest, of the kind named. The desk no longer reads it; the
    /// signal model has to be trained again.
    Outdated {
        /// The manifest's model kind, such as `lightgbm`.
        kind: String,
    },
    /// A checked model that is not a signal model: a feature it reads is
    /// not one of the signal model's, or its labels are not exactly
    /// `SELL`, `HOLD` and `BUY`.
    NotSignalModel(String),
    /// The candles could not be made into features.
    Features(FeatureError),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable { file, error } => {
                write!(f, "{} could not be read: {error}", file.display())
            }
            Self::TooLarge { file } => {
                write!(f, "{} is larger than the desk reads", file.display())
            }
            Self::Model(error) => write!(f, "{error}"),
            Self::Outdated { kind } => write!(
                f,
                "the adopted signal model is an ONNX copy of a {kind} model, which the desk no \
                 longer reads; train the signal model again"
            ),
            Self::NotSignalModel(why) => write!(f, "not a signal model: {why}"),
            Self::Features(error) => write!(f, "{error}"),
        }
    }
}

impl From<ModelError> for Refusal {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<FeatureError> for Refusal {
    fn from(error: FeatureError) -> Self {
        Self::Features(error)
    }
}

/// A signal model, checked and ready to score candles.
#[derive(Clone, Debug)]
pub struct SignalModel {
    model: PerpetualModel,
    /// For each feature the model reads, its place in [`FEATURE_NAMES`].
    columns: Vec<usize>,
    /// The call for each of the model's labels, in label order.
    calls: Vec<Signal>,
    /// The SHA-256 of the manifest's text, which pins the model text too.
    identity: String,
}

impl SignalModel {
    /// Load a signal model from its manifest's JSON text and its
    /// Perpetual model text.
    ///
    /// # Errors
    ///
    /// When the manifest is an ONNX manifest ([`Refusal::Outdated`] for a
    /// LightGBM one), the model fails [`PerpetualModel::load`]'s checks,
    /// reads a feature that is not one of the signal model's, or does not
    /// label its classes exactly `SELL`, `HOLD` and `BUY`.
    pub fn load(manifest_json: &str, model: &[u8]) -> Result<Self, Refusal> {
        let manifest = NativeManifest::from_json(manifest_json)
            .map_err(|error| onnx_manifest(manifest_json).unwrap_or(Refusal::Model(error)))?;
        // The cheap checks first, before the boosters are read.
        let columns = manifest
            .features
            .iter()
            .map(|name| {
                FEATURE_NAMES
                    .iter()
                    .position(|known| known == name)
                    .ok_or_else(|| Refusal::NotSignalModel(format!("it reads {name:?}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let calls = manifest
            .labels
            .iter()
            .map(|label| {
                Signal::of_label(label)
                    .ok_or_else(|| Refusal::NotSignalModel(format!("it labels a class {label:?}")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if calls.len() != 3 {
            return Err(Refusal::NotSignalModel(format!(
                "it has {} classes, not SELL, HOLD and BUY",
                calls.len()
            )));
        }
        let model = PerpetualModel::from_manifest(manifest, model)?;
        Ok(Self {
            model,
            columns,
            calls,
            identity: hex(&Sha256::digest(manifest_json.as_bytes())),
        })
    }

    /// The model's name, from its manifest.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.model.manifest().name
    }

    /// The SHA-256 of the model text it was loaded from, which its
    /// manifest pins.
    #[must_use]
    pub fn sha256(&self) -> &str {
        &self.model.manifest().model_sha256
    }

    /// What tells this model from any other: the SHA-256 of its
    /// manifest's text, as [`manifest_digest`] reads it from the files.
    /// The manifest pins the model text, so a new model or a new manifest
    /// for the same bytes is a new identity.
    #[must_use]
    pub fn identity(&self) -> &str {
        &self.identity
    }

    /// The call on each of `candles`, oldest first: `None` for the bars
    /// the indicators warm up on, and for all of them while there are
    /// fewer than [`MIN_BARS`].
    ///
    /// # Errors
    ///
    /// When a close is zero, or the model fails to run.
    pub fn score(&self, candles: &[Candle]) -> Result<Vec<Option<Signal>>, Refusal> {
        let mut calls = vec![None; candles.len()];
        if candles.len() < MIN_BARS {
            return Ok(calls);
        }
        let bars: Vec<Bar> = candles.iter().map(bar).collect();
        let rows = features::engineer_features(&bars, MarketData::default())?;
        let inputs: Vec<Vec<f64>> = rows
            .iter()
            .map(|row| self.columns.iter().map(|&ix| row[ix]).collect())
            .collect();
        let scored = self.model.score(&inputs)?;
        for (slot, prediction) in calls[WARM_UP..].iter_mut().zip(scored) {
            *slot = self.calls.get(prediction.best).copied();
        }
        Ok(calls)
    }
}

/// The refusal for a manifest that is not a Perpetual manifest but an
/// ONNX one (it pins `onnx_sha256`): [`Refusal::Outdated`] for a LightGBM
/// signal model saved before Perpetual replaced it, and
/// [`Refusal::NotSignalModel`] for any other ONNX model. `None` for text
/// that is not an ONNX manifest either, whose own error stands.
fn onnx_manifest(manifest_json: &str) -> Option<Refusal> {
    let value: serde_json::Value = serde_json::from_str(manifest_json).ok()?;
    let object = value.as_object()?;
    object.get("onnx_sha256")?;
    let kind = object
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("unknown")
        .to_owned();
    Some(if kind == "lightgbm" {
        Refusal::Outdated { kind }
    } else {
        Refusal::NotSignalModel(format!("it is an ONNX {kind:?} model"))
    })
}

/// A candle as the trainer reads it: prices and volume as floats.
#[allow(clippy::cast_precision_loss)]
fn bar(candle: &Candle) -> Bar {
    Bar {
        open: candle.open,
        high: candle.high,
        low: candle.low,
        close: candle.close,
        volume: candle.volume as f64,
    }
}

/// Where the adopted signal model's two files are in `workspace`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelFiles {
    /// The Perpetual model text.
    pub model: PathBuf,
    /// Its manifest.
    pub manifest: PathBuf,
}

impl ModelFiles {
    /// The files in `workspace`'s models folder.
    #[must_use]
    pub fn in_workspace(workspace: &Path) -> Self {
        let folder = workspace.join(MODEL_FOLDER);
        Self {
            model: folder.join(format!("{MODEL_STEM}{MODEL_SUFFIX}")),
            manifest: folder.join(format!("{MODEL_STEM}{MANIFEST_SUFFIX}")),
        }
    }
}

/// What the workspace holds as its adopted signal model.
#[derive(Clone, Debug)]
pub enum Adopted {
    /// No manifest: no model was adopted, or it has no model copy yet.
    Missing,
    /// A model the desk scores with.
    Ready(Arc<SignalModel>),
    /// Files that are there but cannot be used, and why.
    Refused(Arc<Refusal>),
}

impl Adopted {
    /// The model, when there is one to score with.
    #[must_use]
    pub fn model(&self) -> Option<&Arc<SignalModel>> {
        match self {
            Self::Ready(model) => Some(model),
            Self::Missing | Self::Refused(_) => None,
        }
    }
}

/// Reads `path` whole, refusing a file larger than `limit` bytes. `None`
/// when there is no file.
fn read_limited(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, Refusal> {
    let unreadable = |error| Refusal::Unreadable {
        file: path.to_path_buf(),
        error,
    };
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(error)),
    };
    let mut bytes = Vec::new();
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(unreadable)?;
    if bytes.len() as u64 > limit {
        return Err(Refusal::TooLarge {
            file: path.to_path_buf(),
        });
    }
    Ok(Some(bytes))
}

/// The SHA-256 of the manifest in `files`, read cheaply to see whether
/// the adopted model changed: a loaded model's [`SignalModel::identity`]
/// when the manifest is the one it was loaded from. `None` when there is
/// no manifest or it cannot be read.
#[must_use]
pub fn manifest_digest(files: &ModelFiles) -> Option<String> {
    let bytes = read_limited(&files.manifest, MAX_MANIFEST_BYTES).ok()??;
    Some(hex(&Sha256::digest(&bytes)))
}

/// `bytes` as lower-case hex digits.
fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// Reads and checks the adopted signal model in `files`.
#[must_use]
pub fn read_adopted(files: &ModelFiles) -> Adopted {
    match read_files(files) {
        Ok(None) => Adopted::Missing,
        Ok(Some(model)) => Adopted::Ready(Arc::new(model)),
        Err(refusal) => Adopted::Refused(Arc::new(refusal)),
    }
}

fn read_files(files: &ModelFiles) -> Result<Option<SignalModel>, Refusal> {
    let Some(manifest) = read_limited(&files.manifest, MAX_MANIFEST_BYTES)? else {
        return Ok(None);
    };
    let manifest = String::from_utf8(manifest)
        .map_err(|_| Refusal::Model(ModelError::InvalidManifest("it is not UTF-8".into())))?;
    // An ONNX manifest is refused for what it is, whatever is beside it.
    if let Some(refusal) = onnx_manifest(&manifest) {
        return Err(refusal);
    }
    let model =
        read_limited(&files.model, MAX_MODEL_BYTES)?.ok_or_else(|| Refusal::Unreadable {
            file: files.model.clone(),
            error: std::io::ErrorKind::NotFound.into(),
        })?;
    SignalModel::load(&manifest, &model).map(Some)
}

/// One chart's calls, kept until a candle closes or the model changes, so a
/// tick never scores again.
#[derive(Clone, Debug, Default)]
pub struct BarSignals {
    /// What the calls were worked out for: the model's identity, the first
    /// closed candle's open, the last's, and how many there were.
    key: Option<(String, i64, i64, usize)>,
    /// The index of the first candle, as the series counts it.
    first_index: u64,
    calls: Vec<Option<Signal>>,
}

impl BarSignals {
    /// Scores `closed` (the closed candles, oldest first, the first at
    /// index `first_index`) with `model` when they or the model changed
    /// since the last call, or forgets every call with no model. Returns
    /// whether the calls changed. A model that fails on these candles
    /// gives no calls.
    pub fn update(
        &mut self,
        model: Option<&SignalModel>,
        closed: &[Candle],
        first_index: u64,
    ) -> bool {
        let key = model.map(|m| {
            (
                m.identity().to_owned(),
                closed.first().map_or(0, Candle::seconds),
                closed.last().map_or(0, Candle::seconds),
                closed.len(),
            )
        });
        if key == self.key && first_index == self.first_index {
            return false;
        }
        self.calls = match model {
            Some(model) => model.score(closed).unwrap_or_else(|error| {
                log::warn!("the signal model could not score the chart: {error}");
                Vec::new()
            }),
            None => Vec::new(),
        };
        self.key = key;
        self.first_index = first_index;
        true
    }

    /// The call on the candle at series index `index`, if it is closed and
    /// scored.
    #[must_use]
    pub fn at(&self, index: u64) -> Option<Signal> {
        let k = usize::try_from(index.checked_sub(self.first_index)?).ok()?;
        self.calls.get(k).copied().flatten()
    }

    /// The call on the newest closed candle, if it is scored.
    #[must_use]
    pub fn latest(&self) -> Option<Signal> {
        self.calls.last().copied().flatten()
    }

    /// Whether there are closed candles but none is scored yet: too few
    /// to warm up on.
    #[must_use]
    pub fn warming_up(&self) -> bool {
        self.key.is_some() && self.latest().is_none()
    }

    /// Every call, oldest first, with its series index.
    pub fn iter(&self) -> impl Iterator<Item = (u64, Signal)> + '_ {
        self.calls
            .iter()
            .enumerate()
            .filter_map(|(k, call)| call.map(|c| (self.first_index + k as u64, c)))
    }
}

/// The test signal model beside the scorer's own tests (`crates/models`,
/// recorded by its `signal_fixture` test), as an adopted model for the
/// desk's tests.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use std::sync::Arc;

    use super::{Adopted, SignalModel};

    /// The test signal model's manifest.
    pub const MANIFEST: &str =
        include_str!("../../../../crates/models/tests/vectors/signal_perpetual.manifest.json");
    /// Its Perpetual model text.
    pub const MODEL: &[u8] =
        include_bytes!("../../../../crates/models/tests/vectors/signal_perpetual.perpetual.json");

    /// The test signal model, loaded.
    ///
    /// # Panics
    ///
    /// When the files beside the scorer's tests no longer load.
    #[must_use]
    pub fn model() -> SignalModel {
        SignalModel::load(MANIFEST, MODEL).expect("the test signal model loads")
    }

    /// The test signal model, adopted.
    #[must_use]
    pub fn adopted() -> Adopted {
        Adopted::Ready(Arc::new(model()))
    }
}

#[cfg(test)]
mod tests;
