//! Perpetual models: trained and scored in Rust.
//!
//! [Perpetual](https://crates.io/crates/perpetual) is a gradient boosting
//! machine that needs no hyper-parameter search: one `budget` sets how hard
//! it fits. FlintTrade trains the signal model (SELL, HOLD, BUY) and the
//! strategy selector with it, in place of LightGBM.
//!
//! A model is one booster for each class label, each fitted one-versus-rest
//! with logistic loss. A row's probabilities are each booster's own
//! probability (the logistic of its log-odds) divided by their sum, as a
//! one-versus-rest classifier normalises them, so they add up to one and
//! stay close to what each booster on its own says. The model is kept as
//! Perpetual's own JSON text, beside a [`NativeManifest`] that names the
//! features in the order the model reads them, the class labels, the
//! training budget and seed, and the SHA-256 of the model text.
//! [`PerpetualModel::load`] refuses model bytes that do not hash to the
//! manifest's digest, or whose boosters do not fit its features and
//! labels, before anything is scored. That digest is what a saved model,
//! its adoption and its Live qualification are bound to.
//!
//! Features are model inputs, never money. Every value must be a finite
//! number: Perpetual would read NaN as a missing value, and FlintTrade's
//! features never leave one missing, so a NaN or infinity is an error here.

use perpetual::booster::config::BoosterIO;
use perpetual::booster::config::ImportanceMethod;
use perpetual::objective::Objective;
use perpetual::{Matrix, MultiOutputBooster, PerpetualBooster};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{ModelError, check_names, hex};

/// The Perpetual manifest schema this crate reads and writes.
pub const NATIVE_MANIFEST_SCHEMA: u32 = 1;

/// The Perpetual release this build trains and scores with, recorded in
/// every manifest it writes.
pub const PERPETUAL_VERSION: &str = "2.7.1";

/// The suffix of a Perpetual model file: `signal_model.joblib` sits beside
/// `signal_model.perpetual.json`.
pub const MODEL_SUFFIX: &str = ".perpetual.json";

/// The suffix of the manifest beside a model file.
pub const MANIFEST_SUFFIX: &str = ".manifest.json";

/// The largest budget [`train`] takes. Perpetual's own guidance is to start
/// at 0.5 and rarely go past 2; a larger one only fits noise for longer.
pub const MAX_BUDGET: f32 = 4.0;

/// The model kind a [`NativeManifest`] records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeKind {
    /// A Perpetual multi-output booster, one booster a class.
    #[serde(rename = "perpetual")]
    Perpetual,
}

/// How a model was trained, kept in its manifest for the record.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrainingRecord {
    /// The fitting budget.
    pub budget: f32,
    /// The seed of Perpetual's sampling.
    pub seed: u64,
}

/// The manifest beside each Perpetual model file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeManifest {
    /// The manifest schema; this build reads [`NATIVE_MANIFEST_SCHEMA`].
    pub schema: u32,
    /// The model's name, such as `signal_model`.
    pub name: String,
    /// Always [`NativeKind::Perpetual`].
    pub kind: NativeKind,
    /// The Perpetual release that trained the model.
    pub perpetual_version: String,
    /// The SHA-256 of the model's JSON text, as 64 lower-case hex digits.
    pub model_sha256: String,
    /// Feature names, in the order the model reads them.
    pub features: Vec<String>,
    /// Class labels, in the order of each row's probabilities.
    pub labels: Vec<String>,
    /// How the model was trained.
    pub training: TrainingRecord,
}

