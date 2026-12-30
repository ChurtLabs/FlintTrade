//! Perpetual models that answer a number.
//!
//! One booster fitted with squared error, kept as its JSON text beside a
//! [`NumberManifest`], and loaded through the same checks as the classifiers
//! in [`crate::perpetual`]: the text's SHA-256, the features and the shape of
//! every tree, before anything is scored.

use perpetual::booster::config::BoosterIO;
use perpetual::objective::Objective;
use perpetual::{Matrix, PerpetualBooster};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::perpetual::{
    NATIVE_MANIFEST_SCHEMA, PERPETUAL_VERSION, TrainConfig, TrainingRecord, check_budget,
    check_trees, column_major, is_sha256,
};
use crate::{ModelError, check_names, hex};

/// The model kind a [`NumberManifest`] records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NumberKind {
    /// One Perpetual booster fitted with squared error.
    #[serde(rename = "perpetual_number")]
    PerpetualNumber,
}

/// The manifest beside each number model file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NumberManifest {
    /// The manifest schema; this build reads [`NATIVE_MANIFEST_SCHEMA`].
    pub schema: u32,
    /// The model's name.
    pub name: String,
    /// Always [`NumberKind::PerpetualNumber`].
    pub kind: NumberKind,
    /// The Perpetual release that trained the model.
    pub perpetual_version: String,
    /// The SHA-256 of the model's JSON text, as 64 lower-case hex digits.
    pub model_sha256: String,
    /// Feature names, in the order the model reads them.
    pub features: Vec<String>,
    /// How the model was trained.
    pub training: TrainingRecord,
}

impl NumberManifest {
    fn validate(&self) -> Result<(), ModelError> {
        if self.schema != NATIVE_MANIFEST_SCHEMA {
            return Err(ModelError::UnsupportedSchema(self.schema));
        }
        if self.name.is_empty() || self.perpetual_version.is_empty() {
            return Err(ModelError::InvalidManifest(
                "the model name or perpetual_version is empty".into(),
            ));
        }
        if !is_sha256(&self.model_sha256) {
            return Err(ModelError::InvalidManifest(
                "model_sha256 must be 64 lower-case hex digits".into(),
            ));
        }
        check_names("feature", &self.features)?;
        check_budget(self.training.budget)
    }
}

/// A checked model, ready to score.
#[derive(Clone)]
pub struct NumberModel {
    manifest: NumberManifest,
    model_json: String,
    booster: PerpetualBooster,
}

impl std::fmt::Debug for NumberModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NumberModel")
            .field("manifest", &self.manifest)
            .finish_non_exhaustive()
    }
}

impl NumberModel {
    /// Trains on `rows`, each in `features` order, to answer `targets`.
    ///
    /// # Errors
    ///
    /// When a name is empty or repeated, there are no rows, a row has the
    /// wrong width, a value is not finite, the budget is out of range, or
    /// Perpetual fails.
    pub fn train<R: AsRef<[f64]>>(
        name: &str,
        features: &[String],
        rows: &[R],
        targets: &[f64],
        config: &TrainConfig,
    ) -> Result<Self, ModelError> {
        check_names("feature", features)?;
        check_budget(config.budget)?;
        if rows.is_empty() {
            return Err(ModelError::Train("there are no training rows".into()));
        }
        if targets.len() != rows.len() {
            return Err(ModelError::Train(format!(
                "{} rows but {} targets",
                rows.len(),
                targets.len()
            )));
        }
        if let Some(row) = targets.iter().position(|target| !target.is_finite()) {
            return Err(ModelError::Train(format!(
                "the target of row {row} is not finite"
            )));
        }
        let data = column_major(rows, features)?;
        let matrix = Matrix::new(&data, rows.len(), features.len());
        let mut booster = PerpetualBooster::default()
            .set_objective(Objective::SquaredLoss)
            .set_budget(config.budget)
            .set_num_threads(config.threads)
            .set_seed(config.seed)
            .set_iteration_limit(config.iteration_limit)
            .set_timeout(config.timeout_seconds);
        booster
            .fit(&matrix, targets, None, None)
            .map_err(|error| ModelError::Train(error.to_string()))?;
        let model_json = booster
            .json_dump()
            .map_err(|error| ModelError::Train(error.to_string()))?;
        let manifest = NumberManifest {
            schema: NATIVE_MANIFEST_SCHEMA,
            name: name.to_owned(),
            kind: NumberKind::PerpetualNumber,
            perpetual_version: PERPETUAL_VERSION.to_owned(),
            model_sha256: hex(&Sha256::digest(model_json.as_bytes())),
            features: features.to_vec(),
            training: TrainingRecord {
                budget: config.budget,
                seed: config.seed,
            },
        };
        // Through the checks a saved file gets, so that a model that would
        // be refused later is refused now.
        Self::load(manifest, model_json)
    }

    /// Loads a model's JSON text against its manifest.
    ///
    /// # Errors
    ///
    /// The first check that fails.
    pub fn load(manifest: NumberManifest, model_json: String) -> Result<Self, ModelError> {
        manifest.validate()?;
        let actual = hex(&Sha256::digest(model_json.as_bytes()));
        if actual != manifest.model_sha256 {
            return Err(ModelError::DigestMismatch {
                expected: manifest.model_sha256,
                actual,
            });
        }
        let booster = PerpetualBooster::from_json(&model_json)
            .map_err(|error| ModelError::Model(error.to_string()))?;
        check_trees(&booster, manifest.features.len(), &manifest.name)?;
        Ok(Self {
            manifest,
            model_json,
            booster,
        })
    }

    /// The manifest, whose digest names this exact model.
    #[must_use]
    pub const fn manifest(&self) -> &NumberManifest {
        &self.manifest
    }

    /// The model's JSON text, the bytes to write to disk.
    #[must_use]
    pub fn model_json(&self) -> &str {
        &self.model_json
    }

    /// The answer for each row.
    ///
    /// # Errors
    ///
    /// When a row has the wrong width, or a value or an answer is not finite.
    pub fn score<R: AsRef<[f64]>>(&self, rows: &[R]) -> Result<Vec<f64>, ModelError> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let data = column_major(rows, &self.manifest.features)?;
        let matrix = Matrix::new(&data, rows.len(), self.manifest.features.len());
        let answers = self.booster.predict(&matrix, false);
        if answers.len() != rows.len() || !answers.iter().all(|answer| answer.is_finite()) {
            return Err(ModelError::Run("an answer is missing or not finite".into()));
        }
        Ok(answers)
    }
}
