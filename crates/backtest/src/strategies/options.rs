//! Options strategy: straddle / strangle with Black-Scholes Greeks.
//!
//! Simulates long or short straddle/strangle positions over a historical
//! series.  Each bar supplies the underlying spot price and the call/put
//! premiums for the chosen strikes.  The strategy uses the `Strategy` trait
//! for tick-by-tick operation and exposes a `run()` method for full
//! vectorised backtesting (from Python through `flinttrade-backtest-py`).
//!
//! # Black-Scholes Greeks
//! `delta`, `gamma`, `theta`, `vega`, and `rho` come from
//! `flinttrade_core::options::black_scholes` through [`black_scholes_greeks`],
//! a thin adapter that keeps this engine's call and its answers for inputs
//! the core refuses (docs/RUST.md, "The tick engine").  Implied volatility
//! must be supplied by the caller as implied volatility in the bar data.
//!
//! The Greeks are option maths on doubles. Premiums, fills, commissions, P&L
//! and equity are exact decimals ([`crate::money`]): each bar's spot and
//! premiums are read through their shortest decimal text.
//!
//! # Example
//! ```python
//! from tick_engine import OptionsStrategy, OptionsConfig, OptionStrategyType
//!
//! cfg = OptionsConfig(
//!     strategy_type="straddle",
//!     lot_size=50,
//!     strike_interval=50.0,
//!     short=True,        # sell premium
//!     commission=40.0,   # per leg
//! )
//! strat = OptionsStrategy("NIFTY_STRADDLE", cfg)
//! # spot_bars: [[ts, o, h, l, c, v], ...]
//! # call_bars: [[ts, premium, implied_volatility, delta, gamma, theta], ...]
//! # put_bars:  [[ts, premium, implied_volatility, delta, gamma, theta], ...]
//! result = strat.run(spot_bars, call_bars, put_bars, entries, exits, 100_000.0)
//! ```

use flinttrade_core::Decimal;
use flinttrade_core::options::black_scholes::BlackScholes;
use flinttrade_core::options::{self as core_options, OptionKind, RiskFreeRate};
use flinttrade_core::orders::tick::{TickRounding, round_to_tick};
use time::Date;

use crate::errors::EngineError;
use crate::metrics::{
    avg_win_loss_ratio, max_consecutive_streaks, max_drawdown_frac, omega_ratio, payoff_ratio,
    recovery_factor, sharpe_ratio, sortino_ratio, sqn,
};
use crate::money;
use crate::types::{BacktestResult, Signal, Tick};

use super::pairs::Strategy;

// ---------------------------------------------------------------------------
// Greeks
// ---------------------------------------------------------------------------

/// Computed BSM Greeks for one option.
#[derive(Clone, Debug, Default)]
pub struct Greeks {
    pub delta: f64,
    pub gamma: f64,
    pub theta: f64, // per calendar day
    pub vega: f64,  // per 1% move in IV
    pub rho: f64,
}

impl Greeks {
    /// Every Greek NaN: the answer for an input `flinttrade_core` refuses
    /// (a spot, strike, rate or time that is not finite, or a volatility
    /// that is not a number).
    fn not_a_number() -> Self {
        Self {
            delta: f64::NAN,
            gamma: f64::NAN,
            theta: f64::NAN,
            vega: f64::NAN,
            rho: f64::NAN,
        }
    }
}

impl From<core_options::Greeks> for Greeks {
    fn from(g: core_options::Greeks) -> Self {
        Self {
            delta: g.delta,
            gamma: g.gamma,
            theta: g.theta,
            vega: g.vega,
            rho: g.rho,
        }
    }
}

/// The date this engine's bare rate is carried under. The engine's call and
/// its `OptionsConfig` take a rate with no date (their Python signatures fix
/// that), and Black-Scholes reads only the rate, so the date is a marker,
/// never read.
const UNDATED: Date = Date::MIN;

