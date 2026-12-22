//! Python bindings for flinttrade-core, imported as `flinttrade_native._native`.
//!
//! Phase 1 of the migration plan moves FlintTrade's pure logic into
//! flinttrade-core and points the Python backend at it through this module, one
//! piece at a time. Values cross the boundary as codes, strings and plain
//! numbers so Python never depends on Rust types.
//!
//! No hand-written `unsafe` lives here: a source test in
//! packages/core/native fails if one appears.

mod automation;
mod chain;
mod chart;
mod data;
mod delta_reads;
mod dhan_reads;
mod feed;
mod groww_reads;
mod history;
mod history_store;
mod indicators;
mod indmoney_reads;
mod journal;
mod kotakneo_reads;
mod models;
mod options;
mod orders;
mod safety;
mod scan;
mod scan_alert;
mod schedule;
mod session;
mod to_py;
mod upstox_reads;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use flinttrade_core::Decimal;
use flinttrade_core::brokers::{Broker, BrokerMapError, wire};
use flinttrade_core::codes::{Exchange, OptionKind, OrderType, Product, Side, UnknownCode};
use flinttrade_core::instrument::contracts::{self, ContractLot, ContractRow};
use flinttrade_core::instrument::expiry::{self, ExpiryFormat};
use flinttrade_core::instrument::symbol::{self, ContractExpiry, ContractSymbol};
use flinttrade_core::instrument::{InstrumentError, Segment, SymbolStyle, index};
use time::Date;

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

fn instrument_error(error: InstrumentError) -> PyErr {
    PyValueError::new_err(error.to_string())
}

fn iso(date: Date) -> String {
    format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    )
}

fn day(text: &str) -> PyResult<Date> {
    expiry::parse_expiry(text, &[ExpiryFormat::Iso]).map_err(instrument_error)
}

fn decimal(text: &str) -> PyResult<Decimal> {
    text.trim()
        .parse()
        .map_err(|_| PyValueError::new_err(format!("invalid decimal {text:?}")))
}

/// `(underlying, expiry token, strike, "CE" or "PE")` for a canonical option
/// symbol such as `NIFTY28MAR2420800CE`, or `None`.
#[pyfunction]
fn parse_canonical_option(symbol: &str) -> Option<(String, String, String, &'static str)> {
    symbol::parse_canonical_option(symbol).map(|parsed| {
        (
            parsed.underlying,
            parsed.expiry_token,
            parsed.strike.map(symbol::strike_text).unwrap_or_default(),
            parsed.kind.code(),
        )
    })
}

/// `(underlying, expiry token)` for a canonical futures symbol such as
/// `NIFTY28MAR24FUT`, or `None`.
#[pyfunction]
fn parse_canonical_future(symbol: &str) -> Option<(String, String)> {
    symbol::parse_canonical_future(symbol).map(|parsed| (parsed.underlying, parsed.expiry_token))
}

type ParsedTuple = (
    &'static str,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn contract_tuple(
    kind: &'static str,
    underlying: String,
    contract: Option<ContractSymbol>,
) -> ParsedTuple {
    let Some(contract) = contract else {
        return (kind, underlying, None, None, None, None);
    };
    let (date, month) = match contract.expiry {
        ContractExpiry::Date(date) => (Some(iso(date)), None),
        ContractExpiry::Month { year, month } => {
            (None, Some(format!("{year:04}-{:02}", u8::from(month))))
        }
        ContractExpiry::Unresolved => (None, None),
    };
    (
        kind,
        underlying,
        Some(contract.expiry_token),
        date,
        month,
        contract.strike.map(symbol::strike_text),
    )
}

/// Reads `symbol` as listed on `exchange`, in `style` (`CANONICAL` or
/// `EXCHANGE`): `(kind, underlying, expiry token, expiry date, expiry month,
/// strike)`. NSE and BSE cash symbols are always equity (`EQ`).
///
/// Raises `ValueError` for an unknown code or a symbol that is not a
/// contract in that style.
#[pyfunction]
fn parse_symbol(exchange: &str, symbol: &str, style: &str) -> PyResult<ParsedTuple> {
    let exchange = Exchange::from_code(exchange).map_err(value_error)?;
    let style = SymbolStyle::from_code(style).map_err(value_error)?;
    let parsed = symbol::parse_symbol(exchange, symbol, style).map_err(instrument_error)?;
    Ok(contract_tuple(
        parsed.kind.code(),
        parsed.underlying,
        parsed.contract,
    ))
}

