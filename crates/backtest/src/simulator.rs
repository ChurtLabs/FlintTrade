//! The bar-by-bar simulator (the legacy v0.1 entry point, kept in full).
//!
//! A signal at bar `i` fills at bar `i + 1`'s open with slippage applied; a
//! position still open after the last bar closes at that bar's close.
//!
//! Money is exact ([`crate::money`]): each bar's prices are read through
//! their shortest decimal text, a fill is the open times one plus or minus
//! the slippage, and P&L, commission and capital add up exactly. Given a tick
//! size, each fill moves onto the tick grid against the trader: a buy up to
//! the tick at or above it, a sell down to the tick at or below it
//! (`flinttrade_core::orders::tick`).

use flinttrade_core::Decimal;
use flinttrade_core::indicators::Ema;
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};

use crate::errors::EngineError;
use crate::metrics;
use crate::money;

// ---------------------------------------------------------------------------
// Legacy types (kept for backward compatibility with v0.1 API)
// ---------------------------------------------------------------------------

/// A single OHLCV bar (legacy v0.1 type — use `Tick` for new code).
///
/// Prices are exact decimals; the volume is a count, not money.
#[derive(Clone, Debug)]
pub struct Bar {
    pub timestamp: i64,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: f64,
}

impl Bar {
    pub fn new(
        timestamp: i64,
        open: Decimal,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        volume: f64,
    ) -> Self {
        Bar {
            timestamp,
            open,
            high,
            low,
            close,
            volume,
        }
    }

    /// A `[timestamp, open, high, low, close, volume]` row as a bar: the
    /// timestamp truncated to whole seconds, each price read through its
    /// shortest decimal text.
    ///
    /// # Errors
    ///
    /// [`EngineError::InvalidInput`] naming the row and field when a price is
    /// not finite or does not fit a decimal.
    pub fn from_row(index: usize, row: &[f64; 6]) -> Result<Self, EngineError> {
        let price = |column: usize, field: &str| {
            money::read(row[column], || format!("bars[{index}] {field}"))
        };
        Ok(Bar {
            timestamp: row[0] as i64,
            open: price(1, "open")?,
            high: price(2, "high")?,
            low: price(3, "low")?,
            close: price(4, "close")?,
            volume: row[5],
        })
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
    pub entry_price: Decimal,
    /// Fill price at exit (including slippage).
    pub exit_price: Decimal,
    /// Quantity (lot_size units).
    pub qty: f64,
    /// Realised P&L for this trade (in INR), exact.
    pub pnl: Decimal,
    /// Direction: 1 = long, -1 = short.
    pub direction: i8,
}

/// Full simulation output (legacy v0.1 type).
///
/// For new code use `BacktestResult` from `types.rs`.
#[derive(Clone, Debug)]
pub struct SimulationResult {
    /// Net P&L = final_capital - initial_capital, exact.
    pub total_pnl: Decimal,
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
    pub equity_curve: Vec<Decimal>,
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
///     commission: Per-trade flat commission in INR (default 20).
///     lot_size: Units per trade (default 1.0), a quantity, not money.
///     tick_size: The price step fills move onto, if any (default none).
#[derive(Clone, Debug)]
pub struct TickSimulator {
    pub initial_capital: Decimal,
    pub slippage_pct: Decimal,
    pub commission: Decimal,
    pub lot_size: f64,
    /// Fills move onto this grid against the trader when set.
    pub tick_size: Option<Decimal>,
}

impl Default for TickSimulator {
    /// The Python defaults: 100,000 capital, 0.1% slippage, 20 commission,
    /// lot 1, no tick.
    fn default() -> Self {
        Self::new(
            Decimal::from(100_000),
            Decimal::new(1, 3),
            Decimal::from(20),
            1.0,
        )
    }
}

/// The first bar whose money arithmetic does not fit a decimal.
fn overflow(bar: usize) -> EngineError {
    EngineError::invalid_input(format!(
        "money arithmetic does not fit a decimal at bar {bar}"
    ))
}

impl TickSimulator {
    pub fn new(
        initial_capital: Decimal,
        slippage_pct: Decimal,
        commission: Decimal,
        lot_size: f64,
    ) -> Self {
        TickSimulator {
            initial_capital,
            slippage_pct,
            commission,
            lot_size,
            tick_size: None,
        }
    }

    /// The same simulator with fills moved onto `tick_size`'s grid.
    ///
    /// # Errors
    ///
    /// [`EngineError::InvalidParameter`] when the tick is not positive.
    pub fn with_tick_size(mut self, tick_size: Decimal) -> Result<Self, EngineError> {
        if tick_size <= Decimal::ZERO {
            return Err(EngineError::InvalidParameter {
                message: "tick_size must be positive".to_owned(),
            });
        }
        self.tick_size = Some(tick_size);
        Ok(self)
    }

