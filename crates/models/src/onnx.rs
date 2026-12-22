//! The ONNX scorer: an exported model run with tract, checked against its
//! manifest. Built with the `onnx` feature (on by default).

use std::collections::BTreeSet;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use tract_onnx::pb;
use tract_onnx::prelude::{
    DatumType, Framework, InferenceFact, InferenceModelExt, IntoRunnable, RunnableModel, TDim,
    Tensor, TypedFact, TypedOp, tvec,
};

use crate::{Manifest, ModelError, Prediction, hex};

/// The ONNX element type for 32-bit floats (`TensorProto.FLOAT`).
const ONNX_FLOAT: i32 = 1;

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
