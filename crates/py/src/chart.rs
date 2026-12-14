//! Bindings for `flinttrade_core::chart` and `flinttrade_core::link`: the
//! chart data contracts and the link-bus shapes.
//!
//! Payloads cross as JSON text. `chart_parse` and `link_parse` read a payload
//! as a named contract and write it back the way Rust writes it, raising
//! `ValueError` whose message starts with the stable fault code;
//! `chart_validate` answers `"ok"` or the fault code.

use std::str::FromStr;

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use flinttrade_core::Decimal;
use flinttrade_core::chart::bar::{self, Bar, IndicatorBar};
use flinttrade_core::chart::drawing::{self, Drawing, DrawingKind, LineStyle};
use flinttrade_core::chart::indicator::{
    self, ComputeRequest, ComputeResponse, IndicatorOutput, SeriesRole,
};
use flinttrade_core::chart::layout::{Preferences, ViewState};
use flinttrade_core::chart::oi::{OiLean, OiProfile, overlay_bar};
use flinttrade_core::codes::Exchange;
use flinttrade_core::contract::{self, ContractError, Fault};
use flinttrade_core::link::{
    self, Channel, Context, ContextType, InstrumentContext, Intent, IntentRequest, IntentTarget,
    PositionContext,
};

const OK: &str = "ok";

fn error(error: &ContractError) -> PyErr {
    PyValueError::new_err(format!("{} at {}", error.fault.code(), error.at))
}

fn fault(fault: Fault) -> PyErr {
    PyValueError::new_err(fault.code())
}

fn round_trip<T>(text: &str) -> PyResult<String>
where
    T: serde::de::DeserializeOwned + serde::Serialize,
{
    contract::parse::<T>(text)
        .map(|value| contract::to_json(&value))
        .map_err(|e| error(&e))
}

const CHART_CONTRACTS: &[&str] = &[
    "bar",
    "bars",
    "indicator_bars",
    "indicator_request",
    "indicator_response",
    "indicator_output",
    "oi_profile",
    "drawing",
    "drawing_set",
    "view_state",
    "preferences",
];

const LINK_CONTRACTS: &[&str] = &["instrument", "position", "context", "intent_request"];

/// Reads `text` as the chart contract `contract` and writes it back.
///
/// Contracts: `bar`, `bars`, `indicator_bars`, `indicator_request`,
/// `indicator_response`, `indicator_output`, `oi_profile`, `drawing`,
/// `drawing_set` (a bare array reads as version 1), `view_state` and
/// `preferences`. Raises `ValueError` starting with the fault code.
#[pyfunction]
fn chart_parse(contract: &str, text: &str) -> PyResult<String> {
    match contract {
        "bar" => round_trip::<Bar>(text),
        "bars" => round_trip::<Vec<Bar>>(text),
        "indicator_bars" => round_trip::<Vec<IndicatorBar>>(text),
        "indicator_request" => round_trip::<ComputeRequest>(text),
        "indicator_response" => round_trip::<ComputeResponse>(text),
        "indicator_output" => round_trip::<IndicatorOutput>(text),
        "oi_profile" => round_trip::<OiProfile>(text),
        "drawing" => round_trip::<Drawing>(text),
        "drawing_set" => drawing::parse_set(text)
            .map(|set| contract::to_json(&set))
            .map_err(|e| error(&e)),
        "view_state" => round_trip::<ViewState>(text),
        "preferences" => round_trip::<Preferences>(text),
        other => Err(PyValueError::new_err(format!(
            "unknown chart contract {other:?}"
        ))),
    }
}

fn verdict(result: Result<(), ContractError>) -> &'static str {
    result.err().map_or(OK, |e| e.fault.code())
}

fn parsed<T: serde::de::DeserializeOwned>(
    text: &str,
    check: impl FnOnce(T) -> Result<(), ContractError>,
) -> &'static str {
    verdict(contract::parse::<T>(text).and_then(check))
}

