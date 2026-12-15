//! Bindings for `flinttrade_core::brokers::upstox_reads`: Upstox's account
//! reads.
//!
//! The record crosses as tagged JSON text (`flinttrade_native.tagged`) and the
//! answer comes back the same way; its dicts are `dict` tags in the order the
//! Python read wrote their keys. An error raises `ValueError(code, detail)`,
//! where `detail` is JSON text as the Dhan reads write it (the refused
//! `value`, an object's `id`, a digit count, or `{}`). The gateway turns these
//! into its own exceptions.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde_json::{Value, json};

use flinttrade_core::brokers::upstox_reads::{ReadError, UpstoxRead};

use crate::dhan_reads::{detail, read_error};

/// Runs one Upstox read (`order`, `position`, `holding`, `trade`, `margin`,
/// `funds` or `trade_history`) on a tagged JSON record and answers the
/// normalised value as tagged JSON.
///
/// Raises `ValueError(code, detail_json)` on any refusal; a record that is not
/// tagged JSON reads as `broker_read_response_invalid`.
#[pyfunction]
fn upstox_read(kind: &str, record: &str) -> PyResult<String> {
    let read = UpstoxRead::from_code(kind)
        .ok_or_else(|| PyValueError::new_err(format!("unknown Upstox read {kind:?}")))?;
    let value: Value = serde_json::from_str(record)
        .map_err(|_| read_error(ReadError::Invalid.code(), &json!({})))?;
    read.read(&value)
        .map(|answer| answer.to_string())
        .map_err(|error| read_error(error.code(), &detail(&error)))
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(upstox_read, module)?)
}