/// The class code (`equity`, `option`, `future`, `index`, `currency`,
/// `commodity`) of a bare symbol, read without its exchange.
#[pyfunction]
fn classify_symbol(symbol: &str) -> &'static str {
    symbol::classify_symbol(symbol).code()
}

/// An underlying or equity symbol in FlintTrade's spelling; index names and
/// aliases become their code.
#[pyfunction]
fn normalise_symbol(symbol: &str) -> String {
    symbol::normalise_symbol(symbol)
}

/// `(code, quote exchange, derivatives exchange or None)` for an index code or
/// alias, or `None`.
#[pyfunction]
fn resolve_index(name: &str) -> Option<(&'static str, &'static str, Option<&'static str>)> {
    index::resolve_index(name).map(|entry| {
        (
            entry.code,
            entry.exchange.code(),
            entry.derivatives.map(Exchange::code),
        )
    })
}

/// Every index code in the index table, sorted.
#[pyfunction]
fn index_codes() -> Vec<&'static str> {
    index::INDICES.iter().map(|entry| entry.code).collect()
}

/// Joins canonical option parts: underlying, expiry token, strike (a decimal
/// string) and `CE` or `PE`, upper-cased.
#[pyfunction]
fn format_option_symbol(
    underlying: &str,
    expiry: &str,
    strike: &str,
    kind: &str,
) -> PyResult<String> {
    let kind = OptionKind::from_code(&kind.to_uppercase()).map_err(value_error)?;
    Ok(symbol::format_option_symbol(
        underlying,
        expiry,
        decimal(strike)?,
        kind,
    ))
}

/// Joins canonical futures parts with `FUT`, upper-cased.
#[pyfunction]
fn format_future_symbol(underlying: &str, expiry: &str) -> String {
    symbol::format_future_symbol(underlying, expiry)
}

/// Reads an expiry in the allowed formats (`DDMMMYY`, `YYMMDD`, `ISO`), tried
/// in order, as an ISO date. Raises `ValueError` when none reads it.
#[pyfunction]
#[pyo3(signature = (value, formats = vec!["DDMMMYY".to_owned(), "YYMMDD".to_owned(), "ISO".to_owned()]))]
fn parse_expiry(value: &str, formats: Vec<String>) -> PyResult<String> {
    let formats = formats
        .iter()
        .map(|code| ExpiryFormat::from_code(code))
        .collect::<Result<Vec<_>, _>>()
        .map_err(value_error)?;
    expiry::parse_expiry(value, &formats)
        .map(iso)
        .map_err(instrument_error)
}

/// Writes an ISO date as `DDMMMYY`, such as `03JAN25`.
#[pyfunction]
fn format_expiry(date: &str) -> PyResult<String> {
    Ok(expiry::format_day_month_year(day(date)?))
}

/// The segment code (`EQ`, `FO`, `CD`, `COM`, `IDX`) of an exchange code,
/// ignoring case and surrounding spaces. Raises `ValueError` for an unknown
/// exchange or one in no segment.
#[pyfunction]
fn exchange_segment(exchange: &str) -> PyResult<&'static str> {
    let code = Exchange::from_code(&exchange.trim().to_uppercase()).map_err(value_error)?;
    Segment::of(code)
        .map(Segment::code)
        .ok_or_else(|| PyValueError::new_err(format!("no segment for exchange {exchange:?}")))
}

/// One master row: `(security id, underlying, ISO expiry or None, lot size,
/// class)`.
type RowTuple = (String, String, Option<String>, u64, String);
type ContractTuple = (Vec<String>, String, Option<String>, u64, String);

fn rows_from(rows: Vec<RowTuple>) -> PyResult<Vec<ContractRow>> {
    rows.into_iter()
        .map(|(security_id, underlying, expiry, lot_size, class)| {
            Ok(ContractRow {
                security_id,
                underlying,
                expiry: expiry.as_deref().map(day).transpose()?,
                lot_size,
                class,
            })
        })
        .collect()
}

fn reconciled(rows: Vec<RowTuple>) -> PyResult<Vec<ContractLot>> {
    contracts::reconcile_contracts(&rows_from(rows)?).map_err(instrument_error)
}

/// Reconciles master rows into one record per contract:
/// `(security ids, underlying, ISO expiry or None, lot size, class)`.
/// Raises `ValueError` when one contract carries two lot sizes.
#[pyfunction]
fn reconcile_contracts(rows: Vec<RowTuple>) -> PyResult<Vec<ContractTuple>> {
    Ok(reconciled(rows)?
        .into_iter()
        .map(|contract| {
            (
                contract.security_ids,
                contract.underlying,
                contract.expiry.map(iso),
                contract.lot_size,
                contract.class,
            )
        })
        .collect())
}

