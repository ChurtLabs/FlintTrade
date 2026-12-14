//! The multi-leg spread classes and functions: `OptionType`, `LegConfig`,
//! `SpreadConfig`, `SpreadBacktest`, the config builders and the parallel
//! batch runners.

use flinttrade_backtest::EngineError;
use flinttrade_backtest::strategies::spreads::{
    self as engine, LegConfig, OptionType, RawSpreadBatchItem, SpreadBacktest, SpreadBatchItem,
    SpreadConfig,
};
use pyo3::exceptions::PyTypeError;
use pyo3::prelude::*;
use pyo3::types::{PyAnyMethods, PyBool};

use crate::types::PyBacktestResult;
use crate::value_error;

/// A number argument that refuses Python's `bool`, which would otherwise pass
/// as 0 or 1.
macro_rules! strict_numeric {
    ($name:ident, $inner:ty) => {
        #[derive(Clone, Copy)]
        pub(crate) struct $name($inner);

        impl<'a, 'py> pyo3::FromPyObject<'a, 'py> for $name {
            type Error = PyErr;

            fn extract(obj: pyo3::Borrowed<'a, 'py, PyAny>) -> Result<Self, Self::Error> {
                if obj.is_instance_of::<PyBool>() {
                    return Err(PyTypeError::new_err(
                        "boolean values are invalid for numeric spread inputs",
                    ));
                }
                Ok(Self(obj.extract()?))
            }
        }
    };
}

strict_numeric!(StrictF64, f64);
strict_numeric!(StrictI32, i32);
strict_numeric!(StrictI64, i64);
strict_numeric!(StrictUsize, usize);

fn numeric_series(values: Vec<StrictF64>) -> Vec<f64> {
    values.into_iter().map(|value| value.0).collect()
}

fn numeric_premium_series(values: Vec<Vec<StrictF64>>) -> Vec<Vec<f64>> {
    values.into_iter().map(numeric_series).collect()
}

fn numeric_timestamps(values: Vec<StrictI64>) -> Vec<i64> {
    values.into_iter().map(|value| value.0).collect()
}

fn results(results: Vec<flinttrade_backtest::BacktestResult>) -> Vec<PyBacktestResult> {
    results.into_iter().map(PyBacktestResult::from).collect()
}

// ---------------------------------------------------------------------------
// Option type
// ---------------------------------------------------------------------------

/// Whether a spread leg is a call or a put.
///
/// Use `OptionType.Call` or `OptionType.Put` when constructing a `LegConfig`.
#[pyclass(name = "OptionType", eq, eq_int, from_py_object)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyOptionType {
    Call,
    Put,
}

impl From<OptionType> for PyOptionType {
    fn from(kind: OptionType) -> Self {
        match kind {
            OptionType::Call => Self::Call,
            OptionType::Put => Self::Put,
        }
    }
}

impl From<PyOptionType> for OptionType {
    fn from(kind: PyOptionType) -> Self {
        match kind {
            PyOptionType::Call => Self::Call,
            PyOptionType::Put => Self::Put,
        }
    }
}

// ---------------------------------------------------------------------------
// LegConfig
// ---------------------------------------------------------------------------

/// Configuration for a single leg of a spread.
#[pyclass(name = "LegConfig", get_all, from_py_object)]
#[derive(Clone, Debug)]
pub struct PyLegConfig {
    /// `OptionType.Call` or `OptionType.Put`.
    pub option_type: PyOptionType,
    /// Strike price.
    pub strike: f64,
    /// Signed quantity: positive = long, negative = short.
    pub quantity: i32,
    /// Lot size (units per contract).
    pub lot_size: usize,
}

impl From<PyLegConfig> for LegConfig {
    fn from(leg: PyLegConfig) -> Self {
        LegConfig::new(
            leg.option_type.into(),
            leg.strike,
            leg.quantity,
            leg.lot_size,
        )
    }
}

impl From<LegConfig> for PyLegConfig {
    fn from(leg: LegConfig) -> Self {
        PyLegConfig {
            option_type: leg.option_type.into(),
            strike: leg.strike,
            quantity: leg.quantity,
            lot_size: leg.lot_size,
        }
    }
}