/// Reads `text` as the chart contract `contract` and checks its rules:
/// `"ok"` or the stable fault code.
///
/// Checked contracts: `bars`, `indicator_bars`, `oi_profile`, `drawing`,
/// `drawing_set` and `view_state`; the others are only read.
/// `indicator_response` takes `{"request": ..., "response": ...}`.
#[pyfunction]
fn chart_validate(contract: &str, text: &str) -> PyResult<&'static str> {
    Ok(match contract {
        "bars" => parsed::<Vec<Bar>>(text, |bars| bar::validate_series(&bars)),
        "indicator_bars" => {
            parsed::<Vec<IndicatorBar>>(text, |bars| bar::validate_indicator_bars(&bars))
        }
        "indicator_response" => {
            #[derive(serde::Deserialize)]
            struct Pair {
                request: ComputeRequest,
                response: ComputeResponse,
            }
            parsed::<Pair>(text, |pair| {
                indicator::validate_response(&pair.request, &pair.response)
            })
        }
        "oi_profile" => parsed::<OiProfile>(text, |profile| profile.validate()),
        "drawing" => parsed::<Drawing>(text, |d| {
            drawing::validate(&d).map_err(|f| ContractError::new(f, ""))
        }),
        "drawing_set" => {
            verdict(drawing::parse_set(text).and_then(|set| drawing::validate_set(&set)))
        }
        "view_state" => parsed::<ViewState>(text, |view| view.validate()),
        "bar" => parsed::<Bar>(text, |_| Ok(())),
        "indicator_request" => parsed::<ComputeRequest>(text, |_| Ok(())),
        "indicator_output" => parsed::<IndicatorOutput>(text, |_| Ok(())),
        "preferences" => parsed::<Preferences>(text, |_| Ok(())),
        other => {
            return Err(PyValueError::new_err(format!(
                "unknown chart contract {other:?}"
            )));
        }
    })
}

/// Reads stored drawings the way the terminal does.
///
/// Returns `(envelope_json, refused_code_or_None, [(index, fault_code)...])`.
#[pyfunction]
fn chart_normalise_drawings(
    text: &str,
) -> (String, Option<&'static str>, Vec<(usize, &'static str)>) {
    let out = drawing::normalise(text);
    (
        contract::to_json(&out.set),
        out.refused.map(Fault::code),
        out.dropped
            .into_iter()
            .map(|(index, fault)| (index, fault.code()))
            .collect(),
    )
}

fn decimal(value: &Bound<'_, PyAny>) -> PyResult<Decimal> {
    let text = value.str()?.to_cow()?.trim().to_owned();
    Decimal::from_str(&text)
        .or_else(|_| Decimal::from_scientific(&text))
        .map_err(|_| fault(Fault::NumberOutOfRange))
}

/// The OI overlay's histogram bar: `(time, value_percent, lean_code)`, or
/// `None` when both totals are zero or less.
#[pyfunction]
fn chart_oi_overlay_bar(
    time: i64,
    total_ce_oi: &Bound<'_, PyAny>,
    total_pe_oi: &Bound<'_, PyAny>,
) -> PyResult<Option<(i64, f64, &'static str)>> {
    Ok(
        overlay_bar(time, decimal(total_ce_oi)?, decimal(total_pe_oi)?)
            .map(|bar| (bar.time, bar.value, bar.lean.code())),
    )
}

/// A drawing kind's default style as JSON.
#[pyfunction]
fn chart_default_style(kind: &str) -> PyResult<String> {
    DrawingKind::from_code(kind)
        .map(|kind| contract::to_json(&kind.default_style()))
        .ok_or_else(|| fault(Fault::UnknownDrawingKind))
}

fn codes_of<T: Copy>(all: &[T], code: fn(T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(|&value| code(value)).collect()
}

/// Every stable code of the chart and link contracts, by kind.
#[pyfunction]
fn chart_codes() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        ("fault", codes_of(Fault::ALL, Fault::code)),
        (
            "drawing_kind",
            codes_of(DrawingKind::ALL, DrawingKind::code),
        ),
        ("line_style", codes_of(LineStyle::ALL, LineStyle::code)),
        ("series_role", codes_of(SeriesRole::ALL, SeriesRole::code)),
        (
            "series_role_style",
            SeriesRole::ALL
                .iter()
                .map(|role| role.style().code())
                .collect(),
        ),
        (
            "oi_lean",
            vec![OiLean::CallHeavy.code(), OiLean::PutHeavy.code()],
        ),
        ("link_channel", codes_of(Channel::ALL, Channel::code)),
        ("link_intent", codes_of(Intent::ALL, Intent::code)),
        (
            "link_intent_target",
            codes_of(IntentTarget::ALL, IntentTarget::code),
        ),
        (
            "link_context_type",
            codes_of(ContextType::ALL, ContextType::code),
        ),
        ("chart_contract", CHART_CONTRACTS.to_vec()),
        ("link_contract", LINK_CONTRACTS.to_vec()),
    ]
}

