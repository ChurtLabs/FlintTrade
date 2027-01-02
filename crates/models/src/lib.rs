//! FlintTrade's tabular models.
//!
//! Each model is trained and scored in Rust with Perpetual, a gradient
//! boosting machine that needs no hyper-parameter search. A model is a JSON
//! file beside a manifest that pins its SHA-256 and names its features and
//! class labels.
//!
//! - [`perpetual`]: models that choose a class. [`perpetual::train`] writes
//!   the model text and its [`perpetual::NativeManifest`];
//!   [`PerpetualModel::load`] refuses a file whose bytes, features or classes
//!   do not match the manifest, before anything is scored.
//! - [`regress`]: models that answer a number, such as the volatility
//!   forecast.
//! - [`features`]: the signal model's feature rows, labels and walk-forward
//!   split, the same for training and scoring.
//! - [`jobs`]: which AI, cloud or local, does each of the three AI jobs.
//!
//! Features and probabilities are floating point: they are model inputs and
//! scores, never money.
//!
//! The crate reads no files and keeps no state between calls: the caller
//! hands it the manifest text and the model bytes, and writes what
//! [`perpetual::train`] returns.

pub mod features;
pub mod jobs;
pub mod perpetual;
pub mod regress;

use std::collections::BTreeSet;

pub use perpetual::{PerpetualModel, Scored, TrainConfig, TrainedModel};

/// What can stop a model from loading or scoring.
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("the model manifest is not valid JSON: {0}")]
    ManifestJson(#[from] serde_json::Error),
    #[error("the model manifest has schema {0}, which this build does not read")]
    UnsupportedSchema(u32),
    #[error("the model manifest is invalid: {0}")]
    InvalidManifest(String),
    #[error("the model file's SHA-256 is {actual}, but its manifest pins {expected}")]
    DigestMismatch { expected: String, actual: String },
    #[error("the model reads {found} features, but its manifest lists {expected}")]
    FeatureCount { expected: usize, found: i64 },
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

pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}