/// Black-Scholes Greeks on spot, from `flinttrade_core`.
///
/// Args:
///     spot: Underlying price.
///     strike: Option strike price.
///     r: Risk-free rate (annual, e.g. 0.065 = 6.5%).
///     implied_volatility: Implied volatility (annual, e.g. 0.20 = 20%).
///     t: Time to expiry in **years**.
///     is_call: true for call, false for put.
///
/// The core's conventions: theta per calendar day (365), vega and rho per
/// point (0.01), the normal distribution to about 1e-15. At or after expiry
/// (`t <= 0`) the option is settled: delta 1 in the money (-1 for a put),
/// 0 otherwise, every other Greek 0 (register rows "Greeks at or after
/// expiry" and "Abramowitz and Stegun normal CDF", signed off 13 Dec 2026).
///
/// Kept from the engine's own copy, where the core would refuse or differ
/// with no signed-off row: a spot or strike at or below zero, or a
/// volatility at or below zero with time left, gives every Greek 0; an input
/// the core refuses (not finite, or a volatility that is not a number) gives
/// every Greek NaN.
pub fn black_scholes_greeks(
    spot: f64,
    strike: f64,
    r: f64,
    implied_volatility: f64,
    t: f64,
    is_call: bool,
) -> Greeks {
    if spot <= 0.0 || strike <= 0.0 {
        return Greeks::default();
    }
    let kind = if is_call {
        OptionKind::Call
    } else {
        OptionKind::Put
    };
    if t <= 0.0 {
        return core_options::Greeks::settled(kind, spot, strike).into();
    }
    if implied_volatility <= 0.0 {
        return Greeks::default();
    }
    let Ok(rate) = RiskFreeRate::new(r, UNDATED) else {
        return Greeks::not_a_number();
    };
    BlackScholes::new(kind, spot, strike, t, rate)
        .and_then(|option| option.greeks(implied_volatility))
        .map_or_else(|_| Greeks::not_a_number(), Greeks::from)
}

// ---------------------------------------------------------------------------
// Option strategy types
// ---------------------------------------------------------------------------

/// Which options strategy to backtest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionStrategyType {
    /// ATM call + ATM put (same strike).
    Straddle,
    /// OTM call + OTM put (different strikes).
    Strangle,
}

// ---------------------------------------------------------------------------
// OptionsConfig
// ---------------------------------------------------------------------------

/// Configuration for an options strategy backtest.
#[derive(Clone, Debug)]
pub struct OptionsConfig {
    /// Straddle or Strangle.
    pub strategy_type: OptionStrategyType,
    /// Units per contract (e.g. 50 for NIFTY).
    pub lot_size: usize,
    /// Strike spacing (e.g. 50 for NIFTY).
    pub strike_interval: Decimal,
    /// True = sell premium; false = buy premium.
    pub short: bool,
    /// Flat commission per leg per trade in INR.
    pub commission: Decimal,
    /// One-way slippage fraction.
    pub slippage_pct: Decimal,
    /// Annual risk-free rate (e.g. 0.065).
    pub risk_free_rate: f64,
}

impl Default for OptionsConfig {
    fn default() -> Self {
        Self {
            strategy_type: OptionStrategyType::Straddle,
            lot_size: 50,
            strike_interval: Decimal::from(50),
            short: true,
            commission: Decimal::from(40),
            slippage_pct: Decimal::new(1, 3),
            risk_free_rate: 0.065,
        }
    }
}

impl OptionsConfig {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        strategy_type: OptionStrategyType,
        lot_size: usize,
        strike_interval: Decimal,
        short: bool,
        commission: Decimal,
        slippage_pct: Decimal,
        risk_free_rate: f64,
    ) -> Self {
        Self {
            strategy_type,
            lot_size,
            strike_interval,
            short,
            commission,
            slippage_pct,
            risk_free_rate,
        }
    }
}

// ---------------------------------------------------------------------------
// Internal position state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct OptionPosition {
    entry_call_premium: Decimal,
    entry_put_premium: Decimal,
    #[allow(dead_code)]
    call_strike: Decimal,
    #[allow(dead_code)]
    put_strike: Decimal,
    #[allow(dead_code)]
    entry_time: i64,
    lots: Decimal,
}

