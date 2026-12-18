//! Pairs trading strategy with OLS cointegration signal.
//!
//! The strategy tracks the spread between two instruments and generates
//! entry/exit signals based on Z-score thresholds:
//!
//! - Entry long spread (long leg1, short leg2): Z-score < −entry_z
//! - Entry short spread (short leg1, long leg2): Z-score >  entry_z
//! - Exit position:                              |Z-score| < exit_z
//!
//! Hedge ratio is computed by rolling OLS regression of `leg1` on `leg2`.
//!
//! The regression and the Z-score are statistics on the closes as doubles.
//! Fills, commissions, P&L and equity are exact decimals ([`crate::money`]);
//! leg two's quantity is the lot size times the hedge ratio, a float estimate
//! read through its shortest text, so its P&L is the one figure rounded (at
//! 28 places, as `rust_decimal` multiplies).
//!
//! # Example
//! ```python
//! from tick_engine import PairsStrategy
//!
//! strat = PairsStrategy("HDFC_ICICI", entry_z=2.0, exit_z=0.5, lookback=20)
//! ticks_a = [[ts, o, h, l, c, v], ...]
//! ticks_b = [[ts, o, h, l, c, v], ...]
//! result = strat.run(ticks_a, ticks_b)
//! print(result)
//! ```

use flinttrade_core::Decimal;

use crate::errors::EngineError;
use crate::metrics::{
    avg_win_loss_ratio, max_consecutive_streaks, max_drawdown_frac, omega_ratio, payoff_ratio,
    recovery_factor, sharpe_ratio, sortino_ratio, sqn,
};
use crate::money;
use crate::types::{BacktestResult, Signal, Tick};

// ---------------------------------------------------------------------------
// Strategy trait
// ---------------------------------------------------------------------------

/// Core strategy interface: receive one tick, emit zero or more signals.
pub trait Strategy {
    fn on_tick(&mut self, tick: &Tick) -> Vec<Signal>;
    fn name(&self) -> &str;
}

// ---------------------------------------------------------------------------
// PairsStrategy
// ---------------------------------------------------------------------------

/// Pairs trading strategy driven by Z-score on the OLS spread.
///
/// Maintains a rolling window of prices for both legs and computes the
/// hedge ratio via simple linear regression. The Z-score of the residual
/// series triggers entries and exits.
pub struct PairsStrategy {
    /// Display name / identifier.
    name: String,
    /// Entry Z-score threshold (absolute value).
    entry_z: f64,
    /// Exit Z-score threshold (absolute value, must be < entry_z).
    exit_z: f64,
    /// Lookback window for OLS and Z-score calculation.
    lookback: usize,
    /// Lot size per leg (a quantity, not money).
    lot_size: f64,
    /// Per-trade commission (INR flat).
    commission: Decimal,
    /// One-way slippage fraction.
    slippage_pct: Decimal,

    // ---- internal mutable state ----
    leg1_prices: Vec<f64>,
    leg2_prices: Vec<f64>,
    /// Current open position: 1 = long spread, -1 = short spread, 0 = flat.
    position: i8,
    entry_leg1_price: Decimal,
    entry_leg2_price: Decimal,
    entry_time: i64,
    /// Accumulated hedge ratio for position sizing.
    hedge_ratio: f64,
}

impl PairsStrategy {
    pub fn new(
        name: String,
        entry_z: f64,
        exit_z: f64,
        lookback: usize,
        lot_size: f64,
        commission: Decimal,
        slippage_pct: Decimal,
    ) -> Self {
        PairsStrategy {
            name,
            entry_z,
            exit_z,
            lookback,
            lot_size,
            commission,
            slippage_pct,
            leg1_prices: Vec::with_capacity(lookback + 1),
            leg2_prices: Vec::with_capacity(lookback + 1),
            position: 0,
            entry_leg1_price: Decimal::ZERO,
            entry_leg2_price: Decimal::ZERO,
            entry_time: 0,
            hedge_ratio: 1.0,
        }
    }

