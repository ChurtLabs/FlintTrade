//! Bindings for `flinttrade_core::safety::shadow`: the Rust order check the
//! engine's observe-only shadow runs beside the Python's own.
//!
//! The request crosses as JSON text (money as JSON numbers, read through
//! their shortest text, or decimal text) and the answer comes back as a
//! dict of codes. Nothing here admits, refuses or changes an order.
//!
//! [`safety_order_limits`] reads the limits the user set
//! (`order_limits.sqlite`) for the engine's daily-loss exit.

use std::path::PathBuf;

use pyo3::exceptions::{PyOSError, PyValueError};
use pyo3::prelude::*;

use flinttrade_core::safety::shadow;
use flinttrade_core::session::Calendar;
use flinttrade_store::order_limits::OrderLimitsDb;

use crate::session::SessionCalendar;
use crate::to_py::to_py;

/// Runs the five layers (L5, L4, L1, L2, L3) on one shadow request and
/// answers `{"passed", "results": [{"layer", "passed", "code"}],
/// "refusal", "input_error", "daily_effect": {"freeze", "latch"}}`.
///
/// `calendar` is the loaded holiday calendar; none means weekends only.
///
/// Raises `ValueError` whose args are `(code,)` when the request cannot be
/// read: `malformed_request`, `config_refused`, `invalid_instant` or
/// `invalid_expiry_date`.
#[pyfunction]
#[pyo3(signature = (request, calendar=None))]
fn safety_check_order<'py>(
    py: Python<'py>,
    request: &str,
    calendar: Option<PyRef<'py, SessionCalendar>>,
) -> PyResult<Bound<'py, PyAny>> {
    let refused = |error: shadow::RequestError| PyValueError::new_err((error.code(),));
    let request = shadow::parse(request).map_err(refused)?;
    let empty = Calendar::default();
    let calendar = calendar
        .as_deref()
        .map_or(&empty, SessionCalendar::calendar);
    let answer = shadow::run(&request, calendar).map_err(refused)?;
    to_py(py, &answer)
}

/// The order limits in force at `path` (`order_limits.sqlite`), named as
/// `GET /api/v1/safety/limits` names them; the starting limits when none was
/// ever changed.
///
/// Raises `OSError` when the file cannot be opened or a saved limit does not
/// read.
#[pyfunction]
fn safety_order_limits(py: Python<'_>, path: PathBuf) -> PyResult<Bound<'_, PyAny>> {
    let saved = OrderLimitsDb::open(&path)
        .and_then(|db| db.limits())
        .map_err(|error| PyOSError::new_err(error.to_string()))?;
    to_py(py, &saved.limits.to_json())
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(safety_order_limits, module)?)?;
    module.add_function(wrap_pyfunction!(safety_check_order, module)?)?;
    Ok(())
}
