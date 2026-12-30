//! FlintTrade's tabular models.
//!
//! Three kinds of model live here, each beside a FlintTrade manifest that pins
//! the model file by its SHA-256 and names its features and class labels:
//!
//! - **Perpetual models** ([`perpetual`]): the signal model and the
//!   strategy selector are trained in Rust with Perpetual, a gradient
//!   boosting machine that needs no hyper-parameter search, and scored in
//!   Rust from the same JSON model file. [`perpetual::train`] writes the
//!   model text and its [`perpetual::NativeManifest`];
//!   [`PerpetualModel::load`] refuses a file whose bytes, features or
//!   classes do not match the manifest, before anything is scored.
//! - **Number models** ([`regress`]): Perpetual again, answering a number
//!   instead of a class. The volatility forecaster uses one.
//! - **ONNX models** (the `onnx` feature, on by default): the CatBoost stock
//!   advisor and the backtest's scikit-learn regime forest are trained in
//!   Python and exported to ONNX. [`TabularModel`] runs an exported model
//!   with tract against its [`Manifest`], which names the input's type and
//!   pins the ONNX file's SHA-256. The ONNX tree operators read 32-bit
//!   floats, so each feature is narrowed to `f32` on the way in.
//!
//! Features and probabilities are floating point: they are model inputs and
//! scores, never money.
//!
//! The crate reads no files and keeps no state between calls: the caller
//! hands it the manifest text and the model bytes, and writes what
//! [`perpetual::train`] returns.
//!
//! [`features`] holds the signal model's feature rows, labels and
//! walk-forward split, ported from the Python trainer, so the rows the app
//! scores or trains on are the trainer's own.
//!
//! [`jobs`] holds which AI, cloud or local, does each of the three AI jobs.

pub mod features;
pub mod jobs;

#[cfg(feature = "onnx")]
mod onnx;
pub mod perpetual;
pub mod regress;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

#[cfg(feature = "onnx")]
pub use onnx::TabularModel;
pub use perpetual::{PerpetualModel, Scored, TrainConfig, TrainedModel};

/// The manifest schema this crate reads.
pub const MANIFEST_SCHEMA: u32 = 1;

/// What can stop a model from loading or scoring.
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("the model manifest is not valid JSON for schema {MANIFEST_SCHEMA}: {0}")]
    ManifestJson(#[from] serde_json::Error),
    #[error("the model manifest has schema {0}; this build reads schema {MANIFEST_SCHEMA}")]
    UnsupportedSchema(u32),
    #[error("the model manifest is invalid: {0}")]
    InvalidManifest(String),
    #[error("the model file's SHA-256 is {actual}, but its manifest pins {expected}")]
    DigestMismatch { expected: String, actual: String },
    #[error("the model file could not be read as ONNX: {0}")]
    Onnx(String),
    #[error("the model has {0} inputs; a tabular model has exactly one")]
    InputCount(usize),
    #[error("the model's input is named {found:?}, but its manifest names {expected:?}")]
    InputName { expected: String, found: String },
    #[error("the model's input has ONNX element type {0}; the manifest says float32")]
    InputType(i32),
    #[error("the model's input has {0}; a tabular model takes rows of features")]
    InputShape(String),
    #[error("the model reads {found} features, but its manifest lists {expected}")]
    FeatureCount { expected: usize, found: i64 },
    #[error("the model has no output named {0:?}")]
    MissingOutput(String),
    #[error(
        "the model gives {found} probabilities a row, but its manifest lists {expected} labels"
    )]
    LabelCount { expected: usize, found: usize },
    #[error("row {row} has {found} features; the model reads {expected}")]
    RowWidth {
        row: usize,
        expected: usize,
        found: usize,
    },
    #[error("row {row} has a value for {feature:?} that is not a finite 32-bit number")]
    NotFinite { row: usize, feature: String },
    #[error("no value was given for the feature {0:?}")]
    MissingFeature(String),
    #[error("a value was given twice for the feature {0:?}")]
    RepeatedFeature(String),
    #[error("{0:?} is not one of the model's features")]
    UnknownFeature(String),
    #[error("scoring failed: {0}")]
    Run(String),
    #[error("training failed: {0}")]
    Train(String),
    #[error("the model file is not a valid Perpetual model: {0}")]
    Model(String),
}

/// Which trainer produced the model. Kept for the record; scoring is the
/// same for every kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelKind {
    /// CatBoost (the stock advisor).
    #[serde(rename = "catboost")]
    CatBoost,
    /// A scikit-learn random forest (the backtest's regime classifier).
    #[serde(rename = "random_forest")]
    RandomForest,
}

/// The element type of the model's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputDtype {
    /// 32-bit floats, what the ONNX tree operators read.
    #[serde(rename = "float32")]
    Float32,
}

/// The model's one input: a batch of feature rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSpec {
    /// The graph input's name.
    pub name: String,
    /// The element type.
    pub dtype: InputDtype,
    /// Feature names, in the order the model reads them.
    pub features: Vec<String>,
}

/// The output the scorer reads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputSpec {
    /// The graph output holding one probability a class for each row.
    pub probabilities: String,
    /// Class labels, in the order of the probabilities.
    pub labels: Vec<String>,
}

/// A FlintTrade model manifest, the JSON file beside each ONNX model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    /// The manifest schema; this build reads [`MANIFEST_SCHEMA`].
    pub schema: u32,
    /// The model's name, such as `advisor_catboost`.
    pub name: String,
    /// Which trainer produced it.
    pub kind: ModelKind,
    /// The SHA-256 of the ONNX file, as 64 lower-case hex digits.
    pub onnx_sha256: String,
    /// The input.
    pub input: InputSpec,
    /// The output.
    pub output: OutputSpec,
}

impl Manifest {
    /// Read a manifest from its JSON text and check it is complete.
    ///
    /// # Errors
    ///
    /// When the text is not a schema-1 manifest, the digest is not 64
    /// lower-case hex digits, or a list is empty or repeats a name.
    pub fn from_json(text: &str) -> Result<Self, ModelError> {
        let manifest: Self = serde_json::from_str(text)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub(crate) fn validate(&self) -> Result<(), ModelError> {
        if self.schema != MANIFEST_SCHEMA {
            return Err(ModelError::UnsupportedSchema(self.schema));
        }
        let digest_ok = self.onnx_sha256.len() == 64
            && self
                .onnx_sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if !digest_ok {
            return Err(ModelError::InvalidManifest(
                "onnx_sha256 must be 64 lower-case hex digits".into(),
            ));
        }
        check_names("feature", &self.input.features)?;
        check_names("label", &self.output.labels)?;
        Ok(())
    }
}

pub(crate) fn check_names(what: &str, names: &[String]) -> Result<(), ModelError> {
    if names.is_empty() {
        return Err(ModelError::InvalidManifest(format!("it lists no {what}s")));
    }
    let mut seen = BTreeSet::new();
    for name in names {
        if name.is_empty() {
            return Err(ModelError::InvalidManifest(format!(
                "a {what} name is empty"
            )));
        }
        if !seen.insert(name.as_str()) {
            return Err(ModelError::InvalidManifest(format!(
                "the {what} {name:?} is listed twice"
            )));
        }
    }
    Ok(())
}

/// One row's scores.
#[derive(Clone, Debug, PartialEq)]
pub struct Prediction {
    /// One probability a class, in the manifest's label order.
    pub probabilities: Vec<f32>,
    /// The index of the most likely class; the first one on a tie, as
    /// Python's `max` picks.
    pub best: usize,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}
