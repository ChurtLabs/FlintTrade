//! Bindings for `flinttrade_core::brokers::kotakneo_reads`: Kotak Neo's
//! account reads.
//!
//! The record crosses as tagged JSON text (`flinttrade_native.tagged`) and the
//! answer comes back the same way; its dicts are `dict` tags in the order the
//! Python read wrote their keys. A trade's record is the list `[row,
//! order_evidence, expected_account_id]`. An error raises
//! `ValueError(code, "{}")`; the gateway turns it into its own exception.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde_json::Value;

use flinttrade_core::brokers::kotakneo_reads::{KotakNeoRead, ReadError};

fn read_error(code: &str) -> PyErr {
    PyValueError::new_err((code.to_owned(), "{}".to_owned()))
}

/// Runs one Kotak Neo read (`order`, `order_history`, `trade`, `position`,
/// `holding` or `margin`) on a tagged JSON record and answers the normalised
/// value as tagged JSON.
///
/// Raises `ValueError(code, "{}")` on any refusal; a record that is not
/// tagged JSON reads as `broker_read_response_invalid`.
#[pyfunction]
fn kotakneo_read(kind: &str, record: &str) -> PyResult<String> {
    let read = KotakNeoRead::from_code(kind)
        .ok_or_else(|| PyValueError::new_err(format!("unknown Kotak Neo read {kind:?}")))?;
    let value: Value =
        serde_json::from_str(record).map_err(|_| read_error(ReadError::Invalid.code()))?;
    read.read(&value)
        .map(|answer| answer.to_string())
        .map_err(|error| read_error(error.code()))
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(kotakneo_read, module)?)
}
