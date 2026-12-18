//! FlintTrade's tabular model scorer.
//!
//! The tabular models (the LightGBM signal model, the CatBoost stock advisor
//! and the backtest's scikit-learn regime forest) are trained in Python and
//! exported to ONNX. This crate runs an exported model inside the app with
//! tract, so the desk and the host can score features without Python.
//!
//! A model comes as two files: the ONNX graph and a FlintTrade model
//! manifest ([`Manifest`]) that names the features in the order the model
//! reads them, the input's type, the class labels and the ONNX file's
//! SHA-256. [`TabularModel::load`] refuses a model whose bytes, input or
//! outputs do not match its manifest, before anything is scored.
//!
//! Features and probabilities are floating point: they are model inputs and
//! scores, never money. The ONNX tree operators read 32-bit floats, so each
//! feature is narrowed to `f32` on the way in.
//!
//! The crate reads no files and keeps no state between calls: the caller
//! hands it the manifest text and the model bytes.
//!
//! [`features`] holds the signal model's feature rows, labels and
//! walk-forward split, ported from the Python trainer, so the rows the app
//! scores or trains on are the trainer's own.

pub mod features;

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tract_onnx::pb;
use tract_onnx::prelude::{
    DatumType, Framework, InferenceFact, InferenceModelExt, IntoRunnable, RunnableModel, TDim,
    Tensor, TypedFact, TypedOp, tvec,
};

/// The manifest schema this crate reads.
pub const MANIFEST_SCHEMA: u32 = 1;

/// The ONNX element type for 32-bit floats (`TensorProto.FLOAT`).
const ONNX_FLOAT: i32 = 1;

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
}