    /// Run a full backtest across two aligned bar series.
    ///
    /// Each bar is `[timestamp, open, high, low, close, volume]`, its prices
    /// read through their shortest decimal text. Both lists must have the
    /// same length.
    pub fn run(
        &mut self,
        leg1_bars: Vec<[f64; 6]>,
        leg2_bars: Vec<[f64; 6]>,
        initial_capital: Decimal,
    ) -> Result<BacktestResult, EngineError> {
        if leg1_bars.len() != leg2_bars.len() {
            return Err(EngineError::invalid_input(format!(
                "leg1_bars ({}) and leg2_bars ({}) must have equal length",
                leg1_bars.len(),
                leg2_bars.len()
            )));
        }
        if leg1_bars.is_empty() {
            return Err(EngineError::invalid_input("bar lists cannot be empty"));
        }

        let n = leg1_bars.len();
        let ticks = |bars: &[[f64; 6]], leg: &str| {
            bars.iter()
                .enumerate()
                .map(|(i, b)| {
                    let price = |column: usize, field: &str| {
                        money::read(b[column], || format!("{leg}[{i}] {field}"))
                    };
                    Ok(Tick::new(
                        b[0] as i64,
                        price(1, "open")?,
                        price(2, "high")?,
                        price(3, "low")?,
                        price(4, "close")?,
                        b[5],
                    ))
                })
                .collect::<Result<Vec<_>, EngineError>>()
        };
        let leg1 = ticks(&leg1_bars, "leg1_bars")?;
        let leg2 = ticks(&leg2_bars, "leg2_bars")?;
        let lot = money::read(self.lot_size, || "lot_size".to_owned())?;

        let mut capital = initial_capital;
        let mut equity_curve = Vec::with_capacity(n + 1);
        equity_curve.push(capital);

        // Trade-level tracking
        let mut trade_pnls: Vec<Decimal> = Vec::new();
        let mut trade_returns: Vec<f64> = Vec::new();

        // Reset strategy state
        self.reset_state();

        let both_legs = money::mul(self.commission, Decimal::TWO);
        let up = money::add(Decimal::ONE, self.slippage_pct);
        let down = money::sub(Decimal::ONE, self.slippage_pct);
        let return_on = |pnl: Decimal| {
            if initial_capital > Decimal::ZERO {
                money::ratio(pnl, initial_capital)
            } else {
                0.0
            }
        };

        for i in 0..n {
            let t1 = &leg1[i];
            let t2 = &leg2[i];

            // Update internal price buffers
            self.push_prices(money::to_f64(t1.close), money::to_f64(t2.close));

            // Get the signal from the strategy core
            let signal = self.compute_signal(t1, t2);

            match signal {
                // Flat → open long spread (buy leg 1, sell leg 2)
                (0, desired @ (1 | -1)) => {
                    let (leg1_side, leg2_side) = if desired > 0 { (up, down) } else { (down, up) };
                    let entry = (|| {
                        Some((
                            money::sub(capital, both_legs?)?,
                            money::mul(t1.close, leg1_side?)?,
                            money::mul(t2.close, leg2_side?)?,
                        ))
                    })();
                    let (after, leg1_price, leg2_price) = entry.ok_or_else(|| overflow(i))?;
                    capital = after;
                    self.position = desired;
                    self.entry_leg1_price = leg1_price;
                    self.entry_leg2_price = leg2_price;
                    self.entry_time = t1.timestamp;
                }
                // Any open position → close on reversion
                (_, 0) if self.position != 0 => {
                    let pnl = self.close_position(t1.close, t2.close, lot, &mut capital, i)?;
                    trade_pnls.push(pnl);
                    trade_returns.push(return_on(pnl));
                }
                _ => {}
            }

            equity_curve.push(capital);
        }

        // Force-close at the end
        if self.position != 0 {
            let last = n - 1;
            let pnl =
                self.close_position(leg1[last].close, leg2[last].close, lot, &mut capital, last)?;
            trade_pnls.push(pnl);
            trade_returns.push(return_on(pnl));
        }
        equity_curve.push(capital);

        let total_pnl = money::sub(capital, initial_capital).ok_or_else(|| overflow(n - 1))?;
        let total_trades = trade_pnls.len();
        let win_count = trade_pnls.iter().filter(|p| **p > Decimal::ZERO).count();
        let win_rate = if total_trades > 0 {
            win_count as f64 / total_trades as f64
        } else {
            0.0
        };

        let max_dd = max_drawdown_frac(&equity_curve);
        let max_dd_abs = max_dd * money::to_f64(initial_capital);

        let (mcw, mcl) = max_consecutive_streaks(&trade_pnls);

        Ok(BacktestResult {
            strategy_name: self.name.clone(),
            total_pnl,
            sharpe_ratio: sharpe_ratio(&trade_returns),
            sortino_ratio: sortino_ratio(&trade_returns),
            max_drawdown: max_dd,
            win_rate,
            total_trades,
            equity_curve,
            omega_ratio: omega_ratio(&trade_returns),
            sqn: sqn(&trade_returns),
            payoff_ratio: payoff_ratio(&trade_returns),
            recovery_factor: recovery_factor(money::to_f64(total_pnl), max_dd_abs),
            max_consecutive_wins: mcw,
            max_consecutive_losses: mcl,
            avg_win_loss_ratio: avg_win_loss_ratio(&trade_pnls),
        })
    }