impl NativeManifest {
    /// Read a manifest from its JSON text and check it is complete.
    ///
    /// # Errors
    ///
    /// When the text is not a schema-1 Perpetual manifest, the digest is not
    /// 64 lower-case hex digits, a list is empty or repeats a name, there
    /// are fewer than two labels, or the budget is out of range.
    pub fn from_json(text: &str) -> Result<Self, ModelError> {
        let manifest: Self = serde_json::from_str(text)?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// The manifest as pretty JSON with a closing newline, the form
    /// FlintTrade writes to disk.
    ///
    /// # Errors
    ///
    /// When the manifest cannot be written as JSON.
    pub fn to_json(&self) -> Result<String, ModelError> {
        let mut text = serde_json::to_string_pretty(self)?;
        text.push('\n');
        Ok(text)
    }

    fn validate(&self) -> Result<(), ModelError> {
        if self.schema != NATIVE_MANIFEST_SCHEMA {
            return Err(ModelError::UnsupportedSchema(self.schema));
        }
        if self.name.is_empty() {
            return Err(ModelError::InvalidManifest(
                "the model name is empty".into(),
            ));
        }
        if self.perpetual_version.is_empty() {
            return Err(ModelError::InvalidManifest(
                "perpetual_version is empty".into(),
            ));
        }
        if !is_sha256(&self.model_sha256) {
            return Err(ModelError::InvalidManifest(
                "model_sha256 must be 64 lower-case hex digits".into(),
            ));
        }
        check_names("feature", &self.features)?;
        check_names("label", &self.labels)?;
        if self.labels.len() < 2 {
            return Err(ModelError::InvalidManifest(
                "a classifier needs at least two labels".into(),
            ));
        }
        check_budget(self.training.budget)?;
        Ok(())
    }
}

/// How to train a model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrainConfig {
    /// The fitting budget, above 0 and at most [`MAX_BUDGET`]. Higher fits
    /// harder; 0.5 is Perpetual's suggested start.
    pub budget: f32,
    /// The seed of Perpetual's sampling, so the same rows train the same
    /// model.
    pub seed: u64,
    /// Worker threads; `None` lets Perpetual use every core. One thread
    /// makes training repeatable to the bit.
    pub threads: Option<usize>,
    /// The most boosting rounds for each class, if any.
    pub iteration_limit: Option<usize>,
    /// The longest the whole fit may take, in seconds, if any.
    pub timeout_seconds: Option<f32>,
}

impl Default for TrainConfig {
    fn default() -> Self {
        Self {
            budget: 0.5,
            seed: 0,
            threads: Some(1),
            iteration_limit: None,
            timeout_seconds: None,
        }
    }
}

/// What [`train`] makes: the model text and its manifest.
#[derive(Clone, Debug)]
pub struct TrainedModel {
    /// The manifest, whose `model_sha256` is the digest of [`Self::model_json`].
    pub manifest: NativeManifest,
    /// Perpetual's JSON text of the model, the bytes to write to disk.
    pub model_json: String,
    model: PerpetualModel,
}

impl TrainedModel {
    /// The trained model, ready to score without a reload.
    #[must_use]
    pub fn model(&self) -> &PerpetualModel {
        &self.model
    }
}

/// Train a classifier on `rows`, each in `features` order, with `classes`
/// giving each row's label as an index into `labels`.
///
/// # Errors
///
/// When a name list is empty or repeats a name, there are fewer than two
/// labels, there are no rows, a row has the wrong width or a value that is
/// not finite, a class is not an index into `labels`, the budget is out of
/// range, or Perpetual fails.
pub fn train<R: AsRef<[f64]>>(
    name: &str,
    features: &[String],
    labels: &[String],
    rows: &[R],
    classes: &[usize],
    config: &TrainConfig,
) -> Result<TrainedModel, ModelError> {
    if name.is_empty() {
        return Err(ModelError::InvalidManifest(
            "the model name is empty".into(),
        ));
    }
    check_names("feature", features)?;
    check_names("label", labels)?;
    if labels.len() < 2 {
        return Err(ModelError::InvalidManifest(
            "a classifier needs at least two labels".into(),
        ));
    }
    check_budget(config.budget)?;
    if rows.is_empty() {
        return Err(ModelError::Train("there are no training rows".into()));
    }
    if classes.len() != rows.len() {
        return Err(ModelError::Train(format!(
            "{} rows but {} labels",
            rows.len(),
            classes.len()
        )));
    }
    if let Some(row) = classes.iter().position(|class| *class >= labels.len()) {
        return Err(ModelError::Train(format!(
            "row {row} has class {}, but there are {} labels",
            classes[row],
            labels.len()
        )));
    }
    let data = column_major(rows, features)?;
    let matrix = Matrix::new(&data, rows.len(), features.len());
    // One target column a label: 1 where the row has that label, else 0.
    let mut targets = Vec::with_capacity(rows.len() * labels.len());
    for label in 0..labels.len() {
        targets.extend(
            classes
                .iter()
                .map(|class| f64::from(u8::from(*class == label))),
        );
    }
    let target = Matrix::new(&targets, rows.len(), labels.len());

    let mut booster = MultiOutputBooster::default()
        .set_n_boosters(labels.len())
        .set_objective(Objective::LogLoss)
        .set_budget(config.budget)
        .set_num_threads(config.threads)
        .set_seed(config.seed)
        .set_iteration_limit(config.iteration_limit)
        .set_timeout(config.timeout_seconds);
    booster
        .fit(&matrix, &target, None, None)
        .map_err(|error| ModelError::Train(error.to_string()))?;
    let model_json = booster
        .json_dump()
        .map_err(|error| ModelError::Train(error.to_string()))?;

    let manifest = NativeManifest {
        schema: NATIVE_MANIFEST_SCHEMA,
        name: name.to_owned(),
        kind: NativeKind::Perpetual,
        perpetual_version: PERPETUAL_VERSION.to_owned(),
        model_sha256: hex(&Sha256::digest(model_json.as_bytes())),
        features: features.to_vec(),
        labels: labels.to_vec(),
        training: TrainingRecord {
            budget: config.budget,
            seed: config.seed,
        },
    };
    // Load the text back through the same checks a saved file gets, so a
    // model that would be refused later is refused now.
    let model = PerpetualModel::from_manifest(manifest.clone(), model_json.as_bytes())?;
    Ok(TrainedModel {
        manifest,
        model_json,
        model,
    })
}

