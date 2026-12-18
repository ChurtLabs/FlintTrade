//! The legacy v0.1 simulator classes: `Bar`, `Trade`, `SimulationResult` and
//! `TickSimulator`.

use flinttrade_backtest::Decimal;
use flinttrade_backtest::simulator::{SimulationResult, TickSimulator, Trade};
use pyo3::prelude::*;

use crate::money::{self, Money};
use crate::value_error;

/// A single OHLCV bar (legacy v0.1 type — use `Tick` for new code).
// Python-only: the engine never reads it (`run` takes lists), so its prices
// stay the floats it was given.
#[pyclass(name = "Bar", get_all, set_all, from_py_object)]
#[derive(Clone, Debug)]
pub struct PyBar {
    pub timestamp: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

#[pymethods]
impl PyBar {
    #[new]
    pub fn new(timestamp: i64, open: f64, high: f64, low: f64, close: f64, volume: f64) -> Self {
        PyBar {
            timestamp,
            open,
            high,
            low,
            close,
            volume,
        }
    }

    fn __repr__(&self) -> String {
        format!(
            "Bar(ts={}, o={:.2}, h={:.2}, l={:.2}, c={:.2}, v={:.0})",
            self.timestamp, self.open, self.high, self.low, self.close, self.volume
        )
    }
}

/// A completed trade record.
#[pyclass(name = "Trade", get_all, from_py_object)]
#[derive(Clone, Debug)]
pub struct PyTrade {
    /// Bar timestamp at entry.
    pub entry_time: i64,
    /// Bar timestamp at exit.
    pub exit_time: i64,
    /// Fill price at entry (including slippage), a `Decimal`.
    pub entry_price: Money,
    /// Fill price at exit (including slippage), a `Decimal`.
    pub exit_price: Money,
    /// Quantity (lot_size units).
    pub qty: f64,
    /// Realised P&L for this trade (in INR), a `Decimal`.
    pub pnl: Money,
    /// Direction: 1 = long, -1 = short.
    pub direction: i8,
}

impl From<Trade> for PyTrade {
    fn from(trade: Trade) -> Self {
        PyTrade {
            entry_time: trade.entry_time,
            exit_time: trade.exit_time,
            entry_price: Money(trade.entry_price),
            exit_price: Money(trade.exit_price),
            qty: trade.qty,
            pnl: Money(trade.pnl),
            direction: trade.direction,
        }
    }
}

#[pymethods]
impl PyTrade {
    fn __repr__(&self) -> String {
        let dir = if self.direction > 0 { "LONG" } else { "SHORT" };
        format!(
            "Trade({} entry={:.2} exit={:.2} pnl={:.2})",
            dir, self.entry_price.0, self.exit_price.0, self.pnl.0
        )
    }
}

/// Full simulation output (legacy v0.1 type).
///
/// For new code use `BacktestResult` from `types.rs`.
#[pyclass(name = "SimulationResult", get_all)]
pub struct PySimulationResult {
    /// Net P&L = final_capital - initial_capital, a `Decimal`.
    pub total_pnl: Money,
    /// Annualised Sharpe ratio (252 trading days).
    pub sharpe_ratio: f64,
    /// Maximum peak-to-trough drawdown as a fraction (0–1).
    pub max_drawdown: f64,
    /// Fraction of trades that were profitable (0–1).
    pub win_rate: f64,
    /// Total number of completed trades.
    pub total_trades: usize,
    /// List of individual trade records.
    pub trades: Vec<PyTrade>,
    /// Capital at each bar (length = n_bars + 1, starts with initial_capital),
    /// as `Decimal`s.
    pub equity_curve: Vec<Money>,
}

impl From<SimulationResult> for PySimulationResult {
    fn from(result: SimulationResult) -> Self {
        PySimulationResult {
            total_pnl: Money(result.total_pnl),
            sharpe_ratio: result.sharpe_ratio,
            max_drawdown: result.max_drawdown,
            win_rate: result.win_rate,
            total_trades: result.total_trades,
            trades: result.trades.into_iter().map(PyTrade::from).collect(),
            equity_curve: money::many(result.equity_curve),
        }
    }
}

#[pymethods]
impl PySimulationResult {
    fn __repr__(&self) -> String {
        format!(
            "SimulationResult(pnl={:.2}, sharpe={:.3}, dd={:.2}%, wr={:.1}%, trades={})",
            self.total_pnl.0,
            self.sharpe_ratio,
            self.max_drawdown * 100.0,
            self.win_rate * 100.0,
            self.total_trades,
        )
    }
}

/// Bar-by-bar backtesting simulator written in Rust.
///
/// Executes signals at the *next bar's open* (realistic fill model):
/// a signal at bar i is filled at `open[i+1]` with slippage applied.
///
/// Money is exact: fills, P&L and equity come back as `decimal.Decimal`.
///
/// Args:
///     initial_capital: Starting capital in INR (default 100,000).
///     slippage_pct: One-way slippage as a fraction (default 0.001 = 0.1%).
///     commission: Per-trade flat commission in INR (default 20).
///     lot_size: Units per trade (default 1.0).
///     tick_size: The instrument's price step (e.g. 0.05). When given, a
///         buy fills at its slipped price rounded up to the tick and a sell
///         rounded down, so a fill is always a price the exchange accepts.
///         Default None: fills are not rounded.
#[pyclass(name = "TickSimulator")]
pub struct PyTickSimulator(TickSimulator);

#[pymethods]
impl PyTickSimulator {
    #[new]
    #[pyo3(
        signature = (
            initial_capital = Money(Decimal::from(100_000)),
            slippage_pct = Money(Decimal::new(1, 3)),
            commission = Money(Decimal::from(20)),
            lot_size = 1.0,
            tick_size = None
        ),
        text_signature = "(initial_capital=100000, slippage_pct=Decimal('0.001'), commission=20, lot_size=1.0, tick_size=None)"
    )]
    pub fn new(
        initial_capital: Money,
        slippage_pct: Money,
        commission: Money,
        lot_size: f64,
        tick_size: Option<Money>,
    ) -> PyResult<Self> {
        let simulator =
            TickSimulator::new(initial_capital.0, slippage_pct.0, commission.0, lot_size);
        match tick_size {
            Some(tick) => simulator
                .with_tick_size(tick.0)
                .map(Self)
                .map_err(value_error),
            None => Ok(Self(simulator)),
        }
    }

    /// Run a simulation with pre-computed signals.
    ///
    /// Args:
    ///     bars: List of [timestamp, open, high, low, close, volume] sub-lists.
    ///           Each element must have exactly 6 float values.
    ///     signals: List of i8 values aligned with bars:
    ///              1 = enter long (or exit short + enter long),
    ///             -1 = enter short (or exit long + enter short),
    ///              0 = hold current position.
    ///              Signal at index i → fill at open of bar i+1.
    ///
    /// Returns:
    ///     SimulationResult containing P&L, metrics, trade list, equity curve.
    fn run(&self, bars: Vec<[f64; 6]>, signals: Vec<i8>) -> PyResult<PySimulationResult> {
        self.0
            .run(&bars, &signals)
            .map(PySimulationResult::from)
            .map_err(value_error)
    }

    /// Run a built-in EMA crossover strategy.
    #[pyo3(signature = (bars, fast_period=9, slow_period=21))]
    fn run_ema_crossover(
        &self,
        bars: Vec<[f64; 6]>,
        fast_period: usize,
        slow_period: usize,
    ) -> PyResult<PySimulationResult> {
        self.0
            .run_ema_crossover(&bars, fast_period, slow_period)
            .map(PySimulationResult::from)
            .map_err(value_error)
    }

    fn __repr__(&self) -> String {
        let tick = self
            .0
            .tick_size
            .map(|tick| format!(", tick={tick}"))
            .unwrap_or_default();
        format!(
            "TickSimulator(capital={:.0}, slippage={:.3}%, commission={:.0}, lot={}{tick})",
            self.0.initial_capital,
            self.0.slippage_pct * Decimal::ONE_HUNDRED,
            self.0.commission,
            self.0.lot_size,
        )
    }
}