    /// Entry Z-score threshold.
    pub fn entry_z(&self) -> f64 {
        self.entry_z
    }

    /// Exit Z-score threshold.
    pub fn exit_z(&self) -> f64 {
        self.exit_z
    }

    /// Lookback window in bars.
    pub fn lookback(&self) -> usize {
        self.lookback
    }

    fn reset_state(&mut self) {
        self.leg1_prices.clear();
        self.leg2_prices.clear();
        self.position = 0;
        self.entry_leg1_price = Decimal::ZERO;
        self.entry_leg2_price = Decimal::ZERO;
        self.entry_time = 0;
        self.hedge_ratio = 1.0;
    }

    /// Append close prices to the rolling window.
    fn push_prices(&mut self, p1: f64, p2: f64) {
        self.leg1_prices.push(p1);
        self.leg2_prices.push(p2);
        if self.leg1_prices.len() > self.lookback {
            self.leg1_prices.remove(0);
            self.leg2_prices.remove(0);
        }
    }

    /// Compute desired position change.
    /// Returns `(current_position, desired_position)`.
    fn compute_signal(&mut self, t1: &Tick, t2: &Tick) -> (i8, i8) {
        if self.leg1_prices.len() < self.lookback {
            return (self.position, self.position); // warm-up period
        }

        let (hedge, residuals) = self.ols_residuals();
        self.hedge_ratio = hedge;

        let z = zscore(&residuals);
        let last_z = *residuals.last().map(|_| &z).unwrap_or(&0.0);

        // Compute the actual z-score of the last residual using rolling stats
        let n = residuals.len() as f64;
        let mean_r = residuals.iter().sum::<f64>() / n;
        let std_r = (residuals.iter().map(|r| (r - mean_r).powi(2)).sum::<f64>()
            / (n - 1.0).max(1.0))
        .sqrt();
        let current_spread = money::to_f64(t1.close) - hedge * money::to_f64(t2.close);
        let z_score = if std_r > 1e-10 {
            (current_spread - mean_r) / std_r
        } else {
            0.0
        };

        let _ = last_z; // suppress warning

        let desired = if self.position == 0 {
            if z_score < -self.entry_z {
                1 // spread below mean → buy spread (long leg1, short leg2)
            } else if z_score > self.entry_z {
                -1 // spread above mean → sell spread (short leg1, long leg2)
            } else {
                0
            }
        } else {
            // Exit when spread reverts to mean
            if z_score.abs() < self.exit_z {
                0
            } else {
                self.position as i32 as i8
            }
        };

        (self.position, desired)
    }