    /// A fill at `price` moved by the slippage against the trader: up for a
    /// buy, down for a sell, then onto the tick grid the same way.
    fn fill(&self, price: Decimal, buy: bool, bar: usize) -> Result<Decimal, EngineError> {
        let factor = if buy {
            money::add(Decimal::ONE, self.slippage_pct)
        } else {
            money::sub(Decimal::ONE, self.slippage_pct)
        };
        let filled = factor
            .and_then(|factor| money::mul(price, factor))
            .ok_or_else(|| overflow(bar))?;
        match self.tick_size {
            None => Ok(filled),
            Some(tick) => {
                let rounding = if buy {
                    TickRounding::Up
                } else {
                    TickRounding::Down
                };
                round_to_tick(filled, tick, rounding).map_err(|_| overflow(bar))
            }
        }
    }

    /// Run a simulation with pre-computed signals.
    ///
    /// Args:
    ///     bars: List of [timestamp, open, high, low, close, volume] sub-lists.
    ///           Each element must have exactly 6 float values; prices are
    ///           read through their shortest decimal text.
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
        let bars = bars
            .iter()
            .enumerate()
            .map(|(index, row)| Bar::from_row(index, row))
            .collect::<Result<Vec<_>, _>>()?;
        self.run_bars(&bars, signals)
    }

    /// [`Self::run`] on bars whose prices are already decimals.
    ///
    /// # Errors
    ///
    /// [`EngineError::InvalidInput`] for misaligned or empty input, a lot
    /// size that is not a finite decimal, or money arithmetic that does not
    /// fit a decimal.
    pub fn run_bars(&self, bars: &[Bar], signals: &[i8]) -> Result<SimulationResult, EngineError> {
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
        let lot = money::read(self.lot_size, || "lot_size".to_owned())?;

        let n = bars.len();
        let mut capital = self.initial_capital;
        let mut equity_curve: Vec<Decimal> = Vec::with_capacity(n + 1);
        equity_curve.push(capital);

        let mut in_trade = false;
        let mut entry_price = Decimal::ZERO;
        let mut entry_time = 0i64;
        let mut direction = 0i8;

        let mut trades: Vec<Trade> = Vec::new();
        let mut trade_returns: Vec<f64> = Vec::new();

        // Close the open trade at `exit_price`: commission, then P&L.
        let close = |capital: &mut Decimal,
                     entry_price: Decimal,
                     exit_price: Decimal,
                     direction: i8,
                     bar: usize|
         -> Result<Decimal, EngineError> {
            let pnl = money::sub(exit_price, entry_price)
                .and_then(|change| money::mul(change, Decimal::from(direction)))
                .and_then(|change| money::mul(change, lot))
                .ok_or_else(|| overflow(bar))?;
            *capital = money::sub(*capital, self.commission)
                .and_then(|capital| money::add(capital, pnl))
                .ok_or_else(|| overflow(bar))?;
            Ok(pnl)
        };
        // The trade's return on the equity before it closed.
        let trade_return = |capital: Decimal, prev_equity: Decimal, bar: usize| {
            if prev_equity > Decimal::ZERO {
                money::sub(capital, prev_equity)
                    .map(|change| money::ratio(change, prev_equity))
                    .ok_or_else(|| overflow(bar))
            } else {
                Ok(0.0)
            }
        };

        for i in 0..n - 1 {
            let signal = signals[i];
            let next_bar = &bars[i + 1];
            let next_open = next_bar.open;
            let next_time = next_bar.timestamp;

            if !in_trade && signal != 0 {
                let fill_price = self.fill(next_open, signal > 0, i + 1)?;
                capital = money::sub(capital, self.commission).ok_or_else(|| overflow(i + 1))?;
                entry_price = fill_price;
                entry_time = next_time;
                direction = signal;
                in_trade = true;
            } else if in_trade && signal != 0 && signal != direction {
                // Closing a long sells; closing a short buys back.
                let exit_price = self.fill(next_open, direction < 0, i + 1)?;
                let pnl = close(&mut capital, entry_price, exit_price, direction, i + 1)?;

                let prev_equity = *equity_curve.last().unwrap_or(&self.initial_capital);
                trade_returns.push(trade_return(capital, prev_equity, i + 1)?);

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
            let exit_price = last_bar.close;
            let exit_time = last_bar.timestamp;
            let pnl = close(&mut capital, entry_price, exit_price, direction, n - 1)?;

            let prev_equity = *equity_curve.last().unwrap_or(&self.initial_capital);
            trade_returns.push(trade_return(capital, prev_equity, n - 1)?);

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

        let total_pnl = money::sub(capital, self.initial_capital).ok_or_else(|| overflow(n - 1))?;
        let total_trades = trades.len();
        let win_count = trades.iter().filter(|t| t.pnl > Decimal::ZERO).count();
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

/// The EMA of `values` from `flinttrade_core`'s `Ema` (`k = 2 / (period + 1)`,
/// seeded with the mean of the first `period` values): `None` until seeded,
/// and all `None` for period 0 or a series shorter than the period.
fn compute_ema(values: &[f64], period: usize) -> Vec<Option<f64>> {
    let Ok(mut ema) = Ema::new(period) else {
        return vec![None; values.len()];
    };
    values.iter().map(|&value| ema.update(value)).collect()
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
