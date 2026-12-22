//! Bindings for `flinttrade_models::perpetual`: the signal model and the
//! strategy selector are trained and scored by Perpetual in Rust.
//!
//! Training gives back the model's JSON text and its manifest's JSON text;
//! the caller saves both. A [`PerpetualModel`] is loaded from the two and
//! refuses model bytes that do not hash to the manifest's `model_sha256`, or
//! a model that does not fit the manifest's features and labels. Features
//! and probabilities are model inputs and scores, never money.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use flinttrade_models::perpetual::{self, MAX_BUDGET, PERPETUAL_VERSION};
use flinttrade_models::{ModelError, TrainConfig};

fn refused(error: ModelError) -> PyErr {
    PyValueError::new_err(error.to_string())
}

/// Trains a classifier with Perpetual and answers `(model_json,
/// manifest_json)`.
///
/// `rows` are feature rows in `features` order and `classes` each row's
/// label as an index into `labels`. Training runs without the GIL.
///
/// Raises `ValueError` when the names, rows, classes or budget are not
/// valid, or Perpetual fails.
#[pyfunction]
#[pyo3(signature = (
    name, features, labels, rows, classes, *, budget = 0.5, seed = 0, threads = Some(1),
    iteration_limit = None, timeout_seconds = None
))]
#[allow(clippy::too_many_arguments)]
fn perpetual_train(
    py: Python<'_>,
    name: &str,
    features: Vec<String>,
    labels: Vec<String>,
    rows: Vec<Vec<f64>>,
    classes: Vec<usize>,
    budget: f32,
    seed: u64,
    threads: Option<usize>,
    iteration_limit: Option<usize>,
    timeout_seconds: Option<f32>,
) -> PyResult<(String, String)> {
    let config = TrainConfig {
        budget,
        seed,
        threads,
        iteration_limit,
        timeout_seconds,
    };
    let trained = py
        .detach(|| perpetual::train(name, &features, &labels, &rows, &classes, &config))
        .map_err(refused)?;
    let manifest = trained.manifest.to_json().map_err(refused)?;
    Ok((trained.model_json, manifest))
}

/// A Perpetual model loaded from its manifest and model bytes.
#[pyclass(module = "flinttrade_native._native", frozen)]
struct PerpetualModel {
    model: perpetual::PerpetualModel,
}

#[pymethods]
impl PerpetualModel {
    /// Loads and checks the model.
    ///
    /// Raises `ValueError` when the manifest is invalid, the bytes do not
    /// hash to its `model_sha256`, or the model does not fit it.
    #[new]
    fn new(py: Python<'_>, manifest_json: &str, model: &[u8]) -> PyResult<Self> {
        let model = py
            .detach(|| perpetual::PerpetualModel::load(manifest_json, model))
            .map_err(refused)?;
        Ok(Self { model })
    }

    /// Feature names, in the order `score` reads them.
    #[getter]
    fn features(&self) -> Vec<String> {
        self.model.features().to_vec()
    }

    /// Class labels, in the order of each row's probabilities.
    #[getter]
    fn labels(&self) -> Vec<String> {
        self.model.labels().to_vec()
    }

    /// The model file's SHA-256, as the manifest pins it.
    #[getter]
    fn model_sha256(&self) -> String {
        self.model.manifest().model_sha256.clone()
    }

    /// The manifest's model name.
    #[getter]
    fn name(&self) -> String {
        self.model.manifest().name.clone()
    }

    /// The fitting budget the model was trained with.
    #[getter]
    fn budget(&self) -> f32 {
        self.model.manifest().training.budget
    }

    /// One list of probabilities a row, in `labels` order.
    ///
    /// Raises `ValueError` for a row of the wrong width or with a value that
    /// is not finite.
    fn score(&self, py: Python<'_>, rows: Vec<Vec<f64>>) -> PyResult<Vec<Vec<f64>>> {
        let scored = py.detach(|| self.model.score(&rows)).map_err(refused)?;
        Ok(scored.into_iter().map(|row| row.probabilities).collect())
    }

    /// Each feature's share of the total split gain, in `features` order.
    fn feature_importance(&self) -> Vec<f64> {
        self.model.feature_importance()
    }
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("PERPETUAL_VERSION", PERPETUAL_VERSION)?;
    module.add("PERPETUAL_MAX_BUDGET", MAX_BUDGET)?;
    module.add_function(wrap_pyfunction!(perpetual_train, module)?)?;
    module.add_class::<PerpetualModel>()?;
    Ok(())
}