#[pymethods]
impl PyLegConfig {
    #[new]
    #[pyo3(
        signature = (option_type, strike, quantity, lot_size = StrictUsize(50)),
        text_signature = "(option_type, strike, quantity, lot_size=50)"
    )]
    fn py_new(
        option_type: PyOptionType,
        strike: StrictF64,
        quantity: StrictI32,
        lot_size: StrictUsize,
    ) -> Self {
        LegConfig::new(option_type.into(), strike.0, quantity.0, lot_size.0).into()
    }

    #[setter]
    fn set_option_type(&mut self, option_type: PyOptionType) {
        self.option_type = option_type;
    }

    #[setter]
    fn set_strike(&mut self, strike: StrictF64) {
        self.strike = strike.0;
    }

    #[setter]
    fn set_quantity(&mut self, quantity: StrictI32) {
        self.quantity = quantity.0;
    }

    #[setter]
    fn set_lot_size(&mut self, lot_size: StrictUsize) {
        self.lot_size = lot_size.0;
    }

    /// True when the leg is a long position.
    pub fn is_long(&self) -> bool {
        LegConfig::from(self.clone()).is_long()
    }

    /// True when the leg is a short position.
    pub fn is_short(&self) -> bool {
        LegConfig::from(self.clone()).is_short()
    }

    fn __repr__(&self) -> String {
        let cp = match self.option_type {
            PyOptionType::Call => "CE",
            PyOptionType::Put => "PE",
        };
        format!(
            "LegConfig({} K={:.0} qty={} lot={})",
            cp, self.strike, self.quantity, self.lot_size
        )
    }
}

// ---------------------------------------------------------------------------
// SpreadConfig
// ---------------------------------------------------------------------------

/// Configuration for a multi-leg spread backtest.
#[pyclass(name = "SpreadConfig", from_py_object)]
#[derive(Clone, Debug)]
pub struct PySpreadConfig(SpreadConfig);

#[pymethods]
impl PySpreadConfig {
    #[new]
    #[pyo3(
        signature = (
            initial_capital = StrictF64(100_000.0),
            fees = StrictF64(0.001),
            max_loss = None,
            target_profit = None
        ),
        text_signature = "(initial_capital=100000.0, fees=0.001, max_loss=None, target_profit=None)"
    )]
    fn py_new(
        initial_capital: StrictF64,
        fees: StrictF64,
        max_loss: Option<StrictF64>,
        target_profit: Option<StrictF64>,
    ) -> Self {
        Self(SpreadConfig::new(
            initial_capital.0,
            fees.0,
            max_loss.map(|value| value.0),
            target_profit.map(|value| value.0),
        ))
    }

    /// Append a leg to the spread definition.
    pub fn add_leg(&mut self, leg: PyLegConfig) {
        self.0.add_leg(leg.into());
    }

    fn __repr__(&self) -> String {
        format!(
            "SpreadConfig(capital={:.0}, legs={}, max_loss={:?})",
            self.0.initial_capital,
            self.0.legs.len(),
            self.0.max_loss
        )
    }
}

// ---------------------------------------------------------------------------
// SpreadBacktest
// ---------------------------------------------------------------------------

/// Multi-leg spread backtester.
///
/// Runs an O(n) single-pass simulation across aligned premium series for
/// each leg. Entry and exit decisions are driven by caller-supplied boolean
/// arrays, supplemented by optional max-loss and target-profit guardrails.
#[pyclass(name = "SpreadBacktest", from_py_object)]
#[derive(Clone)]
pub struct PySpreadBacktest(SpreadBacktest);

#[pymethods]
impl PySpreadBacktest {
    #[new]
    pub fn new(name: String, config: PySpreadConfig) -> Self {
        Self(SpreadBacktest::new(name, config.0))
    }

    /// Run the spread backtest.
    ///
    /// Args:
    ///     timestamps:    Unix epoch seconds, one per bar.
    ///     legs_premiums: One Vec per leg, each containing premium values
    ///                    aligned with `timestamps`. Must have the same number
    ///                    of inner Vecs as `config.legs`.
    ///     entries:       True on bars where a new position should open.
    ///     exits:         True on bars where the open position should close.
    ///
    /// Returns:
    ///     `BacktestResult` with full metrics, equity curve, and P&L.
    #[pyo3(name = "run")]
    fn run_py(
        &self,
        timestamps: Vec<StrictI64>,
        legs_premiums: Vec<Vec<StrictF64>>,
        entries: Vec<bool>,
        exits: Vec<bool>,
    ) -> PyResult<PyBacktestResult> {
        self.0
            .run(
                numeric_timestamps(timestamps),
                numeric_premium_series(legs_premiums),
                entries,
                exits,
            )
            .map(PyBacktestResult::from)
            .map_err(value_error)
    }

    fn __repr__(&self) -> String {
        format!(
            "SpreadBacktest(name='{}', legs={})",
            self.0.name(),
            self.0.config().legs.len()
        )
    }
}

// ---------------------------------------------------------------------------
// Parallel batch execution
// ---------------------------------------------------------------------------

/// A Python error or an engine error, so the engine's checked batch runners
/// can stop at whichever comes first. Engine errors become `ValueError`.
struct BatchError(PyErr);

impl From<PyErr> for BatchError {
    fn from(error: PyErr) -> Self {
        Self(error)
    }
}

impl From<EngineError> for BatchError {
    fn from(error: EngineError) -> Self {
        Self(value_error(error))
    }
}