// ---------------------------------------------------------------------------
// OptionsStrategy
// ---------------------------------------------------------------------------

/// Options strategy (straddle / strangle) with BSM Greeks tracking.
///
/// Supply entry/exit signals as boolean arrays aligned with the bar series.
pub struct OptionsStrategy {
    name: String,
    config: OptionsConfig,
    position: Option<OptionPosition>,
}

impl OptionsStrategy {
    pub fn new(name: String, config: OptionsConfig) -> Self {
        Self {
            name,
            config,
            position: None,
        }
    }

    /// Run a full options strategy backtest.
    ///
    /// Args:
    ///     spot_bars:  `[ts, open, high, low, close, volume]` per bar.
    ///     call_bars:  `[ts, premium, implied_volatility, dte_years, _unused, _unused]` per bar.
    ///     put_bars:   `[ts, premium, implied_volatility, dte_years, _unused, _unused]` per bar.
    ///     entries:    Boolean list aligned with bars (true = enter at this bar).
    ///     exits:      Boolean list aligned with bars (true = exit at this bar).
    ///     initial_capital: Starting capital in INR.
    ///
    /// The spot close and the premiums are read through their shortest
    /// decimal text; the volatility and the years to expiry stay doubles.
    pub fn run(
        &mut self,
        spot_bars: Vec<[f64; 6]>,
        call_bars: Vec<[f64; 6]>,
        put_bars: Vec<[f64; 6]>,
        entries: Vec<bool>,
        exits: Vec<bool>,
        initial_capital: Decimal,
    ) -> Result<BacktestResult, EngineError> {
        let n = spot_bars.len();
        if call_bars.len() != n || put_bars.len() != n || entries.len() != n || exits.len() != n {
            return Err(EngineError::invalid_input(
                "All input arrays must have equal length",
            ));
        }
        if n == 0 {
            return Err(EngineError::invalid_input("bar arrays cannot be empty"));
        }
        let read = |bars: &[[f64; 6]], column: usize, what: &str| {
            bars.iter()
                .enumerate()
                .map(|(i, bar)| money::read(bar[column], || format!("{what}[{i}]")))
                .collect::<Result<Vec<Decimal>, EngineError>>()
        };
        let spots = read(&spot_bars, 4, "spot_bars close")?;
        let call_premiums = read(&call_bars, 1, "call_bars premium")?;
        let put_premiums = read(&put_bars, 1, "put_bars premium")?;
        let lot_size = Decimal::from(self.config.lot_size);

        let mut capital = initial_capital;
        let mut equity_curve = Vec::with_capacity(n + 1);
        equity_curve.push(capital);

        let mut trade_pnls: Vec<Decimal> = Vec::new();
        let mut trade_returns: Vec<f64> = Vec::new();

        self.position = None;

        // For a short position: P&L = entry_premium - exit_premium (profit from decay)
        // For a long  position: P&L = exit_premium  - entry_premium (profit from rise)
        // sign_pnl = +1 for short (entry - exit), -1 for long (entry - exit reversed)
        // The formula: pnl = sign_pnl * (entry - exit) * lots * lot_size
        let sign_pnl = if self.config.short {
            Decimal::ONE
        } else {
            Decimal::NEGATIVE_ONE
        };
        let return_on = |pnl: Decimal| money::ratio(pnl, initial_capital);

        for i in 0..n {
            let spot = spots[i];
            let call_prem = call_premiums[i];
            let put_prem = put_premiums[i];
            let call_implied_volatility = call_bars[i][2];
            let dte = call_bars[i][3]; // time to expiry in years
            let put_implied_volatility = put_bars[i][2];

            // Compute Greeks for monitoring (not used in simple P&L simulation)
            let spot_f64 = money::to_f64(spot);
            let call_greeks = black_scholes_greeks(
                spot_f64,
                money::to_f64(self.call_strike(spot, i)?),
                self.config.risk_free_rate,
                call_implied_volatility,
                dte,
                true,
            );
            let put_greeks = black_scholes_greeks(
                spot_f64,
                money::to_f64(self.put_strike(spot, i)?),
                self.config.risk_free_rate,
                put_implied_volatility,
                dte,
                false,
            );
            let _ = (call_greeks, put_greeks); // stored for future streaming Greeks output

            // Check exit
            if exits[i]
                && let Some(ref pos) = self.position.take()
            {
                let call_exit = self.exit_price(call_prem, i)?;
                let put_exit = self.exit_price(put_prem, i)?;
                let pnl = self.realised(pos, call_exit, put_exit, sign_pnl, lot_size, i)?;
                capital = money::add(capital, pnl).ok_or_else(|| overflow(i))?;
                trade_pnls.push(pnl);
                trade_returns.push(return_on(pnl));
            }

            // Check entry
            if entries[i] && self.position.is_none() {
                let lots = Decimal::ONE;
                capital =
                    money::sub(capital, self.commissions(lots, i)?).ok_or_else(|| overflow(i))?;

                self.position = Some(OptionPosition {
                    entry_call_premium: self.entry_price(call_prem, i)?,
                    entry_put_premium: self.entry_price(put_prem, i)?,
                    call_strike: self.call_strike(spot, i)?,
                    put_strike: self.put_strike(spot, i)?,
                    entry_time: spot_bars[i][0] as i64,
                    lots,
                });
            }

            // Mark-to-market equity
            let unrealised = match self.position {
                Some(ref pos) => marked(pos, call_prem, put_prem, sign_pnl, lot_size)
                    .ok_or_else(|| overflow(i))?,
                None => Decimal::ZERO,
            };
            equity_curve.push(money::add(capital, unrealised).ok_or_else(|| overflow(i))?);
        }

        // Force-close at end
        if let Some(pos) = self.position.take() {
            let last = n - 1;
            let call_exit = self.exit_price(call_premiums[last], last)?;
            let put_exit = self.exit_price(put_premiums[last], last)?;
            let pnl = self.realised(&pos, call_exit, put_exit, sign_pnl, lot_size, last)?;
            capital = money::add(capital, pnl).ok_or_else(|| overflow(last))?;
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
            recovery_factor: recovery_factor(
                money::to_f64(total_pnl),
                max_dd * money::to_f64(initial_capital),
            ),
            max_consecutive_wins: mcw,
            max_consecutive_losses: mcl,
            avg_win_loss_ratio: avg_win_loss_ratio(&trade_pnls),
        })
    }

    /// The commission on both legs for `lots` lots.
    fn commissions(&self, lots: Decimal, bar: usize) -> Result<Decimal, EngineError> {
        money::mul(self.config.commission, Decimal::TWO)
            .and_then(|both| money::mul(both, lots))
            .ok_or_else(|| overflow(bar))
    }

    /// A closed position's P&L at these exit premiums, less both legs'
    /// commission.
    fn realised(
        &self,
        pos: &OptionPosition,
        call_exit: Decimal,
        put_exit: Decimal,
        sign_pnl: Decimal,
        lot_size: Decimal,
        bar: usize,
    ) -> Result<Decimal, EngineError> {
        let gross =
            marked(pos, call_exit, put_exit, sign_pnl, lot_size).ok_or_else(|| overflow(bar))?;
        money::sub(gross, self.commissions(pos.lots, bar)?).ok_or_else(|| overflow(bar))
    }

    /// The strategy's configuration.
    pub fn config(&self) -> &OptionsConfig {
        &self.config
    }

    /// ATM strike: the spot rounded to the nearest interval, a spot exactly
    /// halfway going away from zero.
    fn atm_strike(&self, spot: Decimal, bar: usize) -> Result<Decimal, EngineError> {
        round_to_tick(spot, self.config.strike_interval, TickRounding::Nearest).map_err(|_| {
            EngineError::invalid_input(format!(
                "strike_interval must be positive and fit the spot at bar {bar}"
            ))
        })
    }

    fn call_strike(&self, spot: Decimal, bar: usize) -> Result<Decimal, EngineError> {
        let atm = self.atm_strike(spot, bar)?;
        match self.config.strategy_type {
            OptionStrategyType::Straddle => Ok(atm),
            // Strangle: call is one interval OTM
            OptionStrategyType::Strangle => {
                money::add(atm, self.config.strike_interval).ok_or_else(|| overflow(bar))
            }
        }
    }

    fn put_strike(&self, spot: Decimal, bar: usize) -> Result<Decimal, EngineError> {
        let atm = self.atm_strike(spot, bar)?;
        match self.config.strategy_type {
            OptionStrategyType::Straddle => Ok(atm),
            // Strangle: put is one interval OTM
            OptionStrategyType::Strangle => {
                money::sub(atm, self.config.strike_interval).ok_or_else(|| overflow(bar))
            }
        }
    }

    /// The premium moved by the slippage against the trader.
    fn slipped(&self, premium: Decimal, up: bool, bar: usize) -> Result<Decimal, EngineError> {
        let factor = if up {
            money::add(Decimal::ONE, self.config.slippage_pct)
        } else {
            money::sub(Decimal::ONE, self.config.slippage_pct)
        };
        factor
            .and_then(|factor| money::mul(premium, factor))
            .ok_or_else(|| overflow(bar))
    }

    fn entry_price(&self, premium: Decimal, bar: usize) -> Result<Decimal, EngineError> {
        // Short entries sell at bid (we receive less); long entries buy at
        // ask (we pay more).
        self.slipped(premium, !self.config.short, bar)
    }

    fn exit_price(&self, premium: Decimal, bar: usize) -> Result<Decimal, EngineError> {
        // On exit, direction reverses: a short buys back at ask.
        self.slipped(premium, self.config.short, bar)
    }
}

