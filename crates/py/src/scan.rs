//! Bindings for `flinttrade_core::scan`: the screener's scan conditions.
//!
//! Bars cross as five float columns that Python read with `float()`. A
//! condition crosses as `(indicator, operator, value, params)`: the value is a
//! float or a `(low, high)` pair, and each parameter is read here with Python's
//! own `int(params.get(key, default))` or `float(...)`, in the order the
//! scanner read it, so a parameter that does not read raises what it raised
//! before. A whole-number parameter must fit 64 bits (`OverflowError`
//! otherwise; the `scan-params-64-bit` register row). Where a figure raised
//! in Python the same exception class comes back; the evaluation answers
//! each condition's result or its exception, and the caller decides whether to
//! raise it.

use pyo3::exceptions::{PyIndexError, PyTypeError, PyValueError, PyZeroDivisionError};
use pyo3::prelude::*;
use pyo3::types::{PyBool, PyBytes, PyList, PyString, PyTuple};

use flinttrade_core::scan::condition::{self, Condition, Indicator, Operator, Threshold};
use flinttrade_core::scan::evaluate::{self, Bars, Params, Stop};
use flinttrade_core::scan::{Raise, figures, rank};

fn raise_err(raise: Raise) -> PyErr {
    match raise {
        Raise::ZeroDivision => PyZeroDivisionError::new_err("float division by zero"),
        Raise::Index => PyIndexError::new_err("index out of bounds for the series"),
        Raise::Value => {
            PyValueError::new_err("zero-size array to reduction operation which has no identity")
        }
        Raise::Type => PyTypeError::new_err(
            "the scan threshold is a pair where one number was wanted, or one number where a pair was wanted",
        ),
    }
}

/// The indicator codes and the operator codes, in the scanner's order.
#[pyfunction]
fn scan_codes() -> (Vec<&'static str>, Vec<&'static str>) {
    (
        Indicator::ALL.iter().map(|i| i.code()).collect(),
        Operator::ALL.iter().map(|o| o.code()).collect(),
    )
}

/// The check a scan condition gets when it is made: `None`, or the fault code
/// (`unknown_indicator`, `unknown_operator`, `between_needs_pair`). A code
/// that is not text reads as unknown.
#[pyfunction]
fn scan_check(
    indicator: &Bound<'_, PyAny>,
    operator: &Bound<'_, PyAny>,
    is_pair: bool,
) -> Option<&'static str> {
    let text = |v: &Bound<'_, PyAny>| -> Option<String> {
        v.cast::<PyString>()
            .ok()
            .and_then(|s| s.to_str().ok().map(str::to_owned))
    };
    let (i, o) = (text(indicator), text(operator));
    condition::check(i.as_deref(), o.as_deref(), is_pair)
        .err()
        .map(condition::CheckFault::code)
}

/// The scanner's RSI for the last bar.
#[pyfunction]
fn scan_rsi(closes: Vec<f64>, period: i64) -> PyResult<f64> {
    figures::rsi(&closes, period).map_err(raise_err)
}

/// The scanner's EMA line.
#[pyfunction]
fn scan_ema(values: Vec<f64>, period: i64) -> PyResult<Vec<f64>> {
    figures::ema(&values, period).map_err(raise_err)
}

/// The scanner's MACD: `(macd_now, signal_now, macd_prev, signal_prev)`.
#[pyfunction]
fn scan_macd(
    closes: Vec<f64>,
    fast: i64,
    slow: i64,
    signal: i64,
) -> PyResult<(f64, f64, f64, f64)> {
    let m = figures::macd(&closes, fast, slow, signal).map_err(raise_err)?;
    Ok((m.line, m.signal, m.line_before, m.signal_before))
}

/// The scanner's ATR for the last bar.
#[pyfunction]
fn scan_atr(highs: Vec<f64>, lows: Vec<f64>, closes: Vec<f64>, period: i64) -> PyResult<f64> {
    figures::atr(&highs, &lows, &closes, period).map_err(raise_err)
}

/// The scanner's Bollinger width.
#[pyfunction]
#[pyo3(signature = (closes, period, num_std = 2.0))]
fn scan_bollinger_width(closes: Vec<f64>, period: i64, num_std: f64) -> f64 {
    figures::bollinger_width(&closes, period, num_std)
}

/// A condition's parameters, read with Python's own `int()` and `float()`.
struct PyParams<'py> {
    params: Bound<'py, PyAny>,
    int: Bound<'py, PyAny>,
    float: Bound<'py, PyAny>,
}

impl Params for PyParams<'_> {
    type Error = PyErr;

    fn int(&mut self, key: &'static str, default: i64) -> PyResult<i64> {
        let value = self.params.call_method1("get", (key, default))?;
        self.int.call1((value,))?.extract()
    }

    fn float(&mut self, key: &'static str, default: f64) -> PyResult<f64> {
        let value = self.params.call_method1("get", (key, default))?;
        self.float.call1((value,))?.extract()
    }
}

