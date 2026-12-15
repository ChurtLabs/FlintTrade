//! Bindings for `flinttrade_core::brokers::dhan_reads`: Dhan's account reads.
//!
//! The record crosses as tagged JSON text (`flinttrade_native.tagged`) and the
//! answer comes back the same way, as a dict in the field order the Python
//! read wrote (`DhanRead::fields`, and `TRADE_EVIDENCE_FIELDS` for a trade's
//! `broker_fields`), since a JSON object here loses its key order. An error raises `ValueError(code, detail)`,
//! where `detail` is JSON text: the refused `value` for a mapping refusal,
//! Dhan's `broker_code`, `broker_message` and raw `message` for a rejection,
//! the int tag's `id` for `int_text_limit`, and `{}` otherwise. The gateway
//! turns these into its own exceptions.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use serde_json::{Map, Value, json};

use flinttrade_core::brokers::dhan_reads::{DhanRead, ReadError, TRADE_EVIDENCE_FIELDS};

/// `{"$py": "dict", "items": [[key, value], ...]}` with the keys in `order`;
/// a key the order does not list (the vector tests check there is none)
/// follows the rest rather than being lost.
fn ordered(mut map: Map<String, Value>, order: &[&str]) -> Value {
    let mut items: Vec<Value> = order
        .iter()
        .filter_map(|&key| map.remove(key).map(|value| json!([key, value])))
        .collect();
    items.extend(map.into_iter().map(|(key, value)| json!([key, value])));
    json!({ "$py": "dict", "items": items })
}

fn answer(read: DhanRead, mut record: Map<String, Value>) -> Value {
    if let Some(Value::Object(evidence)) = record.remove("broker_fields") {
        record.insert(
            "broker_fields".to_owned(),
            ordered(evidence, TRADE_EVIDENCE_FIELDS),
        );
    }
    ordered(record, read.fields())
}

pub(crate) fn read_error(code: &str, detail: &Value) -> PyErr {
    PyValueError::new_err((code.to_owned(), detail.to_string()))
}

/// The JSON detail a read error crosses with (the Upstox and Groww reads
/// raise the same way).
pub(crate) fn detail(error: &ReadError) -> Value {
    match error {
        ReadError::Refused(refusal) => json!({ "value": refusal.value }),
        ReadError::Rejection {
            broker_code,
            broker_message,
            message,
        } => json!({
            "broker_code": broker_code,
            "broker_message": broker_message,
            "message": message,
        }),
        ReadError::IntText(id) | ReadError::Utf8(id) => json!({ "id": id }),
        ReadError::FloatOverflow(detail) => detail.clone(),
        ReadError::NewIntText(digits) => json!({ "digits": digits }),
        ReadError::Invalid
        | ReadError::Overflow
        | ReadError::Memory
        | ReadError::NoAttribute
        | ReadError::ApiError => {
            json!({})
        }
    }
}

/// Runs one Dhan read (`order`, `position`, `holding`, `trade` or `funds`)
/// on a tagged JSON record and answers the normalised record as tagged JSON.
///
/// Raises `ValueError(code, detail_json)` on any refusal; a record that is not
/// tagged JSON reads as `broker_read_response_invalid`.
#[pyfunction]
fn dhan_read(kind: &str, record: &str) -> PyResult<String> {
    let read = DhanRead::from_code(kind)
        .ok_or_else(|| PyValueError::new_err(format!("unknown Dhan read {kind:?}")))?;
    let value: Value = serde_json::from_str(record)
        .map_err(|_| read_error(ReadError::Invalid.code(), &json!({})))?;
    match read.read(&value) {
        Ok(record) => Ok(answer(read, record).to_string()),
        Err(error) => Err(read_error(error.code(), &detail(&error))),
    }
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(dhan_read, module)?)
}