/// One row's scores.
#[derive(Clone, Debug, PartialEq)]
pub struct Scored {
    /// One probability a class, in the manifest's label order; they add up
    /// to one.
    pub probabilities: Vec<f64>,
    /// The index of the most likely class; the first one on a tie, as
    /// Python's `max` picks.
    pub best: usize,
}

/// A loaded Perpetual model, checked against its manifest and ready to
/// score.
#[derive(Clone)]
pub struct PerpetualModel {
    manifest: NativeManifest,
    booster: MultiOutputBooster,
}

impl std::fmt::Debug for PerpetualModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PerpetualModel")
            .field("manifest", &self.manifest)
            .finish_non_exhaustive()
    }
}

impl PerpetualModel {
    /// Load a model from its manifest's JSON text and its model bytes.
    ///
    /// # Errors
    ///
    /// As [`PerpetualModel::from_manifest`], or when the manifest is
    /// invalid.
    pub fn load(manifest_json: &str, model: &[u8]) -> Result<Self, ModelError> {
        Self::from_manifest(NativeManifest::from_json(manifest_json)?, model)
    }

    /// Load a model from a parsed manifest and its model bytes.
    ///
    /// The bytes must hash to the manifest's `model_sha256` and be a
    /// Perpetual model with one booster a label, whose trees split only on
    /// the manifest's features and point only at their own nodes.
    ///
    /// # Errors
    ///
    /// The first check that fails, as a [`ModelError`].
    pub fn from_manifest(manifest: NativeManifest, model: &[u8]) -> Result<Self, ModelError> {
        manifest.validate()?;
        let actual = hex(&Sha256::digest(model));
        if actual != manifest.model_sha256 {
            return Err(ModelError::DigestMismatch {
                expected: manifest.model_sha256,
                actual,
            });
        }
        let text = std::str::from_utf8(model)
            .map_err(|_| ModelError::Model("the model file is not UTF-8 text".into()))?;
        let booster = MultiOutputBooster::from_json(text)
            .map_err(|error| ModelError::Model(error.to_string()))?;
        check_booster(&booster, &manifest)?;
        let loaded = Self { manifest, booster };
        // One probe row checks the output's width against the labels, so a
        // mismatch shows at load and never as a wrong label later.
        loaded.score(&[vec![0.0; loaded.features().len()]])?;
        Ok(loaded)
    }

    /// The manifest the model was checked against.
    #[must_use]
    pub fn manifest(&self) -> &NativeManifest {
        &self.manifest
    }

    /// Feature names, in the order [`PerpetualModel::score`] reads them.
    #[must_use]
    pub fn features(&self) -> &[String] {
        &self.manifest.features
    }

    /// Class labels, in the order of each [`Scored`]'s probabilities.
    #[must_use]
    pub fn labels(&self) -> &[String] {
        &self.manifest.labels
    }

