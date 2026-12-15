//! The bar-by-bar simulator (the legacy v0.1 entry point, kept in full).
//!
//! A signal at bar `i` fills at bar `i + 1`'s open with slippage applied; a
//! position still open after the last bar closes at that bar's close.

use crate::errors::EngineError;
use crate::metrics;

// ---------------------------------------------------------------------------
// Legacy types (kept for backward compatibility with v0.1 API)
// ---------------------------------------------------------------------------

/// A single OHLCV bar (legacy v0.1 type — use `Tick` for new code).
#[derive(Clone, Debug)]
pub struct Bar {
    pub timestamp: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

impl Bar {
    pub fn new(timestamp: i64, open: f64, high: f64, low: f64, close: f64, volume: f64) -> Self {
        Bar {
            timestamp,
            open,
            high,
            low,
            close,
            volume,
        }
    }
}

/// A completed trade record.
#[derive(Clone, Debug)]
pub struct Trade {
    /// Bar timestamp at entry.
    pub entry_time: i64,
    /// Bar timestamp at exit.
    pub exit_time: i64,
    /// Fill price at entry (including slippage).
    pub entry_price: f64,
    /// Fill price at exit (including slippage).
    pub exit_price: f64,
    /// Quantity (lot_size units).
    pub qty: f64,
    /// Realised P&L for this trade (in INR).
    pub pnl: f64,
    /// Direction: 1 = long, -1 = short.
    pub direction: i8,
}

/// Full simulation output (legacy v0.1 type).
///
/// For new code use `BacktestResult` from `types.rs`.
#[derive(Clone, Debug)]
pub struct SimulationResult {
    /// Net P&L = final_capital - initial_capital.
    pub total_pnl: f64,
    /// Annualised Sharpe ratio (252 trading days).
    pub sharpe_ratio: f64,
    /// Maximum peak-to-trough drawdown as a fraction (0–1).
    pub max_drawdown: f64,
    /// Fraction of trades that were profitable (0–1).
    pub win_rate: f64,
    /// Total number of completed trades.
    pub total_trades: usize,
    /// List of individual trade records.
    pub trades: Vec<Trade>,
    /// Capital at each bar (length = n_bars + 1, starts with initial_capital).
    pub equity_curve: Vec<f64>,
}

// ---------------------------------------------------------------------------
// TickSimulator (legacy v0.1 entry point, fully retained)
// ---------------------------------------------------------------------------

/// Bar-by-bar backtesting simulator written in Rust.
///
/// Executes signals at the *next bar's open* (realistic fill model):
/// a signal at bar i is filled at `open[i+1]` with slippage applied.
///
/// Args:
///     initial_capital: Starting capital in INR (default 100,000).
///     slippage_pct: One-way slippage as a fraction (default 0.001 = 0.1%).
///     commission: Per-trade flat commission in INR (default 20.0).
///     lot_size: Units per trade (default 1.0).
#[derive(Clone, Debug)]
pub struct TickSimulator {
    pub initial_capital: f64,
    pub slippage_pct: f64,
    pub commission: f64,
    pub lot_size: f64,
}

impl Default for TickSimulator {
    /// The Python defaults: 100,000 capital, 0.1% slippage, 20 commission, lot 1.
    fn default() -> Self {
        Self::new(100_000.0, 0.001, 20.0, 1.0)
    }
}

impl TickSimulator {
    pub fn new(initial_capital: f64, slippage_pct: f64, commission: f64, lot_size: f64) -> Self {
        TickSimulator {
            initial_capital,
            slippage_pct,
            commission,
            lot_size,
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
    pub fn run(&self, bars: &[[f64; 6]], signals: &[i8]) -> Result<SimulationResult, EngineError> {
        if bars.len() != signals.len() {
            return Err(EngineError::invalid_input(format!(
                "bars ({}) and signals ({}) must have the same length",
                bars.len(),
                signals.len()
            )));
        }
        if bars.is_empty() {
            return Err(EngineError::invalid_input("bars cannot be empty"));
        }

        let n = bars.len();
        let mut capital = self.initial_capital;
        let mut equity_curve: Vec<f64> = Vec::with_capacity(n + 1);
        equity_curve.push(capital);

        let mut in_trade = false;
        let mut entry_price = 0.0f64;
        let mut entry_time = 0i64;
        let mut direction = 0i8;

        let mut trades: Vec<Trade> = Vec::new();
        let mut trade_returns: Vec<f64> = Vec::new();

        for i in 0..n - 1 {
            let signal = signals[i];
            let next_bar = &bars[i + 1];
            let next_open = next_bar[1];
            let next_time = next_bar[0] as i64;

            if !in_trade && signal != 0 {
                let fill_price = if signal > 0 {
                    next_open * (1.0 + self.slippage_pct)
                } else {
                    next_open * (1.0 - self.slippage_pct)
                };
                capital -= self.commission;
                entry_price = fill_price;
                entry_time = next_time;
                direction = signal;
                in_trade = true;
            } else if in_trade && signal != 0 && signal != direction {
                let exit_price = if direction > 0 {
                    next_open * (1.0 - self.slippage_pct)
                } else {
                    next_open * (1.0 + self.slippage_pct)
                };
                capital -= self.commission;
                let pnl = (exit_price - entry_price) * (direction as f64) * self.lot_size;
                capital += pnl;

                let prev_equity = *equity_curve.last().unwrap_or(&self.initial_capital);
                let ret = if prev_equity > 0.0 {
                    (capital - prev_equity) / prev_equity
                } else {
                    0.0
                };
                trade_returns.push(ret);

                trades.push(Trade {
                    entry_time,
                    exit_time: next_time,
                    entry_price,
                    exit_price,
                    qty: self.lot_size,
                    pnl,
                    direction,
                });
                in_trade = false;
                direction = 0;
            }
            equity_curve.push(capital);
        }

        if in_trade {
            let last_bar = &bars[n - 1];
            let exit_price = last_bar[4];
            let exit_time = last_bar[0] as i64;
            capital -= self.commission;
            let pnl = (exit_price - entry_price) * (direction as f64) * self.lot_size;
            capital += pnl;

            let prev_equity = *equity_curve.last().unwrap_or(&self.initial_capital);
            let ret = if prev_equity > 0.0 {
                (capital - prev_equity) / prev_equity
            } else {
                0.0
            };
            trade_returns.push(ret);

            trades.push(Trade {
                entry_time,
                exit_time,
                entry_price,
                exit_price,
                qty: self.lot_size,
                pnl,
                direction,
            });
        }
        equity_curve.push(capital);

        let total_pnl = capital - self.initial_capital;
        let total_trades = trades.len();
        let win_count = trades.iter().filter(|t| t.pnl > 0.0).count();
        let win_rate = if total_trades > 0 {
            win_count as f64 / total_trades as f64
        } else {
            0.0
        };

        Ok(SimulationResult {
            total_pnl,
            sharpe_ratio: metrics::sharpe_ratio(&trade_returns),
            max_drawdown: metrics::max_drawdown_frac(&equity_curve),
            win_rate,
            total_trades,
            trades,
            equity_curve,
        })
    }

    /// Run a built-in EMA crossover strategy (default periods 9 and 21).
    pub fn run_ema_crossover(
        &self,
        bars: &[[f64; 6]],
        fast_period: usize,
        slow_period: usize,
    ) -> Result<SimulationResult, EngineError> {
        if fast_period == 0 || slow_period == 0 {
            return Err(EngineError::invalid_input(
                "fast_period and slow_period must be > 0",
            ));
        }
        if fast_period >= slow_period {
            return Err(EngineError::invalid_input(
                "fast_period must be less than slow_period",
            ));
        }
        let signals = ema_crossover_signals(bars, fast_period, slow_period);
        self.run(bars, &signals)
    }
}

// ---------------------------------------------------------------------------
// Pure Rust helpers
// ---------------------------------------------------------------------------

pub(crate) fn compute_ema(values: &[f64], period: usize) -> Vec<Option<f64>> {
    let mut result = vec![None; values.len()];
    if values.is_empty() || period == 0 || values.len() < period {
        return result;
    }
    let k = 2.0 / (period as f64 + 1.0);
    let seed: f64 = values[..period].iter().sum::<f64>() / period as f64;
    result[period - 1] = Some(seed);
    let mut prev = seed;
    for i in period..values.len() {
        let ema = values[i] * k + prev * (1.0 - k);
        result[i] = Some(ema);
        prev = ema;
    }
    result
}

fn ema_crossover_signals(bars: &[[f64; 6]], fast: usize, slow: usize) -> Vec<i8> {
    let closes: Vec<f64> = bars.iter().map(|b| b[4]).collect();
    let fast_ema = compute_ema(&closes, fast);
    let slow_ema = compute_ema(&closes, slow);
    let n = bars.len();
    let mut signals = vec![0i8; n];
    for i in 1..n {
        if let (Some(f), Some(s), Some(pf), Some(ps)) =
            (fast_ema[i], slow_ema[i], fast_ema[i - 1], slow_ema[i - 1])
        {
            if f > s && pf <= ps {
                signals[i] = 1;
            } else if f < s && pf >= ps {
                signals[i] = -1;
            }
        }
    }
    signals
}