/// The lot size of the live contract with this token, as of an ISO date.
#[pyfunction]
fn contract_lot_size(rows: Vec<RowTuple>, security_id: &str, as_of: &str) -> PyResult<Option<u64>> {
    Ok(contracts::contract_lot_size(
        &reconciled(rows)?,
        security_id,
        day(as_of)?,
    ))
}

/// The near-month lot size of an underlying, as of an ISO date.
#[pyfunction]
fn near_month_lot_size(
    rows: Vec<RowTuple>,
    underlying: &str,
    as_of: &str,
) -> PyResult<Option<u64>> {
    Ok(contracts::near_month_lot_size(
        &reconciled(rows)?,
        underlying,
        day(as_of)?,
    ))
}

/// `(lot size, ISO expiry)` of each live dated contract of an underlying as
/// of an ISO date, futures only when it has any, soonest first.
#[pyfunction]
fn live_contracts(
    rows: Vec<RowTuple>,
    underlying: &str,
    as_of: &str,
) -> PyResult<Vec<(u64, String)>> {
    Ok(
        contracts::live_contracts(&reconciled(rows)?, underlying, day(as_of)?)
            .into_iter()
            .filter_map(|contract| {
                contract
                    .expiry
                    .map(|expiry| (contract.lot_size, iso(expiry)))
            })
            .collect(),
    )
}

/// `(lot size, ISO expiry)` of the last listed contract when every expired
/// contract of the underlying agrees, as of an ISO date.
#[pyfunction]
fn last_listed_lot(
    rows: Vec<RowTuple>,
    underlying: &str,
    as_of: &str,
) -> PyResult<Option<(u64, String)>> {
    Ok(
        contracts::last_listed_lot(&reconciled(rows)?, underlying, day(as_of)?)
            .map(|(lot, expiry)| (lot, iso(expiry))),
    )
}

#[pymodule]
fn _native(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("CORE_VERSION", env!("CARGO_PKG_VERSION"))?;
    module.add_function(wrap_pyfunction!(codes, module)?)?;
    module.add_function(wrap_pyfunction!(exchange_is_quote_only, module)?)?;
    module.add_function(wrap_pyfunction!(opposite_side, module)?)?;
    module.add_function(wrap_pyfunction!(broker_operations, module)?)?;
    module.add_function(wrap_pyfunction!(broker_map, module)?)?;
    for function in [
        wrap_pyfunction!(parse_canonical_option, module)?,
        wrap_pyfunction!(parse_canonical_future, module)?,
        wrap_pyfunction!(parse_symbol, module)?,
        wrap_pyfunction!(classify_symbol, module)?,
        wrap_pyfunction!(normalise_symbol, module)?,
        wrap_pyfunction!(resolve_index, module)?,
        wrap_pyfunction!(index_codes, module)?,
        wrap_pyfunction!(format_option_symbol, module)?,
        wrap_pyfunction!(format_future_symbol, module)?,
        wrap_pyfunction!(parse_expiry, module)?,
        wrap_pyfunction!(format_expiry, module)?,
        wrap_pyfunction!(exchange_segment, module)?,
        wrap_pyfunction!(reconcile_contracts, module)?,
        wrap_pyfunction!(contract_lot_size, module)?,
        wrap_pyfunction!(near_month_lot_size, module)?,
        wrap_pyfunction!(live_contracts, module)?,
        wrap_pyfunction!(last_listed_lot, module)?,
    ] {
        module.add_function(function)?;
    }
    automation::register(module)?;
    chain::register(module)?;
    chart::register(module)?;
    data::register(module)?;
    dhan_reads::register(module)?;
    feed::register(module)?;
    kotakneo_reads::register(module)?;
    upstox_reads::register(module)?;
    groww_reads::register(module)?;
    indmoney_reads::register(module)?;
    delta_reads::register(module)?;
    indicators::register(module)?;
    journal::register(module)?;
    models::register(module)?;
    options::register(module)?;
    orders::register(module)?;
    safety::register(module)?;
    scan::register(module)?;
    scan_alert::register(module)?;
    schedule::register(module)?;
    session::register(module)?;
    history::register(module)?;
    history_store::register(module)?;
    Ok(())
}