type PythonSpreadBatchItem = (
    PySpreadBacktest,
    Vec<StrictI64>,
    Vec<Vec<StrictF64>>,
    Vec<bool>,
    Vec<bool>,
);
type PythonRawSpreadBatchItem = (
    String,
    PySpreadConfig,
    Vec<StrictI64>,
    Vec<Vec<StrictF64>>,
    Vec<bool>,
    Vec<bool>,
);

/// Run `SpreadBacktest` items in parallel after ordered extraction and preflight.
///
/// Each item is `(backtest, timestamps, legs_premiums, entries, exits)`.
#[pyfunction(name = "run_spreads_batch")]
#[pyo3(signature = (items), text_signature = "(items)")]
pub(crate) fn run_spreads_batch(items: &Bound<'_, PyAny>) -> PyResult<Vec<PyBacktestResult>> {
    let items = items
        .try_iter()?
        .map(|item| -> Result<SpreadBatchItem, BatchError> {
            let (backtest, timestamps, premiums, entries, exits): PythonSpreadBatchItem =
                item?.extract()?;
            Ok((
                backtest.0,
                numeric_timestamps(timestamps),
                numeric_premium_series(premiums),
                entries,
                exits,
            ))
        });
    engine::run_spreads_batch_checked(items)
        .map(results)
        .map_err(|error| error.0)
}

/// Run spread backtests supplied as raw parameter tuples.
///
/// Each item is `(name, config, timestamps, legs_premiums, entries, exits)`.
#[pyfunction(name = "run_batch")]
#[pyo3(signature = (items), text_signature = "(items)")]
pub(crate) fn run_batch(items: &Bound<'_, PyAny>) -> PyResult<Vec<PyBacktestResult>> {
    let items = items
        .try_iter()?
        .map(|item| -> Result<RawSpreadBatchItem, BatchError> {
            let (name, config, timestamps, premiums, entries, exits): PythonRawSpreadBatchItem =
                item?.extract()?;
            Ok((
                name,
                config.0,
                numeric_timestamps(timestamps),
                numeric_premium_series(premiums),
                entries,
                exits,
            ))
        });
    engine::run_batch_checked(items)
        .map(results)
        .map_err(|error| error.0)
}

// ---------------------------------------------------------------------------
// Convenience constructors
// ---------------------------------------------------------------------------

/// Create a call-and-put straddle configuration at one strike.
#[pyfunction(name = "straddle_config")]
#[pyo3(
    signature = (
        strike,
        lot_size = StrictUsize(50),
        short = true,
        initial_capital = StrictF64(100_000.0),
        fees = StrictF64(0.001)
    ),
    text_signature = "(strike, lot_size=50, short=True, initial_capital=100000.0, fees=0.001)"
)]
pub(crate) fn straddle_config(
    strike: StrictF64,
    lot_size: StrictUsize,
    short: bool,
    initial_capital: StrictF64,
    fees: StrictF64,
) -> PySpreadConfig {
    PySpreadConfig(engine::straddle_config(
        strike.0,
        lot_size.0,
        short,
        initial_capital.0,
        fees.0,
    ))
}

/// Create a call-and-put strangle configuration at separate strikes.
#[pyfunction(name = "strangle_config")]
#[pyo3(
    signature = (
        call_strike,
        put_strike,
        lot_size = StrictUsize(50),
        short = true,
        initial_capital = StrictF64(100_000.0),
        fees = StrictF64(0.001)
    ),
    text_signature = "(call_strike, put_strike, lot_size=50, short=True, initial_capital=100000.0, fees=0.001)"
)]
pub(crate) fn strangle_config(
    call_strike: StrictF64,
    put_strike: StrictF64,
    lot_size: StrictUsize,
    short: bool,
    initial_capital: StrictF64,
    fees: StrictF64,
) -> PySpreadConfig {
    PySpreadConfig(engine::strangle_config(
        call_strike.0,
        put_strike.0,
        lot_size.0,
        short,
        initial_capital.0,
        fees.0,
    ))
}

/// Create a four-leg iron-condor configuration.
#[pyfunction(name = "iron_condor_config")]
#[pyo3(
    signature = (
        short_call,
        long_call,
        short_put,
        long_put,
        lot_size = StrictUsize(50),
        initial_capital = StrictF64(100_000.0),
        fees = StrictF64(0.001)
    ),
    text_signature = "(short_call, long_call, short_put, long_put, lot_size=50, initial_capital=100000.0, fees=0.001)"
)]
pub(crate) fn iron_condor_config(
    short_call: StrictF64,
    long_call: StrictF64,
    short_put: StrictF64,
    long_put: StrictF64,
    lot_size: StrictUsize,
    initial_capital: StrictF64,
    fees: StrictF64,
) -> PySpreadConfig {
    PySpreadConfig(engine::iron_condor_config(
        short_call.0,
        long_call.0,
        short_put.0,
        long_put.0,
        lot_size.0,
        initial_capital.0,
        fees.0,
    ))
}
