//! The shared `Tick`, `Signal` and `BacktestResult` classes.

use flinttrade_backtest::Decimal;
use flinttrade_backtest::types::{BacktestResult, Signal, Tick};
use pyo3::prelude::*;

use crate::money::{self, Money};

/// A single price tick with OHLCV fields.
///
/// Timestamps are Unix epoch **seconds** (i64). Strategies receive ticks
/// one at a time via `Strategy::on_tick`.
#[pyclass(name = "Tick", get_all, from_py_object)]
#[derive(Clone, Debug)]
pub struct PyTick {
    /// Unix timestamp in seconds.
    pub timestamp: i64,
    /// Prices, as `Decimal`s.
    pub open: Money,
    pub high: Money,
    pub low: Money,
    pub close: Money,
    pub volume: f64,
}

impl From<Tick> for PyTick {
    fn from(tick: Tick) -> Self {
        PyTick {
            timestamp: tick.timestamp,
            open: Money(tick.open),
            high: Money(tick.high),
            low: Money(tick.low),
            close: Money(tick.close),
            volume: tick.volume,
        }
    }
}

#[pymethods]
impl PyTick {
    #[new]
    pub fn new(
        timestamp: i64,
        open: Money,
        high: Money,
        low: Money,
        close: Money,
        volume: f64,
    ) -> Self {
        Tick::new(timestamp, open.0, high.0, low.0, close.0, volume).into()
    }

    fn __repr__(&self) -> String {
        format!(
            "Tick(ts={}, o={:.2}, h={:.2}, l={:.2}, c={:.2}, v={:.0})",
            self.timestamp, self.open.0, self.high.0, self.low.0, self.close.0, self.volume
        )
    }
}

/// Trading signal produced by a strategy.
///
/// Positive `qty` means buy/long; negative `qty` means sell/short.
/// A `qty` of `0` with `close_position = true` exits the current position.
#[pyclass(name = "Signal", get_all, from_py_object)]
#[derive(Clone, Debug)]
pub struct PySignal {
    /// Symbol this signal applies to (e.g. "NIFTY", "RELIANCE").
    pub symbol: String,
    /// Signed quantity. Positive = buy; negative = sell.
    pub qty: f64,
    /// Price hint, a `Decimal` (0 = use market).
    pub price: Money,
    /// If true, flatten the current position before applying `qty`.
    pub close_position: bool,
}

impl From<Signal> for PySignal {
    fn from(signal: Signal) -> Self {
        PySignal {
            symbol: signal.symbol,
            qty: signal.qty,
            price: Money(signal.price),
            close_position: signal.close_position,
        }
    }
}

#[pymethods]
impl PySignal {
    #[new]
    #[pyo3(
        signature = (symbol, qty, price = Money(Decimal::ZERO), close_position = false),
        text_signature = "(symbol, qty, price=0, close_position=False)"
    )]
    pub fn new(symbol: String, qty: f64, price: Money, close_position: bool) -> Self {
        Signal::new(symbol, qty, price.0, close_position).into()
    }

    fn __repr__(&self) -> String {
        format!(
            "Signal({} qty={:.2} price={:.2})",
            self.symbol, self.qty, self.price.0
        )
    }
}

/// Outcome of a complete strategy backtest run.
#[pyclass(name = "BacktestResult", get_all, from_py_object)]
#[derive(Clone, Debug)]
pub struct PyBacktestResult {
    /// Strategy identifier supplied at construction time.
    pub strategy_name: String,
    /// Final net P&L (INR), a `Decimal`.
    pub total_pnl: Money,
    /// Annualised Sharpe ratio (252 trading-day basis).
    pub sharpe_ratio: f64,
    /// Annualised Sortino ratio.
    pub sortino_ratio: f64,
    /// Maximum peak-to-trough drawdown as a fraction (0–1).
    pub max_drawdown: f64,
    /// Fraction of profitable trades (0–1).
    pub win_rate: f64,
    /// Total completed trades.
    pub total_trades: usize,
    /// Capital at each bar, as `Decimal`s.
    pub equity_curve: Vec<Money>,
    /// Omega ratio (gains / losses above the 0-return threshold).
    pub omega_ratio: f64,
    /// System Quality Number (Van Tharp).
    pub sqn: f64,
    /// Payoff ratio (avg_win / avg_loss).
    pub payoff_ratio: f64,
    /// Recovery factor (net_profit / max_drawdown_absolute).
    pub recovery_factor: f64,
    /// Max consecutive winning trades.
    pub max_consecutive_wins: usize,
    /// Max consecutive losing trades.
    pub max_consecutive_losses: usize,
    /// Average win / average loss (count ratio, not monetary).
    pub avg_win_loss_ratio: f64,
}

impl From<BacktestResult> for PyBacktestResult {
    fn from(result: BacktestResult) -> Self {
        PyBacktestResult {
            strategy_name: result.strategy_name,
            total_pnl: Money(result.total_pnl),
            sharpe_ratio: result.sharpe_ratio,
            sortino_ratio: result.sortino_ratio,
            max_drawdown: result.max_drawdown,
            win_rate: result.win_rate,
            total_trades: result.total_trades,
            equity_curve: money::many(result.equity_curve),
            omega_ratio: result.omega_ratio,
            sqn: result.sqn,
            payoff_ratio: result.payoff_ratio,
            recovery_factor: result.recovery_factor,
            max_consecutive_wins: result.max_consecutive_wins,
            max_consecutive_losses: result.max_consecutive_losses,
            avg_win_loss_ratio: result.avg_win_loss_ratio,
        }
    }
}

#[pymethods]
impl PyBacktestResult {
    fn __repr__(&self) -> String {
        format!(
            "BacktestResult({} pnl={:.2}, sharpe={:.3}, dd={:.2}%, wr={:.1}%, trades={})",
            self.strategy_name,
            self.total_pnl.0,
            self.sharpe_ratio,
            self.max_drawdown * 100.0,
            self.win_rate * 100.0,
            self.total_trades,
        )
    }
}
