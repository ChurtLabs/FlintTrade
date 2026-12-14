//! Bindings for `flinttrade_core::indicators`: technical indicators over
//! bar series, pivot levels, and one-bar-at-a-time states for live feeds.
//!
//! Series cross as lists of floats (NaN where there is too little history)
//! or of bools; parameters as keyword numbers named as in the indicator
//! package. A refusal raises `ValueError` whose only argument is the stable
//! code (`bad_period`, `too_short`, `length_mismatch`, `non_positive_price`,
//! `bad_parameter`).

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use flinttrade_core::indicators::average::{Ema, Sma};
use flinttrade_core::indicators::catalogue::{self, Bars, CODES, Params, STREAM_CODES, Series};
use flinttrade_core::indicators::momentum::{Macd, Rsi};
use flinttrade_core::indicators::pivots::{self, PivotMethod};
use flinttrade_core::indicators::volatility::{Atr, BollingerBands};
use flinttrade_core::indicators::volume::{self, Vwap};
use flinttrade_core::indicators::{IndicatorError, IndicatorResult};

fn error(error: IndicatorError) -> PyErr {
    PyValueError::new_err(error.code())
}

fn checked<T>(result: IndicatorResult<T>) -> PyResult<T> {
    result.map_err(error)
}

/// Computes indicator `code` and returns its outputs by name, in a fixed
/// order: `{"values": [...]}` or, say, `{"upper": [...], "middle": [...],
/// "lower": [...]}`. `stream=True` runs the one-bar-at-a-time state instead
/// (same numbers; only for the codes in `indicator_codes()[1]`).
#[pyfunction]
#[pyo3(signature = (code, close, high=None, low=None, volume=None, anchors=None, stream=false, **params))]
#[allow(clippy::too_many_arguments)]
fn indicator<'py>(
    py: Python<'py>,
    code: &str,
    close: Vec<f64>,
    high: Option<Vec<f64>>,
    low: Option<Vec<f64>>,
    volume: Option<Vec<f64>>,
    anchors: Option<Vec<bool>>,
    stream: bool,
    params: Option<&Bound<'py, PyDict>>,
) -> PyResult<Bound<'py, PyDict>> {
    let mut named: Vec<(String, f64)> = Vec::new();
    if let Some(params) = params {
        for (key, value) in params.iter() {
            let key: String = key.extract()?;
            let value: f64 = value
                .extract()
                .map_err(|_| PyValueError::new_err("bad_parameter"))?;
            named.push((key, value));
        }
    }
    let pairs: Vec<(&str, f64)> = named.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let (high, low, volume) = (
        high.unwrap_or_default(),
        low.unwrap_or_default(),
        volume.unwrap_or_default(),
    );
    let bars = Bars {
        open: &close,
        high: &high,
        low: &low,
        close: &close,
        volume: &volume,
        anchors: anchors.as_deref(),
    };
    let outputs = py.detach(|| {
        if stream {
            catalogue::stream(code, &bars, Params(&pairs))
        } else {
            catalogue::compute(code, &bars, Params(&pairs))
        }
    });
    let dict = PyDict::new(py);
    for (name, series) in checked(outputs)? {
        match series {
            Series::Values(values) => dict.set_item(name, values)?,
            Series::Flags(flags) => dict.set_item(name, flags)?,
        }
    }
    Ok(dict)
}

/// The indicator codes: every code, and those that also run one bar at a time.
#[pyfunction]
fn indicator_codes() -> (Vec<&'static str>, Vec<&'static str>) {
    (CODES.to_vec(), STREAM_CODES.to_vec())
}

/// Pivot levels of one bar (usually the previous day), unrounded:
/// `{"method", "pivot", "r1", "r2", "r3", "r4", "s1", "s2", "s3", "s4"}`,
/// with `r4`/`s4` `None` except for Camarilla.
#[pyfunction]
#[pyo3(signature = (high, low, close, open=None, method="standard"))]
fn pivot_levels<'py>(
    py: Python<'py>,
    high: f64,
    low: f64,
    close: f64,
    open: Option<f64>,
    method: &str,
) -> PyResult<Bound<'py, PyDict>> {
    let method = checked(PivotMethod::from_code(method))?;
    let levels = checked(pivots::pivot_levels(high, low, close, open, method))?;
    let dict = PyDict::new(py);
    dict.set_item("method", levels.method.code())?;
    dict.set_item("pivot", levels.pivot)?;
    for (i, (r, s)) in levels.r.iter().zip(levels.s.iter()).enumerate() {
        dict.set_item(format!("r{}", i + 1), r)?;
        dict.set_item(format!("s{}", i + 1), s)?;
    }
    dict.set_item("r4", levels.r4)?;
    dict.set_item("s4", levels.s4)?;
    Ok(dict)
}

/// Where a session VWAP restarts: at each bar whose minute of the day (IST,
/// 0..1440) is a reset minute (555 is 09:15), or where the clock goes back.
#[pyfunction]
#[pyo3(signature = (minutes_of_day, reset_minutes=vec![555]))]
fn session_anchors(minutes_of_day: Vec<u16>, reset_minutes: Vec<u16>) -> Vec<bool> {
    volume::session_anchors(&minutes_of_day, &reset_minutes)
}

/// EMA one value at a time, seeded with the SMA of the first `period` values.
#[pyclass(module = "flinttrade_native._native")]
struct EmaState {
    period: usize,
    state: Ema,
}