/// Reads `text` as the link contract `contract` and writes it back.
///
/// Contracts: `instrument`, `position`, `context` (either) and
/// `intent_request`. Raises `ValueError` starting with the fault code.
#[pyfunction]
fn link_parse(contract: &str, text: &str) -> PyResult<String> {
    match contract {
        "instrument" => round_trip::<InstrumentContext>(text),
        "position" => round_trip::<PositionContext>(text),
        "context" => round_trip::<Context>(text),
        "intent_request" => round_trip::<IntentRequest>(text),
        other => Err(PyValueError::new_err(format!(
            "unknown link contract {other:?}"
        ))),
    }
}

/// The channel a panel joins from its `channel` setting: `None` for no
/// channel. Raises `ValueError("unknown_channel")` for an unknown value.
#[pyfunction]
#[pyo3(signature = (setting=None))]
fn link_membership(setting: Option<&str>) -> PyResult<Option<&'static str>> {
    link::membership(setting)
        .map(|channel| channel.map(Channel::code))
        .map_err(fault)
}

/// A channel's colour as `(r, g, b)`.
#[pyfunction]
fn link_channel_rgb(code: &str) -> PyResult<(u8, u8, u8)> {
    Channel::from_code(code)
        .map(|channel| {
            let rgb = channel.rgb();
            (rgb.r, rgb.g, rgb.b)
        })
        .ok_or_else(|| fault(Fault::UnknownChannel))
}

/// The panel an intent opens.
#[pyfunction]
fn link_intent_target(code: &str) -> PyResult<&'static str> {
    Intent::from_code(code)
        .map(|intent| intent.target().code())
        .ok_or_else(|| fault(Fault::UnknownIntent))
}

/// The `fdc3.instrument` context for a symbol, as JSON.
#[pyfunction]
fn link_instrument_context(symbol: &str, exchange: &str) -> PyResult<String> {
    let exchange = Exchange::from_code(exchange).map_err(|_| fault(Fault::UnknownExchange))?;
    Ok(contract::to_json(&link::instrument_context(
        symbol, exchange,
    )))
}

/// The `(symbol, exchange)` a JSON context names. Raises `ValueError` with
/// the fault code when it names none.
#[pyfunction]
fn link_instrument_from_context(text: &str) -> PyResult<(String, &'static str)> {
    let value: serde_json::Value = contract::parse(text).map_err(|e| error(&e))?;
    link::instrument_from_context(&value)
        .map(|(symbol, exchange)| (symbol, exchange.code()))
        .map_err(fault)
}

pub fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("CHART_DRAWINGS_VERSION", drawing::DRAWINGS_VERSION)?;
    module.add("CHART_INDICATOR_MAX_BARS", indicator::MAX_BARS)?;
    module.add_function(wrap_pyfunction!(chart_codes, module)?)?;
    module.add_function(wrap_pyfunction!(chart_parse, module)?)?;
    module.add_function(wrap_pyfunction!(chart_validate, module)?)?;
    module.add_function(wrap_pyfunction!(chart_normalise_drawings, module)?)?;
    module.add_function(wrap_pyfunction!(chart_oi_overlay_bar, module)?)?;
    module.add_function(wrap_pyfunction!(chart_default_style, module)?)?;
    module.add_function(wrap_pyfunction!(link_parse, module)?)?;
    module.add_function(wrap_pyfunction!(link_membership, module)?)?;
    module.add_function(wrap_pyfunction!(link_channel_rgb, module)?)?;
    module.add_function(wrap_pyfunction!(link_intent_target, module)?)?;
    module.add_function(wrap_pyfunction!(link_instrument_context, module)?)?;
    module.add_function(wrap_pyfunction!(link_instrument_from_context, module)?)?;
    Ok(())
}