    /// OLS regression of leg1 on leg2. Returns (beta, residuals).
    fn ols_residuals(&self) -> (f64, Vec<f64>) {
        let x = &self.leg2_prices;
        let y = &self.leg1_prices;
        let n = x.len() as f64;

        let sum_x: f64 = x.iter().sum();
        let sum_y: f64 = y.iter().sum();
        let sum_xy: f64 = x.iter().zip(y.iter()).map(|(xi, yi)| xi * yi).sum();
        let sum_x2: f64 = x.iter().map(|xi| xi * xi).sum();

        let denom = n * sum_x2 - sum_x * sum_x;
        let beta = if denom.abs() > 1e-10 {
            (n * sum_xy - sum_x * sum_y) / denom
        } else {
            1.0
        };
        let alpha = (sum_y - beta * sum_x) / n;

        let residuals: Vec<f64> = y
            .iter()
            .zip(x.iter())
            .map(|(yi, xi)| yi - alpha - beta * xi)
            .collect();

        (beta.max(0.01), residuals)
    }

    /// Close current position and return realised P&L.
    fn close_position(
        &mut self,
        leg1_exit: Decimal,
        leg2_exit: Decimal,
        lot: Decimal,
        capital: &mut Decimal,
        bar: usize,
    ) -> Result<Decimal, EngineError> {
        let up = money::add(Decimal::ONE, self.slippage_pct);
        let down = money::sub(Decimal::ONE, self.slippage_pct);
        // Long spread exit: sell leg1, buy leg2; short spread the reverse.
        let (leg1_side, leg2_side) = if self.position > 0 {
            (down, up)
        } else {
            (up, down)
        };
        let position = Decimal::from(self.position);
        // The hedge ratio is an estimate, floored at 0.01, so it is finite and
        // its shortest text is short enough to read.
        let hedge = money::from_f64(self.hedge_ratio);
        let pnl = (|| {
            let l1_exit = money::mul(leg1_exit, leg1_side?)?;
            let l2_exit = money::mul(leg2_exit, leg2_side?)?;
            let leg1_pnl = money::mul(
                money::mul(money::sub(l1_exit, self.entry_leg1_price)?, position)?,
                lot,
            )?;
            let leg2_quantity_pnl = money::mul(
                money::mul(money::sub(l2_exit, self.entry_leg2_price)?, -position)?,
                lot,
            )?;
            // The one rounded product: a fractional quantity from a float.
            let leg2_pnl = leg2_quantity_pnl.checked_mul(hedge?)?;
            let gross = money::add(leg1_pnl, leg2_pnl)?;
            money::sub(gross, money::mul(self.commission, Decimal::TWO)?)
        })()
        .ok_or_else(|| overflow(bar))?;

        *capital = money::add(*capital, pnl).ok_or_else(|| overflow(bar))?;
        self.position = 0;
        Ok(pnl)
    }
}