#[pymethods]
impl EmaState {
    #[new]
    fn new(period: usize) -> PyResult<Self> {
        Ok(Self {
            period,
            state: checked(Ema::new(period))?,
        })
    }

    fn update(&mut self, value: f64) -> Option<f64> {
        self.state.update(value)
    }

    fn reset(&mut self) -> PyResult<()> {
        *self = Self::new(self.period)?;
        Ok(())
    }
}

/// SMA one value at a time.
#[pyclass(module = "flinttrade_native._native")]
struct SmaState {
    period: usize,
    state: Sma,
}

#[pymethods]
impl SmaState {
    #[new]
    fn new(period: usize) -> PyResult<Self> {
        Ok(Self {
            period,
            state: checked(Sma::new(period))?,
        })
    }

    fn update(&mut self, value: f64) -> Option<f64> {
        self.state.update(value)
    }

    fn reset(&mut self) -> PyResult<()> {
        *self = Self::new(self.period)?;
        Ok(())
    }
}

/// Wilder's RSI one close at a time.
#[pyclass(module = "flinttrade_native._native")]
struct RsiState {
    period: usize,
    state: Rsi,
}

#[pymethods]
impl RsiState {
    #[new]
    #[pyo3(signature = (period=14))]
    fn new(period: usize) -> PyResult<Self> {
        Ok(Self {
            period,
            state: checked(Rsi::new(period))?,
        })
    }

    fn update(&mut self, close: f64) -> Option<f64> {
        self.state.update(close)
    }

    fn reset(&mut self) -> PyResult<()> {
        *self = Self::new(self.period)?;
        Ok(())
    }
}

/// Wilder's ATR one bar at a time.
#[pyclass(module = "flinttrade_native._native")]
struct AtrState {
    period: usize,
    state: Atr,
}

#[pymethods]
impl AtrState {
    #[new]
    #[pyo3(signature = (period=14))]
    fn new(period: usize) -> PyResult<Self> {
        Ok(Self {
            period,
            state: checked(Atr::new(period))?,
        })
    }

    fn update(&mut self, high: f64, low: f64, close: f64) -> Option<f64> {
        self.state.update(high, low, close)
    }

    fn reset(&mut self) -> PyResult<()> {
        *self = Self::new(self.period)?;
        Ok(())
    }
}

/// MACD one close at a time: `(macd, signal, histogram)`, `None` until each
/// is seeded.
#[pyclass(module = "flinttrade_native._native")]
struct MacdState {
    periods: (usize, usize, usize),
    state: Macd,
}

#[pymethods]
impl MacdState {
    #[new]
    #[pyo3(signature = (fast=12, slow=26, signal=9))]
    fn new(fast: usize, slow: usize, signal: usize) -> PyResult<Self> {
        Ok(Self {
            periods: (fast, slow, signal),
            state: checked(Macd::new(fast, slow, signal))?,
        })
    }

    fn update(&mut self, close: f64) -> (Option<f64>, Option<f64>, Option<f64>) {
        self.state.update(close).map_or((None, None, None), |bar| {
            (Some(bar.macd), bar.signal, bar.histogram)
        })
    }

    fn reset(&mut self) -> PyResult<()> {
        let (fast, slow, signal) = self.periods;
        *self = Self::new(fast, slow, signal)?;
        Ok(())
    }
}

/// Bollinger Bands one close at a time: `(upper, middle, lower)`, all `None`
/// until `period` closes are in.
#[pyclass(module = "flinttrade_native._native")]
struct BollingerState {
    period: usize,
    std_dev: f64,
    state: BollingerBands,
}

#[pymethods]
impl BollingerState {
    #[new]
    #[pyo3(signature = (period=20, std_dev=2.0))]
    fn new(period: usize, std_dev: f64) -> PyResult<Self> {
        Ok(Self {
            period,
            std_dev,
            state: checked(BollingerBands::new(period, std_dev))?,
        })
    }

    fn update(&mut self, close: f64) -> (Option<f64>, Option<f64>, Option<f64>) {
        self.state.update(close).map_or((None, None, None), |bar| {
            (Some(bar.upper), Some(bar.middle), Some(bar.lower))
        })
    }

    fn reset(&mut self) -> PyResult<()> {
        *self = Self::new(self.period, self.std_dev)?;
        Ok(())
    }
}

/// VWAP one bar at a time; `anchor=True` starts a new session at this bar.
#[pyclass(module = "flinttrade_native._native")]
struct VwapState {
    state: Vwap,
}

#[pymethods]
impl VwapState {
    #[new]
    fn new() -> Self {
        Self { state: Vwap::new() }
    }

    #[pyo3(signature = (high, low, close, volume, anchor=false))]
    fn update(
        &mut self,
        high: f64,
        low: f64,
        close: f64,
        volume: f64,
        anchor: bool,
    ) -> Option<f64> {
        self.state.update(high, low, close, volume, anchor)
    }

    fn reset(&mut self) {
        *self = Self::new();
    }
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(indicator, module)?)?;
    module.add_function(wrap_pyfunction!(indicator_codes, module)?)?;
    module.add_function(wrap_pyfunction!(pivot_levels, module)?)?;
    module.add_function(wrap_pyfunction!(session_anchors, module)?)?;
    module.add_class::<EmaState>()?;
    module.add_class::<SmaState>()?;
    module.add_class::<RsiState>()?;
    module.add_class::<AtrState>()?;
    module.add_class::<MacdState>()?;
    module.add_class::<BollingerState>()?;
    module.add_class::<VwapState>()?;
    Ok(())
}