/// The position's P&L with both legs at these premiums, before commission.
fn marked(
    pos: &OptionPosition,
    call_premium: Decimal,
    put_premium: Decimal,
    sign_pnl: Decimal,
    lot_size: Decimal,
) -> Option<Decimal> {
    let leg = |entry: Decimal, now: Decimal| {
        money::mul(
            money::mul(money::mul(sign_pnl, money::sub(entry, now)?)?, pos.lots)?,
            lot_size,
        )
    };
    money::add(
        leg(pos.entry_call_premium, call_premium)?,
        leg(pos.entry_put_premium, put_premium)?,
    )
}

/// The first bar whose money arithmetic does not fit a decimal.
fn overflow(bar: usize) -> EngineError {
    EngineError::invalid_input(format!(
        "money arithmetic does not fit a decimal at bar {bar}"
    ))
}

impl Strategy for OptionsStrategy {
    fn on_tick(&mut self, _tick: &Tick) -> Vec<Signal> {
        Vec::new()
    }

    fn name(&self) -> &str {
        &self.name
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_greeks_settle_at_expiry() {
        let itm = black_scholes_greeks(19500.0, 19400.0, 0.065, 0.15, 0.0, true);
        assert_eq!(
            (itm.delta, itm.gamma, itm.theta, itm.vega, itm.rho),
            (1.0, 0.0, 0.0, 0.0, 0.0)
        );
        let put = black_scholes_greeks(19500.0, 19600.0, 0.065, 0.15, -0.01, false);
        assert_eq!(put.delta, -1.0);
        let atm = black_scholes_greeks(19500.0, 19500.0, 0.065, 0.15, 0.0, true);
        assert_eq!(atm.delta, 0.0);
    }

    #[test]
    fn test_greeks_keep_the_engine_answers_for_refused_inputs() {
        let zero = black_scholes_greeks(0.0, 19500.0, 0.065, 0.15, 0.1, true);
        assert_eq!((zero.delta, zero.gamma, zero.rho), (0.0, 0.0, 0.0));
        let flat = black_scholes_greeks(19500.0, 19400.0, 0.065, 0.0, 0.1, true);
        assert_eq!((flat.delta, flat.theta, flat.rho), (0.0, 0.0, 0.0));
        let nan = black_scholes_greeks(f64::NAN, 19500.0, 0.065, 0.15, 0.1, true);
        assert!(nan.delta.is_nan() && nan.gamma.is_nan() && nan.rho.is_nan());
    }

    #[test]
    fn test_greeks_are_core_black_scholes() {
        let ours = black_scholes_greeks(24000.0, 24200.0, 0.065, 0.15, 0.05, false);
        let rate = RiskFreeRate::new(0.065, UNDATED).unwrap();
        let core = BlackScholes::new(OptionKind::Put, 24000.0, 24200.0, 0.05, rate)
            .unwrap()
            .greeks(0.15)
            .unwrap();
        assert_eq!(
            (ours.delta, ours.gamma, ours.theta, ours.vega, ours.rho),
            (core.delta, core.gamma, core.theta, core.vega, core.rho)
        );
    }

    #[test]
    fn test_greeks_call_delta_range() {
        let g = black_scholes_greeks(19500.0, 19500.0, 0.065, 0.15, 0.1, true);
        // ATM call delta is around 0.5
        assert!(g.delta > 0.4 && g.delta < 0.6, "ATM delta={}", g.delta);
    }

    #[test]
    fn test_greeks_put_delta_range() {
        let g = black_scholes_greeks(19500.0, 19500.0, 0.065, 0.15, 0.1, false);
        // ATM put delta is around -0.5
        assert!(
            g.delta > -0.6 && g.delta < -0.4,
            "ATM put delta={}",
            g.delta
        );
    }

    #[test]
    fn test_greeks_gamma_positive() {
        let g = black_scholes_greeks(19500.0, 19500.0, 0.065, 0.15, 0.1, true);
        assert!(g.gamma > 0.0);
    }

    #[test]
    fn test_greeks_theta_negative_long_call() {
        // Theta should be negative for a long call (time decay)
        let g = black_scholes_greeks(19500.0, 19500.0, 0.065, 0.15, 0.25, true);
        assert!(
            g.theta < 0.0,
            "Long call theta should be negative, got {}",
            g.theta
        );
    }

    #[test]
    fn test_options_run_shape() {
        let cfg = OptionsConfig::default();
        let mut strat = OptionsStrategy::new("NIFTY_STRADDLE".to_string(), cfg);

        let n = 30;
        let spot: Vec<[f64; 6]> = (0..n)
            .map(|i| [i as f64, 19500.0, 19520.0, 19480.0, 19500.0, 100.0])
            .collect();
        let call: Vec<[f64; 6]> = (0..n)
            .map(|i| [i as f64, 200.0 - i as f64, 0.15, 0.1, 0.0, 0.0])
            .collect();
        let put: Vec<[f64; 6]> = (0..n)
            .map(|i| [i as f64, 200.0 - i as f64 * 0.5, 0.15, 0.1, 0.0, 0.0])
            .collect();

        let mut entries = vec![false; n];
        entries[5] = true;
        let mut exits = vec![false; n];
        exits[20] = true;

        let result = strat
            .run(spot, call, put, entries, exits, Decimal::from(100_000))
            .unwrap();
        assert_eq!(result.strategy_name, "NIFTY_STRADDLE");
        assert_eq!(result.total_trades, 1);
        // Sold at 195 and 197.5 less 0.1% slippage, bought back at 180 and
        // 190 plus 0.1%, 50 units, 40 a leg on the way in and out:
        // (194.805 - 180.18 + 197.3025 - 190.19) × 50 - 160.
        assert_eq!(result.total_pnl, "926.8750".parse::<Decimal>().unwrap());
        assert_eq!(
            result.equity_curve.last().copied(),
            Some(Decimal::from(100_000) + result.total_pnl)
        );
    }

    #[test]
    fn test_atm_strike_rounding() {
        let cfg = OptionsConfig::default(); // strike_interval = 50
        let strat = OptionsStrategy::new("X".to_string(), cfg);
        assert_eq!(
            strat.atm_strike(Decimal::from(19834), 0).unwrap(),
            Decimal::from(19850)
        );
        assert_eq!(
            strat.atm_strike(Decimal::from(19810), 0).unwrap(),
            Decimal::from(19800)
        );
        // Halfway goes away from zero, as f64::round did.
        assert_eq!(
            strat.atm_strike(Decimal::from(19825), 0).unwrap(),
            Decimal::from(19850)
        );
    }
}