/// `float()` of a value.
fn to_float(float: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<f64> {
    float.call1((value,))?.extract()
}

/// A condition's threshold: a pair for a tuple or list of two, else one
/// number.
fn threshold(float: &Bound<'_, PyAny>, value: &Bound<'_, PyAny>) -> PyResult<Threshold> {
    if value.is_instance_of::<PyTuple>() || value.is_instance_of::<PyList>() {
        if value.len()? != 2 {
            return Err(PyTypeError::new_err(
                "a scan threshold pair needs exactly two numbers",
            ));
        }
        let lo = to_float(float, &value.get_item(0)?)?;
        let hi = to_float(float, &value.get_item(1)?)?;
        return Ok(Threshold::Pair(lo, hi));
    }
    Ok(Threshold::One(to_float(float, value)?))
}

/// One condition on the bars: `Ok(held)`, or the exception it stands for.
fn evaluate_one<'py>(
    py: Python<'py>,
    item: &Bound<'py, PyAny>,
    bars: &Bars<'_>,
) -> PyResult<PyResult<bool>> {
    let builtins = py.import("builtins")?;
    let (indicator, operator, value, params): (
        Bound<'py, PyAny>,
        Bound<'py, PyAny>,
        Bound<'py, PyAny>,
        Bound<'py, PyAny>,
    ) = item.extract()?;
    let code = |v: &Bound<'py, PyAny>| -> Option<String> {
        v.cast::<PyString>()
            .ok()
            .and_then(|s| s.to_str().ok().map(str::to_owned))
    };
    // A condition made without the model's check: one the scanner never
    // knew answered False.
    let (Some(indicator), Some(operator)) = (
        code(&indicator).as_deref().and_then(Indicator::from_code),
        code(&operator).as_deref().and_then(Operator::from_code),
    ) else {
        return Ok(Ok(false));
    };
    if bars.close.is_empty() {
        return Ok(Ok(false));
    }
    let float = builtins.getattr("float")?;
    let threshold = match threshold(&float, &value) {
        Ok(t) => t,
        Err(err) => return Ok(Err(err)),
    };
    let condition = Condition {
        indicator,
        operator,
        threshold,
    };
    let mut reader = PyParams {
        params,
        int: builtins.getattr("int")?,
        float,
    };
    Ok(
        evaluate::evaluate(&condition, bars, &mut reader).map_err(|stop| match stop {
            Stop::Raise(raise) => raise_err(raise),
            Stop::Param(err) => err,
        }),
    )
}

/// Each condition on the bars, in order: `True`/`False`, or the exception
/// instance it raised. Conditions are `(indicator, operator, value, params)`.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
fn scan_evaluate<'py>(
    py: Python<'py>,
    conditions: Vec<Bound<'py, PyAny>>,
    open: Vec<f64>,
    high: Vec<f64>,
    low: Vec<f64>,
    close: Vec<f64>,
    volume: Vec<f64>,
) -> PyResult<Vec<Bound<'py, PyAny>>> {
    let n = close.len();
    if [open.len(), high.len(), low.len(), volume.len()]
        .iter()
        .any(|&l| l != n)
    {
        return Err(PyValueError::new_err("the bar columns differ in length"));
    }
    let bars = Bars {
        open: &open,
        high: &high,
        low: &low,
        close: &close,
        volume: &volume,
    };
    conditions
        .iter()
        .map(|item| {
            Ok(match evaluate_one(py, item, &bars)? {
                Ok(held) => PyBool::new(py, held).to_owned().into_any(),
                Err(err) => err.into_value(py).into_bound(py).into_any(),
            })
        })
        .collect()
}

/// `evaluate_conditions`' combination: `(matched, positions held, score)`.
#[pyfunction]
fn scan_combine(held: Vec<bool>) -> (bool, Vec<usize>, f64) {
    let c = evaluate::combine(&held);
    (c.matched, c.held, c.score)
}

/// A symbol's code points, as Python compares text (an unpaired surrogate
/// included).
fn code_points(symbol: &Bound<'_, PyString>) -> PyResult<Vec<u32>> {
    if let Ok(text) = symbol.to_str() {
        return Ok(text.chars().map(u32::from).collect());
    }
    let encoded = symbol.call_method1("encode", ("utf-32-le", "surrogatepass"))?;
    let bytes = encoded.cast::<PyBytes>()?.as_bytes();
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect())
}

/// Matched symbols rounded and ordered as `MarketScanner.scan` reported them.
/// Each hit is `(symbol, last_close, close_before | None, score)`; the answer
/// is `(position, ltp, change_pct, score)` in report order.
#[pyfunction]
fn scan_rank(
    hits: Vec<(Bound<'_, PyString>, f64, Option<f64>, f64)>,
) -> PyResult<Vec<(usize, f64, f64, f64)>> {
    let rows: Vec<rank::Row> = hits
        .iter()
        .map(|(_, last_close, close_before, score)| {
            rank::row(rank::Hit {
                last_close: *last_close,
                close_before: *close_before,
                score: *score,
            })
        })
        .collect();
    let keys = hits
        .iter()
        .zip(&rows)
        .map(|((symbol, ..), row)| Ok((row.score, code_points(symbol)?)))
        .collect::<PyResult<Vec<_>>>()?;
    Ok(rank::order(&keys)
        .into_iter()
        .map(|i| (i, rows[i].ltp, rows[i].change_pct, rows[i].score))
        .collect())
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    for function in [
        wrap_pyfunction!(scan_codes, module)?,
        wrap_pyfunction!(scan_check, module)?,
        wrap_pyfunction!(scan_rsi, module)?,
        wrap_pyfunction!(scan_ema, module)?,
        wrap_pyfunction!(scan_macd, module)?,
        wrap_pyfunction!(scan_atr, module)?,
        wrap_pyfunction!(scan_bollinger_width, module)?,
        wrap_pyfunction!(scan_evaluate, module)?,
        wrap_pyfunction!(scan_combine, module)?,
        wrap_pyfunction!(scan_rank, module)?,
    ] {
        module.add_function(function)?;
    }
    Ok(())
}