    /// Score rows of features, each in [`PerpetualModel::features`] order.
    ///
    /// # Errors
    ///
    /// When a row has the wrong width or a value that is not finite.
    pub fn score<R: AsRef<[f64]>>(&self, rows: &[R]) -> Result<Vec<Scored>, ModelError> {
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let data = column_major(rows, self.features())?;
        let matrix = Matrix::new(&data, rows.len(), self.features().len());
        // One column of log-odds a booster: booster-major, row within.
        let log_odds = self.booster.predict(&matrix, false);
        let labels = self.labels().len();
        let count = rows.len();
        if log_odds.len() != count * labels {
            return Err(ModelError::LabelCount {
                expected: labels,
                found: log_odds.len() / count,
            });
        }
        (0..count)
            .map(|row| {
                let odds: Vec<f64> = (0..labels).map(|k| log_odds[k * count + row]).collect();
                normalised(&odds)
                    .map(|probabilities| scored(&probabilities))
                    .ok_or_else(|| ModelError::Run("a probability is not finite".into()))
            })
            .collect()
    }

    /// Score one row given as feature names and values, in any order.
    ///
    /// # Errors
    ///
    /// When a feature is missing, given twice or unknown to the model, or as
    /// [`PerpetualModel::score`].
    pub fn score_named<'a>(
        &self,
        values: impl IntoIterator<Item = (&'a str, f64)>,
    ) -> Result<Scored, ModelError> {
        let mut row: Vec<Option<f64>> = vec![None; self.features().len()];
        for (name, value) in values {
            let ix = self
                .features()
                .iter()
                .position(|feature| feature == name)
                .ok_or_else(|| ModelError::UnknownFeature(name.to_owned()))?;
            if row[ix].replace(value).is_some() {
                return Err(ModelError::RepeatedFeature(name.to_owned()));
            }
        }
        let row = row
            .into_iter()
            .zip(self.features())
            .map(|(value, name)| value.ok_or_else(|| ModelError::MissingFeature(name.clone())))
            .collect::<Result<Vec<f64>, _>>()?;
        self.score(&[row])?
            .pop()
            .ok_or_else(|| ModelError::Run("no row was scored".into()))
    }

    /// Each feature's share of the total split gain across every booster,
    /// in [`PerpetualModel::features`] order; the shares add up to one, or
    /// are all zero for a model that never split.
    #[must_use]
    pub fn feature_importance(&self) -> Vec<f64> {
        let gains = self
            .booster
            .calculate_feature_importance(ImportanceMethod::TotalGain, false);
        let mut shares: Vec<f64> = (0..self.features().len())
            .map(|ix| gains.get(&ix).map_or(0.0, |gain| f64::from(*gain)))
            .map(|gain| {
                if gain.is_finite() && gain > 0.0 {
                    gain
                } else {
                    0.0
                }
            })
            .collect();
        let total: f64 = shares.iter().sum();
        if total > 0.0 {
            for share in &mut shares {
                *share /= total;
            }
        }
        shares
    }
}

/// Each booster's probability, divided by their sum; `None` when a log-odds
/// value is not finite.
fn normalised(log_odds: &[f64]) -> Option<Vec<f64>> {
    if !log_odds.iter().all(|value| value.is_finite()) {
        return None;
    }
    let ones: Vec<f64> = log_odds.iter().copied().map(logistic).collect();
    let total: f64 = ones.iter().sum();
    if total > 0.0 && total.is_finite() {
        return Some(ones.iter().map(|p| p / total).collect());
    }
    // Every booster says "not mine" so firmly that each probability rounds
    // to zero: compare their log-odds instead (a softmax), which keeps the
    // order and still adds up to one.
    let top = log_odds.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let weights: Vec<f64> = log_odds.iter().map(|value| (value - top).exp()).collect();
    let sum: f64 = weights.iter().sum();
    Some(weights.iter().map(|w| w / sum).collect())
}

/// The logistic function, without overflow at either end.
fn logistic(value: f64) -> f64 {
    if value >= 0.0 {
        1.0 / (1.0 + (-value).exp())
    } else {
        let e = value.exp();
        e / (1.0 + e)
    }
}

fn scored(probabilities: &[f64]) -> Scored {
    let mut best = 0;
    for (ix, p) in probabilities.iter().enumerate() {
        if *p > probabilities[best] {
            best = ix;
        }
    }
    Scored {
        probabilities: probabilities.to_vec(),
        best,
    }
}