/// Which trainer produced the model. Kept for the record; scoring is the
/// same for every kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelKind {
    /// LightGBM (the signal model).
    #[serde(rename = "lightgbm")]
    LightGbm,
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
    /// The model's name, such as `signal_lightgbm`.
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

    fn validate(&self) -> Result<(), ModelError> {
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

fn check_names(what: &str, names: &[String]) -> Result<(), ModelError> {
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

type Plan = Arc<RunnableModel<TypedFact, Box<dyn TypedOp>>>;

/// A loaded model, checked against its manifest and ready to score.
#[derive(Clone, Debug)]
pub struct TabularModel {
    manifest: Manifest,
    plan: Plan,
}

impl TabularModel {
    /// Load a model from its manifest's JSON text and its ONNX bytes.
    ///
    /// The bytes must hash to the manifest's `onnx_sha256`, the graph must
    /// have one float32 input of the manifest's name and feature count, and
    /// its probability output must give one value a label.
    ///
    /// # Errors
    ///
    /// The first check that fails, as a [`ModelError`].
    pub fn load(manifest_json: &str, onnx: &[u8]) -> Result<Self, ModelError> {
        Self::from_manifest(Manifest::from_json(manifest_json)?, onnx)
    }

    /// Load a model from a parsed manifest and its ONNX bytes.
    ///
    /// # Errors
    ///
    /// As [`TabularModel::load`].
    pub fn from_manifest(manifest: Manifest, onnx: &[u8]) -> Result<Self, ModelError> {
        manifest.validate()?;
        let actual = hex(&Sha256::digest(onnx));
        if actual != manifest.onnx_sha256 {
            return Err(ModelError::DigestMismatch {
                expected: manifest.onnx_sha256,
                actual,
            });
        }

        let framework = tract_onnx::onnx();
        let proto = framework
            .proto_model_for_read(&mut &onnx[..])
            .map_err(onnx_error)?;
        let batch = check_graph(&manifest, &proto)?;

        let width = manifest.input.features.len();
        let mut model = framework
            .model_for_proto_model(&proto)
            .map_err(onnx_error)?;
        // Reuse the graph's own name for the row count, so the outputs it
        // declares with that name agree with the input.
        let rows = TDim::from(model.symbols.sym(&batch));
        let fact = InferenceFact::dt_shape(DatumType::F32, tvec![rows, TDim::from(width)]);
        model.set_input_fact(0, fact).map_err(onnx_error)?;
        model
            .select_outputs_by_name([manifest.output.probabilities.as_str()])
            .map_err(|_| ModelError::MissingOutput(manifest.output.probabilities.clone()))?;
        let plan = model
            .into_optimized()
            .and_then(IntoRunnable::into_runnable)
            .map_err(onnx_error)?;

        let loaded = Self { manifest, plan };
        // One probe row checks the output's width against the labels, so a
        // mismatch shows at load and never as a wrong label later.
        loaded.score(&[vec![0.0; width]])?;
        Ok(loaded)
    }

    /// The manifest the model was checked against.
    #[must_use]
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// Feature names, in the order [`TabularModel::score`] reads them.
    #[must_use]
    pub fn features(&self) -> &[String] {
        &self.manifest.input.features
    }

    /// Class labels, in the order of each [`Prediction`]'s probabilities.
    #[must_use]
    pub fn labels(&self) -> &[String] {
        &self.manifest.output.labels
    }

    /// Score rows of features, each in [`TabularModel::features`] order.
    ///
    /// # Errors
    ///
    /// When a row has the wrong width or a value that is not a finite
    /// 32-bit number, or the model fails to run.
    pub fn score<R: AsRef<[f64]>>(&self, rows: &[R]) -> Result<Vec<Prediction>, ModelError> {
        let width = self.features().len();
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let mut flat = Vec::with_capacity(rows.len() * width);
        for (row_ix, row) in rows.iter().enumerate() {
            let row = row.as_ref();
            if row.len() != width {
                return Err(ModelError::RowWidth {
                    row: row_ix,
                    expected: width,
                    found: row.len(),
                });
            }
            for (value, feature) in row.iter().zip(self.features()) {
                // Narrowing is the point: the tree operators compare in f32.
                let narrow = *value as f32;
                if !narrow.is_finite() {
                    return Err(ModelError::NotFinite {
                        row: row_ix,
                        feature: feature.clone(),
                    });
                }
                flat.push(narrow);
            }
        }
        let input = Tensor::from_shape(&[rows.len(), width], &flat).map_err(run_error)?;
        let outputs = self.plan.run(tvec![input.into()]).map_err(run_error)?;
        let output = outputs
            .first()
            .ok_or_else(|| ModelError::Run("no output".into()))?;
        let view = output.to_plain_array_view::<f32>().map_err(run_error)?;
        let labels = self.labels().len();
        match view.shape() {
            [count, found] if *count == rows.len() => {
                if *found != labels {
                    return Err(ModelError::LabelCount {
                        expected: labels,
                        found: *found,
                    });
                }
            }
            shape => {
                return Err(ModelError::Run(format!(
                    "the output has the shape {shape:?}"
                )));
            }
        }
        let values = view.iter().copied().collect::<Vec<f32>>();
        Ok(values.chunks(labels).map(prediction).collect())
    }

    /// Score one row given as feature names and values, in any order.
    ///
    /// # Errors
    ///
    /// When a feature is missing, given twice or unknown to the model, or as
    /// [`TabularModel::score`].
    pub fn score_named<'a>(
        &self,
        values: impl IntoIterator<Item = (&'a str, f64)>,
    ) -> Result<Prediction, ModelError> {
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
        let mut scored = self.score(&[row])?;
        scored
            .pop()
            .ok_or_else(|| ModelError::Run("no row was scored".into()))
    }
}

fn onnx_error(error: tract_onnx::prelude::TractError) -> ModelError {
    ModelError::Onnx(format!("{error:#}"))
}

fn run_error(error: tract_onnx::prelude::TractError) -> ModelError {
    ModelError::Run(format!("{error:#}"))
}

fn prediction(probabilities: &[f32]) -> Prediction {
    let mut best = 0;
    for (ix, p) in probabilities.iter().enumerate() {
        if *p > probabilities[best] {
            best = ix;
        }
    }
    Prediction {
        probabilities: probabilities.to_vec(),
        best,
    }
}

/// Check the graph's declared input and outputs against the manifest, and
/// return the name of the input's row dimension.
fn check_graph(manifest: &Manifest, proto: &pb::ModelProto) -> Result<String, ModelError> {
    let graph = proto
        .graph
        .as_ref()
        .ok_or_else(|| ModelError::Onnx("it has no graph".into()))?;
    // Older files may list initializers as inputs; only the rest are the
    // model's own inputs.
    let initializers: BTreeSet<&str> = graph
        .initializer
        .iter()
        .map(|tensor| tensor.name.as_str())
        .collect();
    let inputs: Vec<&pb::ValueInfoProto> = graph
        .input
        .iter()
        .filter(|input| !initializers.contains(input.name.as_str()))
        .collect();
    let [input] = inputs.as_slice() else {
        return Err(ModelError::InputCount(inputs.len()));
    };
    if input.name != manifest.input.name {
        return Err(ModelError::InputName {
            expected: manifest.input.name.clone(),
            found: input.name.clone(),
        });
    }
    let Some(pb::type_proto::Value::TensorType(tensor)) =
        input.r#type.as_ref().and_then(|t| t.value.as_ref())
    else {
        return Err(ModelError::InputShape("no tensor type".into()));
    };
    if tensor.elem_type != ONNX_FLOAT {
        return Err(ModelError::InputType(tensor.elem_type));
    }
    let dims = tensor
        .shape
        .as_ref()
        .map(|shape| shape.dim.as_slice())
        .unwrap_or_default();
    let [rows, width] = dims else {
        return Err(ModelError::InputShape(format!("{} dimensions", dims.len())));
    };
    let Some(pb::tensor_shape_proto::dimension::Value::DimValue(found)) = width.value else {
        return Err(ModelError::InputShape(
            "a feature count that is not fixed".into(),
        ));
    };
    let expected = manifest.input.features.len();
    if usize::try_from(found).ok() != Some(expected) {
        return Err(ModelError::FeatureCount { expected, found });
    }
    if !graph
        .output
        .iter()
        .any(|output| output.name == manifest.output.probabilities)
    {
        return Err(ModelError::MissingOutput(
            manifest.output.probabilities.clone(),
        ));
    }
    match &rows.value {
        Some(pb::tensor_shape_proto::dimension::Value::DimParam(name)) if !name.is_empty() => {
            Ok(name.clone())
        }
        None => Ok("rows".to_owned()),
        _ => Err(ModelError::InputShape("a fixed number of rows".into())),
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}
