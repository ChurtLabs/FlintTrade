//! Python bindings for flinttrade-core, imported as `flinttrade_native._native`.
//!
//! Phase 1 of the migration plan moves FlintTrade's pure logic into
//! flinttrade-core and points the Python backend at it through this module, one
//! piece at a time. Values cross the boundary as codes, strings and plain
//! numbers so Python never depends on Rust types.
//!
//! No hand-written `unsafe` lives here: a source test in
//! packages/core/native fails if one appears.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use flinttrade_core::brokers::{Broker, BrokerMapError, wire};
use flinttrade_core::codes::{Exchange, OptionKind, OrderType, Product, Side, UnknownCode};

fn value_error(error: UnknownCode) -> PyErr {
    PyValueError::new_err(format!("unknown {} code {:?}", error.kind, error.value))
}

fn all_codes<T: Copy>(all: &[T], code: fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(|&value| code(value)).collect()
}

/// Every stable code, by kind: `{"exchange": [...], "side": [...], ...}`.
#[pyfunction]
fn codes() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("exchange", all_codes(Exchange::ALL, Exchange::code)),
        ("side", all_codes(Side::ALL, Side::code)),
        ("order_type", all_codes(OrderType::ALL, OrderType::code)),
        ("product", all_codes(Product::ALL, Product::code)),
        ("option_kind", all_codes(OptionKind::ALL, OptionKind::code)),
    ]
}

/// Whether an exchange code names an index segment that can only be quoted.
///
/// Raises `ValueError` for an unknown code.
#[pyfunction]
fn exchange_is_quote_only(code: &str) -> PyResult<bool> {
    Exchange::from_code(code)
        .map(Exchange::is_quote_only)
        .map_err(value_error)
}

/// The opposite side's code: `BUY` for `SELL` and the other way round.
///
/// Raises `ValueError` for an unknown code.
#[pyfunction]
fn opposite_side(code: &str) -> PyResult<&'static str> {
    Side::from_code(code)
        .map(|side| side.opposite().code())
        .map_err(value_error)
}

fn broker_error(error: &BrokerMapError) -> PyErr {
    // args: (stable code, broker, refused value)
    PyValueError::new_err((error.code(), error.broker.code(), error.value.clone()))
}

fn known_broker(broker: &str) -> PyResult<Broker> {
    Broker::from_code(broker)
        .ok_or_else(|| PyValueError::new_err(("unknown_broker", broker.to_owned(), String::new())))
}

/// The brokers with field mappings, and each one's operations with their
/// argument counts.
#[pyfunction]
fn broker_operations() -> Vec<(&'static str, Vec<(&'static str, usize)>)> {
    wire::OPERATIONS
        .iter()
        .map(|(broker, ops)| (broker.code(), ops.to_vec()))
        .collect()
}

/// Runs one broker field mapping: `broker_map("dhan", "to_product", ["MIS"])`
/// answers `["INTRADAY"]`. Pairs answer two strings; "none" is `""`.
///
/// Raises `ValueError` whose args are `(code, broker, value)` when the mapping
/// refuses the value, with a stable code such as `unknown_status`.
#[pyfunction]
fn broker_map(broker: &str, op: &str, args: Vec<String>) -> PyResult<Vec<String>> {
    let broker = known_broker(broker)?;
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    wire::call(broker, op, &args).map_err(|error| broker_error(&error))
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("CORE_VERSION", env!("CARGO_PKG_VERSION"))?;
    module.add_function(wrap_pyfunction!(codes, module)?)?;
    module.add_function(wrap_pyfunction!(exchange_is_quote_only, module)?)?;
    module.add_function(wrap_pyfunction!(opposite_side, module)?)?;
    module.add_function(wrap_pyfunction!(broker_operations, module)?)?;
    module.add_function(wrap_pyfunction!(broker_map, module)?)?;
    Ok(())
}