/// The rows as one column-major buffer, Perpetual's layout, after checking
/// each row's width and that every value is finite.
pub(crate) fn column_major<R: AsRef<[f64]>>(
    rows: &[R],
    features: &[String],
) -> Result<Vec<f64>, ModelError> {
    let width = features.len();
    for (row_ix, row) in rows.iter().enumerate() {
        let row = row.as_ref();
        if row.len() != width {
            return Err(ModelError::RowWidth {
                row: row_ix,
                expected: width,
                found: row.len(),
            });
        }
        if let Some(col) = row.iter().position(|value| !value.is_finite()) {
            return Err(ModelError::NotFinite {
                row: row_ix,
                feature: features[col].clone(),
            });
        }
    }
    let mut data = Vec::with_capacity(rows.len() * width);
    for col in 0..width {
        data.extend(rows.iter().map(|row| row.as_ref()[col]));
    }
    Ok(data)
}

/// Check that the booster has one booster a label, takes no categorical
/// features, and that every tree splits only on the manifest's features and
/// points only at its own nodes, so scoring can never index out of bounds.
fn check_booster(
    booster: &MultiOutputBooster,
    manifest: &NativeManifest,
) -> Result<(), ModelError> {
    let labels = manifest.labels.len();
    if booster.n_boosters != labels || booster.get_boosters().len() != labels {
        return Err(ModelError::LabelCount {
            expected: labels,
            found: booster.get_boosters().len(),
        });
    }
    let width = manifest.features.len();
    for (class, single) in booster.get_boosters().iter().enumerate() {
        check_trees(single, width, &manifest.labels[class])?;
    }
    Ok(())
}

/// One booster's part of [`check_booster`]; `what` names it in an error.
pub(crate) fn check_trees(
    booster: &PerpetualBooster,
    width: usize,
    what: &str,
) -> Result<(), ModelError> {
    if booster.cfg.categorical_features.is_some() {
        return Err(ModelError::Model(format!(
            "the booster for {what:?} reads categorical features"
        )));
    }
    for (tree_ix, tree) in booster.get_prediction_trees().iter().enumerate() {
        let count = tree.nodes.len();
        for node in tree.nodes.iter().filter(|node| !node.is_leaf) {
            let in_range =
                node.left_child < count && node.right_child < count && node.missing_node < count;
            if node.split_feature >= width {
                return Err(ModelError::FeatureCount {
                    expected: width,
                    found: i64::try_from(node.split_feature).unwrap_or(i64::MAX),
                });
            }
            if !in_range || node.left_cats.is_some() {
                return Err(ModelError::Model(format!(
                    "tree {tree_ix} of the booster for {what:?} is malformed"
                )));
            }
        }
    }
    Ok(())
}

pub(crate) fn check_budget(budget: f32) -> Result<(), ModelError> {
    if budget.is_finite() && budget > 0.0 && budget <= MAX_BUDGET {
        Ok(())
    } else {
        Err(ModelError::InvalidManifest(format!(
            "the budget must be above 0 and at most {MAX_BUDGET}"
        )))
    }
}

pub(crate) fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probabilities_are_the_boosters_own_normalised() {
        let p = normalised(&[0.0, 0.0, 0.0]).expect("finite");
        assert!(p.iter().all(|v| (v - 1.0 / 3.0).abs() < 1e-12));
        // logistic(2) = 0.8808, logistic(0) = 0.5, logistic(-2) = 0.1192.
        let p = normalised(&[2.0, 0.0, -2.0]).expect("finite");
        assert!((p[0] - 0.880_797 / 1.5).abs() < 1e-6, "{p:?}");
        assert!((p.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        // Far from a softmax, which would give the first class 0.867.
        assert!(p[0] < 0.6);
    }

    #[test]
    fn extreme_log_odds_still_add_up_to_one() {
        let p = normalised(&[-800.0, -900.0, -1000.0]).expect("finite");
        assert!((p.iter().sum::<f64>() - 1.0).abs() < 1e-12);
        assert!(p[0] > p[1] && p[1] >= p[2], "{p:?}");
        let p = normalised(&[800.0, 800.0]).expect("finite");
        assert!((p[0] - 0.5).abs() < 1e-12);
        assert!(normalised(&[f64::NAN, 0.0]).is_none());
        assert!(normalised(&[f64::INFINITY, 0.0]).is_none());
        assert_eq!(logistic(-1000.0), 0.0);
        assert_eq!(logistic(1000.0), 1.0);
    }
}