impl Strategy for PairsStrategy {
    fn on_tick(&mut self, tick: &Tick) -> Vec<Signal> {
        // Single-leg interface: not the primary entry point for pairs;
        // use `run()` for the full simulation. This method is provided for
        // completeness with the `Strategy` trait.
        let close = money::to_f64(tick.close);
        self.push_prices(close, close);
        Vec::new()
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// The first bar whose money arithmetic does not fit a decimal.
fn overflow(bar: usize) -> EngineError {
    EngineError::invalid_input(format!(
        "money arithmetic does not fit a decimal at bar {bar}"
    ))
}

/// Z-score of the last element of a series.
fn zscore(series: &[f64]) -> f64 {
    if series.len() < 2 {
        return 0.0;
    }
    let n = series.len() as f64;
    let mean = series.iter().sum::<f64>() / n;
    let std = (series.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    if std < 1e-10 {
        return 0.0;
    }
    let last = *series.last().unwrap();
    (last - mean) / std
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn make_bars(prices: &[f64]) -> Vec<[f64; 6]> {
        prices
            .iter()
            .enumerate()
            .map(|(i, &p)| [i as f64, p, p + 1.0, p - 1.0, p, 1000.0])
            .collect()
    }

    #[test]
    fn test_pairs_run_shape() {
        let mut strat = PairsStrategy::new(
            "TEST_PAIR".to_string(),
            2.0,
            0.5,
            10,
            1.0,
            Decimal::from(20),
            Decimal::new(1, 3),
        );

        let leg1: Vec<f64> = (0..50).map(|i| 100.0 + (i as f64) * 0.1).collect();
        let leg2: Vec<f64> = (0..50).map(|i| 50.0 + (i as f64) * 0.05).collect();

        let result = strat
            .run(make_bars(&leg1), make_bars(&leg2), Decimal::from(100_000))
            .unwrap();
        assert_eq!(result.equity_curve.len(), leg1.len() + 2);
        assert_eq!(result.strategy_name, "TEST_PAIR");
    }

    #[test]
    fn test_zscore_zero_on_constant() {
        let series = vec![1.0, 1.0, 1.0, 1.0, 1.0];
        assert_eq!(zscore(&series), 0.0);
    }

    #[test]
    fn test_ols_residuals_returns_hedge() {
        let mut strat = PairsStrategy::new(
            "P".to_string(),
            2.0,
            0.5,
            5,
            1.0,
            Decimal::ZERO,
            Decimal::ZERO,
        );
        // Perfect linear relationship: leg1 = 2 * leg2
        for i in 0..5 {
            strat.push_prices(2.0 * i as f64, i as f64);
        }
        let (beta, _) = strat.ols_residuals();
        assert!((beta - 2.0).abs() < 0.01, "expected beta≈2, got {beta}");
    }

    #[test]
    fn test_mismatched_bar_lengths_error() {
        let mut strat = PairsStrategy::new(
            "P".to_string(),
            2.0,
            0.5,
            10,
            1.0,
            Decimal::from(20),
            Decimal::new(1, 3),
        );
        let r = strat.run(
            make_bars(&[1.0, 2.0]),
            make_bars(&[1.0]),
            Decimal::from(100_000),
        );
        assert!(r.is_err());
    }

    #[test]
    fn test_pairs_money_adds_up_exactly() {
        let mut strat = PairsStrategy::new(
            "P".to_string(),
            1.0,
            0.2,
            10,
            1.0,
            Decimal::from(20),
            Decimal::new(1, 3),
        );
        // Leg one swings about leg two so the spread crosses its bands.
        let leg2: Vec<f64> = (0..80).map(|i| 50.0 + f64::from(i) * 0.05).collect();
        let leg1: Vec<f64> = leg2
            .iter()
            .enumerate()
            .map(|(i, p)| 2.0 * p + if i % 13 < 6 { 1.5 } else { -1.5 })
            .collect();
        let capital = Decimal::from(100_000);
        let result = strat
            .run(make_bars(&leg1), make_bars(&leg2), capital)
            .unwrap();
        assert!(result.total_trades > 0);
        assert_eq!(result.equity_curve.first(), Some(&capital));
        assert_eq!(
            result.equity_curve.last().copied(),
            Some(capital + result.total_pnl)
        );
    }

    #[test]
    fn test_pairs_refuses_a_price_that_is_not_a_decimal() {
        let mut strat = PairsStrategy::new(
            "P".to_string(),
            2.0,
            0.5,
            5,
            1.0,
            Decimal::ZERO,
            Decimal::ZERO,
        );
        let error = strat
            .run(
                make_bars(&[1.0, f64::NAN]),
                make_bars(&[1.0, 2.0]),
                Decimal::from(100),
            )
            .unwrap_err();
        assert!(
            error
                .to_string()
                .starts_with("leg1_bars[1] open must be a finite number")
        );
    }
}
