//! Multi-leg spread strategy with parallel batch execution via Rayon.
//!
//! Supports: Straddle, Strangle, Vertical (Bull/Bear Call/Put),
//! Iron Condor, Iron Butterfly, and arbitrary Custom spreads.
//!
//! `run_batch()` executes multiple `SpreadBacktest` instances in parallel
//! using Rayon, enabling fast parameter sweeps across many configurations.
//!
//! The configuration and the premiums arrive as floats, the way Python gives
//! them. Once they pass the checks, each is read through its shortest decimal
//! text and every fee, P&L and equity figure is an exact decimal
//! ([`crate::money`]); a figure that does not fit a decimal is refused.
//!
//! # Example
//! ```python
//! from tick_engine import LegConfig, OptionType, SpreadBacktest, SpreadConfig
//!
//! cfg = SpreadConfig(initial_capital=100_000.0, max_loss=5000.0)
//! cfg.add_leg(LegConfig(OptionType.Call, strike=19800.0, quantity=-1, lot_size=50))
//! cfg.add_leg(LegConfig(OptionType.Put, strike=19800.0, quantity=-1, lot_size=50))
//!
//! backtest = SpreadBacktest("SHORT_STRADDLE", cfg)
//!
//! ts = [1, 2]
//! call_p = [10.0, 8.0]
//! put_p = [12.0, 9.0]
//! entries = [True, False]
//! exits = [False, True]
//!
//! result = backtest.run(ts, [call_p, put_p], entries, exits)
//! assert result.total_trades == 1
//! print(result.total_pnl)   # a decimal.Decimal
//! ```

use rayon::prelude::*;

use flinttrade_core::Decimal;

use crate::errors::EngineError;
use crate::metrics::{
    avg_win_loss_ratio, max_consecutive_streaks, max_drawdown_frac, omega_ratio, payoff_ratio,
    recovery_factor, sharpe_ratio, sortino_ratio, sqn,
};
use crate::money;
use crate::types::BacktestResult;

// ---------------------------------------------------------------------------
// Option type
// ---------------------------------------------------------------------------

/// Whether a spread leg is a call or a put.
///
/// Use `OptionType.Call` or `OptionType.Put` when constructing a `LegConfig`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionType {
    Call,
    Put,
}

// ---------------------------------------------------------------------------
// LegConfig
// ---------------------------------------------------------------------------

/// Configuration for a single leg of a spread.
#[derive(Clone, Debug)]
pub struct LegConfig {
    /// `OptionType.Call` or `OptionType.Put`.
    pub option_type: OptionType,
    /// Strike price.
    pub strike: f64,
    /// Signed quantity: positive = long, negative = short.
    pub quantity: i32,
    /// Lot size (units per contract).
    pub lot_size: usize,
}

impl LegConfig {
    pub fn new(option_type: OptionType, strike: f64, quantity: i32, lot_size: usize) -> Self {
        LegConfig {
            option_type,
            strike,
            quantity,
            lot_size,
        }
    }

    /// True when the leg is a long position.
    pub fn is_long(&self) -> bool {
        self.quantity > 0
    }

    /// True when the leg is a short position.
    pub fn is_short(&self) -> bool {
        self.quantity < 0
    }
}

// ---------------------------------------------------------------------------
// SpreadConfig
// ---------------------------------------------------------------------------

/// Configuration for a multi-leg spread backtest.
#[derive(Clone, Debug)]
pub struct SpreadConfig {
    /// Starting capital in INR.
    pub initial_capital: f64,
    /// Percentage fee per premium unit (e.g. 0.001 = 0.1%).
    pub fees: f64,
    /// Maximum loss per spread position (INR). None = unlimited.
    pub max_loss: Option<f64>,
    /// Profit target per spread position (INR). None = none.
    pub target_profit: Option<f64>,
    /// Leg definitions.
    pub legs: Vec<LegConfig>,
}

impl Default for SpreadConfig {
    fn default() -> Self {
        Self {
            initial_capital: 100_000.0,
            fees: 0.001,
            max_loss: None,
            target_profit: None,
            legs: Vec::new(),
        }
    }
}

impl SpreadConfig {
    pub fn new(
        initial_capital: f64,
        fees: f64,
        max_loss: Option<f64>,
        target_profit: Option<f64>,
    ) -> Self {
        Self {
            initial_capital,
            fees,
            max_loss,
            target_profit,
            legs: Vec::new(),
        }
    }

    /// Append a leg to the spread definition.
    pub fn add_leg(&mut self, leg: LegConfig) {
        self.legs.push(leg);
    }
}

// ---------------------------------------------------------------------------
// Money: the checked inputs as exact decimals
// ---------------------------------------------------------------------------

/// One leg's sizes as decimals.
#[derive(Clone, Copy, Debug)]
struct MoneyLeg {
    /// Signed quantity: positive = long, negative = short.
    quantity: Decimal,
    /// The quantity without its sign.
    size: Decimal,
    /// Units per contract.
    lot_size: Decimal,
}

/// A spread's money, read exactly from its configuration.
#[derive(Clone, Debug)]
struct Money {
    initial_capital: Decimal,
    fees: Decimal,
    max_loss: Option<Decimal>,
    target_profit: Option<Decimal>,
    legs: Vec<MoneyLeg>,
}

/// Spread inputs that passed every check, with the money and the premiums
/// read as exact decimals.
#[derive(Clone, Debug)]
struct CheckedSpread {
    money: Money,
    premiums: Vec<Vec<Decimal>>,
}

/// A float input as an exact decimal, or the error naming it.
fn read_figure(value: f64, name: impl FnOnce() -> String) -> Result<Decimal, EngineError> {
    money::from_f64(value).ok_or_else(|| {
        invalid_spread_input(format!("{} must fit a decimal (at most 28 places)", name()))
    })
}

fn read_money(config: &SpreadConfig) -> Result<Money, EngineError> {
    let optional = |value: Option<f64>, name: &'static str| {
        value
            .map(|value| read_figure(value, || name.to_string()))
            .transpose()
    };
    Ok(Money {
        initial_capital: read_figure(config.initial_capital, || "initial_capital".into())?,
        fees: read_figure(config.fees, || "fees".into())?,
        max_loss: optional(config.max_loss, "max_loss")?,
        target_profit: optional(config.target_profit, "target_profit")?,
        legs: config
            .legs
            .iter()
            .map(|leg| MoneyLeg {
                quantity: Decimal::from(leg.quantity),
                size: Decimal::from(leg.quantity.unsigned_abs()),
                lot_size: Decimal::from(leg.lot_size),
            })
            .collect(),
    })
}

/// Every premium as an exact decimal; the first one that does not fit, by
/// series then bar, is the error.
fn read_premiums(legs_premiums: &[Vec<f64>]) -> Result<Vec<Vec<Decimal>>, EngineError> {
    let series: Vec<Result<Vec<Decimal>, usize>> = legs_premiums
        .par_iter()
        .map(|series| {
            series
                .iter()
                .enumerate()
                .map(|(bar_index, &premium)| money::from_f64(premium).ok_or(bar_index))
                .collect()
        })
        .collect();
    series
        .into_iter()
        .enumerate()
        .map(|(series_index, read)| {
            read.map_err(|bar_index| {
                invalid_spread_input(format!(
                    "legs_premiums[{series_index}][{bar_index}] must fit a decimal (at most 28 places)"
                ))
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Internal position state
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct LegState {
    entry_premium: Decimal,
    current_premium: Decimal,
    leg: MoneyLeg,
}

impl LegState {
    fn new(leg: MoneyLeg, entry_premium: Decimal) -> Self {
        Self {
            entry_premium,
            current_premium: entry_premium,
            leg,
        }
    }

    /// Unrealised P&L for this leg.
    ///
    /// Short legs (quantity < 0) profit when premiums fall:
    ///   pnl = qty * (current - entry) * lot_size
    ///       = (-1) * (−75) * 50 = +3750  ← correct profit
    ///
    /// Long legs (quantity > 0) profit when premiums rise:
    ///   pnl = (+1) * (+75) * 50 = +3750  ← correct profit
    fn unrealised_pnl(&self) -> Result<Decimal, EngineError> {
        leg_unrealised_pnl(&self.leg, self.entry_premium, self.current_premium)
    }
}

#[derive(Clone, Debug)]
struct SpreadPosition {
    legs: Vec<LegState>,
    #[allow(dead_code)]
    entry_idx: usize,
    #[allow(dead_code)]
    entry_time: i64,
    /// Net entry premium (positive = credit spread, negative = debit spread).
    #[allow(dead_code)]
    entry_net_premium: Decimal,
}

impl SpreadPosition {
    fn new(legs: Vec<LegState>, entry_idx: usize, entry_time: i64) -> Result<Self, EngineError> {
        let entry_net_premium = legs.iter().try_fold(Decimal::ZERO, |total, leg| {
            let quantity_adjusted = checked(money::mul(leg.entry_premium, leg.leg.quantity))?;
            let leg_value = checked(money::mul(quantity_adjusted, leg.leg.lot_size))?;
            checked(money::add(total, leg_value))
        })?;
        Ok(Self {
            legs,
            entry_idx,
            entry_time,
            entry_net_premium,
        })
    }

    fn total_unrealised_pnl(&self) -> Result<Decimal, EngineError> {
        self.legs.iter().try_fold(Decimal::ZERO, |total, leg| {
            checked(money::add(total, leg.unrealised_pnl()?))
        })
    }

    fn update_premiums(&mut self, premiums: &[Decimal]) {
        for (leg, &p) in self.legs.iter_mut().zip(premiums.iter()) {
            leg.current_premium = p;
        }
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
#[derive(Clone)]
pub struct SpreadBacktest {
    name: String,
    config: SpreadConfig,
}

impl SpreadBacktest {
    pub fn new(name: String, config: SpreadConfig) -> Self {
        Self { name, config }
    }

    /// The backtest's name, as given at construction.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The spread definition this backtest runs.
    pub fn config(&self) -> &SpreadConfig {
        &self.config
    }

    /// Run a checked spread backtest from Rust-owned aligned inputs.
    pub fn run(
        &self,
        timestamps: Vec<i64>,
        legs_premiums: Vec<Vec<f64>>,
        entries: Vec<bool>,
        exits: Vec<bool>,
    ) -> Result<BacktestResult, EngineError> {
        let checked = validate_inputs(&self.config, &timestamps, &legs_premiums, &entries, &exits)?;
        self.simulate_inner(&timestamps, &checked, &entries, &exits)
    }

    /// Core simulation logic (pure Rust, no PyO3 dependency).
    fn simulate_inner(
        &self,
        timestamps: &[i64],
        checked_inputs: &CheckedSpread,
        entries: &[bool],
        exits: &[bool],
    ) -> Result<BacktestResult, EngineError> {
        let n = timestamps.len();
        let money = &checked_inputs.money;
        let legs_premiums = &checked_inputs.premiums;
        let initial_capital = money.initial_capital;

        let mut capital = initial_capital;
        let mut position: Option<SpreadPosition> = None;
        let mut equity_curve = Vec::with_capacity(n + 1);
        equity_curve.push(capital);

        let mut trade_pnls: Vec<Decimal> = Vec::new();
        let mut trade_returns: Vec<f64> = Vec::new();
        let mut prev_equity = capital;

        for i in 0..n {
            let current_premiums: Vec<Decimal> = legs_premiums.iter().map(|s| s[i]).collect();

            // Update mark-to-market
            if let Some(ref mut pos) = position {
                pos.update_premiums(&current_premiums);
            }

            let unrealised = match position.as_ref() {
                Some(position) => position.total_unrealised_pnl()?,
                None => Decimal::ZERO,
            };

            // Determine if we should exit
            let should_exit = position.is_some()
                && (exits[i]
                    || breaches_max_loss(money, unrealised)
                    || reaches_target_profit(money, unrealised));

            if should_exit && let Some(pos) = position.take() {
                let gross_pnl = pos.total_unrealised_pnl()?;
                let fees = exit_fees(money, &pos)?;
                let net_pnl = checked(money::sub(gross_pnl, fees))?;
                capital = checked(money::add(capital, net_pnl))?;

                let ret = if prev_equity > Decimal::ZERO {
                    money::ratio(net_pnl, prev_equity)
                } else {
                    0.0
                };
                trade_pnls.push(net_pnl);
                trade_returns.push(ret);
            }

            // Open new position
            if position.is_none() && entries[i] {
                let legs: Vec<LegState> = money
                    .legs
                    .iter()
                    .zip(current_premiums.iter())
                    .map(|(leg, &prem)| LegState::new(*leg, prem))
                    .collect();

                let entry_fees = entry_fees(money, &legs)?;
                capital = checked(money::sub(capital, entry_fees))?;

                position = Some(SpreadPosition::new(legs, i, timestamps[i])?);
            }

            // Equity tracking
            let unrealised = match position.as_ref() {
                Some(position) => position.total_unrealised_pnl()?,
                None => Decimal::ZERO,
            };
            let equity = checked(money::add(capital, unrealised))?;
            equity_curve.push(equity);
            prev_equity = equity;
        }

        // Force-close any open position at end of data
        if let Some(pos) = position.take() {
            let gross_pnl = pos.total_unrealised_pnl()?;
            let fees = exit_fees(money, &pos)?;
            let net_pnl = checked(money::sub(gross_pnl, fees))?;
            capital = checked(money::add(capital, net_pnl))?;
            trade_pnls.push(net_pnl);
            trade_returns.push(money::ratio(net_pnl, initial_capital));
        }
        equity_curve.push(capital);

        let total_pnl = checked(money::sub(capital, initial_capital))?;
        let total_trades = trade_pnls.len();
        let win_count = trade_pnls.iter().filter(|&&p| p > Decimal::ZERO).count();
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
}

fn breaches_max_loss(money: &Money, unrealised: Decimal) -> bool {
    money.max_loss.is_some_and(|limit| unrealised < -limit)
}

fn reaches_target_profit(money: &Money, unrealised: Decimal) -> bool {
    money
        .target_profit
        .is_some_and(|target| unrealised > target)
}

fn entry_fees(money: &Money, legs: &[LegState]) -> Result<Decimal, EngineError> {
    total_side_fees(money, legs.iter().map(|leg| (&leg.leg, leg.entry_premium)))
}

fn exit_fees(money: &Money, pos: &SpreadPosition) -> Result<Decimal, EngineError> {
    total_side_fees(
        money,
        pos.legs.iter().map(|leg| (&leg.leg, leg.current_premium)),
    )
}

fn invalid_spread_input(message: impl Into<String>) -> EngineError {
    EngineError::InvalidSpreadInput {
        message: message.into(),
    }
}

/// A sum, difference or product that fits a decimal exactly, or the
/// overflow error.
fn checked(value: Option<Decimal>) -> Result<Decimal, EngineError> {
    value.ok_or_else(|| invalid_spread_input("spread arithmetic overflow"))
}

fn leg_unrealised_pnl(
    leg: &MoneyLeg,
    entry_premium: Decimal,
    current_premium: Decimal,
) -> Result<Decimal, EngineError> {
    let change = checked(money::sub(current_premium, entry_premium))?;
    let quantity_adjusted = checked(money::mul(leg.quantity, change))?;
    checked(money::mul(quantity_adjusted, leg.lot_size))
}

fn leg_side_fee(money: &Money, leg: &MoneyLeg, premium: Decimal) -> Result<Decimal, EngineError> {
    let quantity_adjusted = checked(money::mul(premium.abs(), leg.size))?;
    let lot_adjusted = checked(money::mul(quantity_adjusted, leg.lot_size))?;
    checked(money::mul(lot_adjusted, money.fees))
}

fn total_side_fees<'a>(
    money: &Money,
    legs_and_premiums: impl IntoIterator<Item = (&'a MoneyLeg, Decimal)>,
) -> Result<Decimal, EngineError> {
    legs_and_premiums
        .into_iter()
        .try_fold(Decimal::ZERO, |total, (leg, premium)| {
            checked(money::add(total, leg_side_fee(money, leg, premium)?))
        })
}

/// Checks a run's inputs and reads its money as exact decimals.
///
/// The checks run in order: the configuration and the shape of the inputs,
/// then each premium is finite and non-negative, then every figure fits a
/// decimal, then no bar's arithmetic overflows.
fn validate_inputs(
    config: &SpreadConfig,
    timestamps: &[i64],
    legs_premiums: &[Vec<f64>],
    entries: &[bool],
    exits: &[bool],
) -> Result<CheckedSpread, EngineError> {
    validate_input_structure(config, timestamps, legs_premiums, entries, exits)?;
    validate_premiums_parallel(legs_premiums)?;
    let checked_inputs = CheckedSpread {
        money: read_money(config)?,
        premiums: read_premiums(legs_premiums)?,
    };
    validate_spread_arithmetic(&checked_inputs)?;
    validate_cross_bar_arithmetic(&checked_inputs, entries, exits)?;
    Ok(checked_inputs)
}

fn validate_input_structure(
    config: &SpreadConfig,
    timestamps: &[i64],
    legs_premiums: &[Vec<f64>],
    entries: &[bool],
    exits: &[bool],
) -> Result<(), EngineError> {
    let n = timestamps.len();

    if !config.initial_capital.is_finite() || config.initial_capital <= 0.0 {
        return Err(invalid_spread_input(
            "initial_capital must be finite and positive",
        ));
    }
    if !config.fees.is_finite() || config.fees < 0.0 {
        return Err(invalid_spread_input("fees must be finite and non-negative"));
    }
    if config
        .max_loss
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        return Err(invalid_spread_input("max_loss must be finite and positive"));
    }
    if config
        .target_profit
        .is_some_and(|value| !value.is_finite() || value <= 0.0)
    {
        return Err(invalid_spread_input(
            "target_profit must be finite and positive",
        ));
    }
    if config.legs.is_empty() {
        return Err(invalid_spread_input("config must contain at least one leg"));
    }
    for (index, leg) in config.legs.iter().enumerate() {
        if !leg.strike.is_finite() || leg.strike <= 0.0 {
            return Err(invalid_spread_input(format!(
                "config.legs[{index}] strike must be finite and positive"
            )));
        }
        if leg.quantity == 0 {
            return Err(invalid_spread_input(format!(
                "config.legs[{index}] quantity cannot be zero"
            )));
        }
        if leg.lot_size == 0 {
            return Err(invalid_spread_input(format!(
                "config.legs[{index}] lot_size must be positive"
            )));
        }
    }
    if legs_premiums.len() != config.legs.len() {
        return Err(invalid_spread_input(format!(
            "legs_premiums has {} series but config has {} legs",
            legs_premiums.len(),
            config.legs.len()
        )));
    }
    for (i, series) in legs_premiums.iter().enumerate() {
        if series.len() != n {
            return Err(invalid_spread_input(format!(
                "legs_premiums[{i}] has {} bars but timestamps has {n}",
                series.len()
            )));
        }
    }
    if entries.len() != n || exits.len() != n {
        return Err(invalid_spread_input(
            "entries and exits must have the same length as timestamps",
        ));
    }
    if n == 0 {
        return Err(invalid_spread_input("timestamps cannot be empty"));
    }

    Ok(())
}

fn validate_premiums_parallel(legs_premiums: &[Vec<f64>]) -> Result<(), EngineError> {
    let first_invalid = legs_premiums
        .par_iter()
        .enumerate()
        .filter_map(|(series_index, series)| {
            series
                .par_iter()
                .position_first(|premium| !premium.is_finite() || *premium < 0.0)
                .map(|bar_index| (series_index, bar_index))
        })
        .min();

    if let Some((series_index, bar_index)) = first_invalid {
        return Err(invalid_spread_input(format!(
            "legs_premiums[{series_index}][{bar_index}] must be finite and non-negative"
        )));
    }
    Ok(())
}

fn validate_spread_arithmetic(checked_inputs: &CheckedSpread) -> Result<(), EngineError> {
    let money = &checked_inputs.money;
    let legs_premiums = &checked_inputs.premiums;
    let bar_fits = |bar_index: usize| -> Option<()> {
        let mut net_premium = Decimal::ZERO;
        let mut entry_fees = Decimal::ZERO;
        for (leg, premiums) in money.legs.iter().zip(legs_premiums) {
            let premium = premiums[bar_index];
            let leg_value = money::mul(money::mul(premium, leg.quantity)?, leg.lot_size)?;
            net_premium = money::add(net_premium, leg_value)?;
            let fee = money::mul(
                money::mul(money::mul(premium, leg.size)?, leg.lot_size)?,
                money.fees,
            )?;
            entry_fees = money::add(entry_fees, fee)?;
        }
        money::sub(money.initial_capital, entry_fees).map(|_| ())
    };
    let first_overflow = (0..legs_premiums[0].len())
        .into_par_iter()
        .find_first(|&bar_index| bar_fits(bar_index).is_none());

    if let Some(bar_index) = first_overflow {
        return Err(overflow_at_bar(bar_index));
    }
    Ok(())
}

fn overflow_at_bar(bar_index: usize) -> EngineError {
    invalid_spread_input(format!(
        "spread arithmetic overflow at premium bar {bar_index}"
    ))
}

fn preflight_value<T>(value: Result<T, EngineError>, bar_index: usize) -> Result<T, EngineError> {
    value.map_err(|_| overflow_at_bar(bar_index))
}

fn preflight_position_pnl(
    money: &Money,
    entry_premiums: &[Decimal],
    legs_premiums: &[Vec<Decimal>],
    bar_index: usize,
) -> Result<Decimal, EngineError> {
    money
        .legs
        .iter()
        .zip(entry_premiums)
        .zip(legs_premiums)
        .try_fold(Decimal::ZERO, |total, ((leg, entry_premium), premiums)| {
            let leg_pnl = preflight_value(
                leg_unrealised_pnl(leg, *entry_premium, premiums[bar_index]),
                bar_index,
            )?;
            preflight_value(checked(money::add(total, leg_pnl)), bar_index)
        })
}

fn preflight_side_fees(
    money: &Money,
    legs_premiums: &[Vec<Decimal>],
    bar_index: usize,
) -> Result<Decimal, EngineError> {
    preflight_value(
        total_side_fees(
            money,
            money
                .legs
                .iter()
                .zip(legs_premiums)
                .map(|(leg, premiums)| (leg, premiums[bar_index])),
        ),
        bar_index,
    )
}

/// Walks the run as the simulation will, so that a sum that does not fit a
/// decimal is refused before any simulation in a batch starts. Returns are
/// doubles worked from the money and cannot overflow: the largest decimal
/// over the smallest positive one is about 8e56.
fn validate_cross_bar_arithmetic(
    checked_inputs: &CheckedSpread,
    entries: &[bool],
    exits: &[bool],
) -> Result<(), EngineError> {
    let money = &checked_inputs.money;
    let legs_premiums = &checked_inputs.premiums;
    let mut capital = money.initial_capital;
    let mut entry_premiums: Option<Vec<Decimal>> = None;

    for bar_index in 0..entries.len() {
        let unrealised = match entry_premiums.as_deref() {
            Some(entry) => preflight_position_pnl(money, entry, legs_premiums, bar_index)?,
            None => Decimal::ZERO,
        };
        let should_exit = entry_premiums.is_some()
            && (exits[bar_index]
                || breaches_max_loss(money, unrealised)
                || reaches_target_profit(money, unrealised));

        if should_exit {
            let exit_fees = preflight_side_fees(money, legs_premiums, bar_index)?;
            let net_pnl = preflight_value(checked(money::sub(unrealised, exit_fees)), bar_index)?;
            capital = preflight_value(checked(money::add(capital, net_pnl)), bar_index)?;
            entry_premiums = None;
        }

        if entry_premiums.is_none() && entries[bar_index] {
            let entry_fees = preflight_side_fees(money, legs_premiums, bar_index)?;
            capital = preflight_value(checked(money::sub(capital, entry_fees)), bar_index)?;
            // The net entry premium was checked for every bar by
            // validate_spread_arithmetic.
            entry_premiums = Some(
                legs_premiums
                    .iter()
                    .map(|premiums| premiums[bar_index])
                    .collect(),
            );
        }

        let marked_pnl = match entry_premiums.as_deref() {
            Some(entry) => preflight_position_pnl(money, entry, legs_premiums, bar_index)?,
            None => Decimal::ZERO,
        };
        preflight_value(checked(money::add(capital, marked_pnl)), bar_index)?;
    }

    if let Some(entry) = entry_premiums.as_deref() {
        let final_bar = entries.len() - 1;
        let gross_pnl = preflight_position_pnl(money, entry, legs_premiums, final_bar)?;
        let exit_fees = preflight_side_fees(money, legs_premiums, final_bar)?;
        let net_pnl = preflight_value(checked(money::sub(gross_pnl, exit_fees)), final_bar)?;
        capital = preflight_value(checked(money::add(capital, net_pnl)), final_bar)?;
    }

    preflight_value(
        checked(money::sub(capital, money.initial_capital)),
        entries.len() - 1,
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Parallel batch execution
// ---------------------------------------------------------------------------

pub type SpreadBatchItem = (
    SpreadBacktest,
    Vec<i64>,
    Vec<Vec<f64>>,
    Vec<bool>,
    Vec<bool>,
);
pub type RawSpreadBatchItem = (
    String,
    SpreadConfig,
    Vec<i64>,
    Vec<Vec<f64>>,
    Vec<bool>,
    Vec<bool>,
);

/// A backtest with its timestamps, checked inputs and signals, ready to run.
type CheckedBatchItem = (
    SpreadBacktest,
    Vec<i64>,
    CheckedSpread,
    Vec<bool>,
    Vec<bool>,
);

fn check_spread_item(item: SpreadBatchItem) -> Result<CheckedBatchItem, EngineError> {
    let (backtest, timestamps, premiums, entries, exits) = item;
    let checked_inputs =
        validate_inputs(&backtest.config, &timestamps, &premiums, &entries, &exits)?;
    Ok((backtest, timestamps, checked_inputs, entries, exits))
}

fn check_raw_item(item: RawSpreadBatchItem) -> Result<CheckedBatchItem, EngineError> {
    let (name, config, timestamps, premiums, entries, exits) = item;
    check_spread_item((
        SpreadBacktest { name, config },
        timestamps,
        premiums,
        entries,
        exits,
    ))
}

fn execute_batch(items: Vec<CheckedBatchItem>) -> Result<Vec<BacktestResult>, EngineError> {
    let results: Vec<_> = items
        .into_par_iter()
        .map(|(backtest, timestamps, checked_inputs, entries, exits)| {
            backtest.simulate_inner(&timestamps, &checked_inputs, &entries, &exits)
        })
        .collect();
    results.into_iter().collect()
}

/// Run a batch of `SpreadBacktest` instances in parallel using Rayon.
///
/// Each element is a tuple of `(backtest, timestamps, legs_premiums, entries, exits)`.
/// Returns one `BacktestResult` per element, in the same order, or an
/// `EngineError::InvalidSpreadInput` without starting any simulation.
///
/// # Example
/// ```python
/// from decimal import Decimal
/// from tick_engine import run_spreads_batch, SpreadBacktest, SpreadConfig, LegConfig, OptionType
///
/// config = SpreadConfig(initial_capital=1_000.0, fees=0.0)
/// config.add_leg(LegConfig(OptionType.Call, strike=100.0, quantity=-1, lot_size=1))
/// backtest = SpreadBacktest("SHORT_CALL", config)
/// items = [(backtest, [1, 2], [[10.0, 8.0]], [True, False], [False, True])]
/// results = run_spreads_batch(items)
/// assert results[0].total_pnl == Decimal("2")
/// ```
pub fn run_spreads_batch(items: Vec<SpreadBatchItem>) -> Result<Vec<BacktestResult>, EngineError> {
    let checked_items = items
        .into_iter()
        .map(check_spread_item)
        .collect::<Result<Vec<_>, _>>()?;
    execute_batch(checked_items)
}

/// Run `SpreadBacktest` items in parallel, validating each one as it is taken
/// from `items`.
///
/// Each item is `(backtest, timestamps, legs_premiums, entries, exits)`, or
/// the caller's error for an item it could not build. Items are taken in
/// order, and each is checked before the next is taken, so the first failure,
/// whether the caller's or a validation error, is the one returned and no
/// simulation starts. The Python bindings use this to keep the order in which
/// they report a bad item.
pub fn run_spreads_batch_checked<E>(
    items: impl IntoIterator<Item = Result<SpreadBatchItem, E>>,
) -> Result<Vec<BacktestResult>, E>
where
    E: From<EngineError>,
{
    let mut checked_items = Vec::new();
    for item in items {
        checked_items.push(check_spread_item(item?)?);
    }
    Ok(execute_batch(checked_items)?)
}

/// Run a batch of spread backtests supplied as raw parameter tuples.
///
/// This lower-level entry point avoids the need to construct `SpreadBacktest`
/// objects on the Python side.  Each tuple is:
/// `(name, config, timestamps, legs_premiums, entries, exits)`.
/// Invalid input returns `EngineError::InvalidSpreadInput`.
pub fn run_batch(items: Vec<RawSpreadBatchItem>) -> Result<Vec<BacktestResult>, EngineError> {
    let checked_items = items
        .into_iter()
        .map(check_raw_item)
        .collect::<Result<Vec<_>, _>>()?;
    execute_batch(checked_items)
}

/// Run raw spread tuples in parallel, validating each one as it is taken from
/// `items`; see [`run_spreads_batch_checked`] for the ordering.
///
/// Each item is `(name, config, timestamps, legs_premiums, entries, exits)`.
pub fn run_batch_checked<E>(
    items: impl IntoIterator<Item = Result<RawSpreadBatchItem, E>>,
) -> Result<Vec<BacktestResult>, E>
where
    E: From<EngineError>,
{
    let mut checked_items = Vec::new();
    for item in items {
        checked_items.push(check_raw_item(item?)?);
    }
    Ok(execute_batch(checked_items)?)
}

// ---------------------------------------------------------------------------
// Convenience constructors (mirrors raptorbt pattern)
// ---------------------------------------------------------------------------

/// Create a short straddle config (sell ATM call + ATM put).
///
/// Requires the caller to supply premiums for call and put aligned with
/// the timestamp series.
pub fn straddle_config(
    strike: f64,
    lot_size: usize,
    short: bool,
    initial_capital: f64,
    fees: f64,
) -> SpreadConfig {
    let qty = if short { -1 } else { 1 };
    let mut cfg = SpreadConfig {
        initial_capital,
        fees,
        max_loss: None,
        target_profit: None,
        legs: Vec::new(),
    };
    cfg.add_leg(LegConfig::new(OptionType::Call, strike, qty, lot_size));
    cfg.add_leg(LegConfig::new(OptionType::Put, strike, qty, lot_size));
    cfg
}

/// Create a short strangle config (sell OTM call + OTM put).
pub fn strangle_config(
    call_strike: f64,
    put_strike: f64,
    lot_size: usize,
    short: bool,
    initial_capital: f64,
    fees: f64,
) -> SpreadConfig {
    let qty = if short { -1 } else { 1 };
    let mut cfg = SpreadConfig {
        initial_capital,
        fees,
        max_loss: None,
        target_profit: None,
        legs: Vec::new(),
    };
    cfg.add_leg(LegConfig::new(OptionType::Call, call_strike, qty, lot_size));
    cfg.add_leg(LegConfig::new(OptionType::Put, put_strike, qty, lot_size));
    cfg
}

/// Create an iron condor config: sell OTM call/put, buy further OTM call/put.
pub fn iron_condor_config(
    short_call: f64,
    long_call: f64,
    short_put: f64,
    long_put: f64,
    lot_size: usize,
    initial_capital: f64,
    fees: f64,
) -> SpreadConfig {
    let mut cfg = SpreadConfig {
        initial_capital,
        fees,
        max_loss: None,
        target_profit: None,
        legs: Vec::new(),
    };
    cfg.add_leg(LegConfig::new(OptionType::Call, short_call, -1, lot_size));
    cfg.add_leg(LegConfig::new(OptionType::Call, long_call, 1, lot_size));
    cfg.add_leg(LegConfig::new(OptionType::Put, short_put, -1, lot_size));
    cfg.add_leg(LegConfig::new(OptionType::Put, long_put, 1, lot_size));
    cfg
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    fn ds(texts: &[&str]) -> Vec<Decimal> {
        texts.iter().map(|text| d(text)).collect()
    }

    fn make_ts(n: usize) -> Vec<i64> {
        (0..n as i64).collect()
    }

    fn make_entries_exits(n: usize, entry: usize, exit: usize) -> (Vec<bool>, Vec<bool>) {
        let mut entries = vec![false; n];
        let mut exits = vec![false; n];
        entries[entry] = true;
        exits[exit] = true;
        (entries, exits)
    }

    #[test]
    fn test_straddle_backtest_completes() {
        let cfg = straddle_config(19800.0, 50, true, 100_000.0, 0.001);
        let bt = SpreadBacktest::new("SHORT_STRADDLE".to_string(), cfg);

        let n = 20;
        let ts = make_ts(n);
        // Call premiums decrease (good for short)
        let call_p: Vec<f64> = (0..n).map(|i| 200.0 - i as f64 * 5.0).collect();
        // Put premiums decrease too
        let put_p: Vec<f64> = (0..n).map(|i| 200.0 - i as f64 * 3.0).collect();
        let (entries, exits) = make_entries_exits(n, 1, 15);

        let result = bt.run(ts, vec![call_p, put_p], entries, exits).unwrap();

        assert_eq!(result.total_trades, 1);
        assert_eq!(result.strategy_name, "SHORT_STRADDLE");
        // Short straddle profits from theta: premiums fell → positive pnl
        assert!(
            result.total_pnl > Decimal::ZERO,
            "expected positive pnl for short straddle with falling premiums"
        );
    }

    #[test]
    fn test_max_loss_triggers_exit() {
        let mut cfg = SpreadConfig::new(100_000.0, 0.0, Some(500.0), None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 19800.0, -1, 50));

        let bt = SpreadBacktest::new("TEST".to_string(), cfg);

        let n = 10;
        let ts = make_ts(n);
        // Premium doubles — short position loses
        let premiums: Vec<f64> = vec![
            100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0, 800.0, 900.0, 1000.0,
        ];
        let entries = {
            let mut e = vec![false; n];
            e[0] = true;
            e
        };
        let exits = vec![false; n]; // no explicit exits — rely on max_loss

        let result = bt.run(ts, vec![premiums], entries, exits).unwrap();
        // The position should have been exited (either by max_loss or end of data)
        assert!(result.total_trades >= 1);
    }

    #[test]
    fn test_max_loss_preserves_strict_threshold() {
        let mut cfg = SpreadConfig::new(100.0, 0.0, Some(10.0), None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 100.0, 1, 1));
        let bt = SpreadBacktest::new("STRICT_LOSS".to_string(), cfg);

        let result = bt
            .run(
                make_ts(4),
                vec![vec![20.0, 10.0, 9.0, 30.0]],
                vec![true, false, false, false],
                vec![false; 4],
            )
            .unwrap();

        // Equality keeps the position open; the next bar crosses the limit.
        assert_eq!(result.total_trades, 1);
        assert_eq!(result.total_pnl, d("-11"));
        assert_eq!(
            result.equity_curve,
            ds(&["100", "100", "90", "89", "89", "89"])
        );
    }

    #[test]
    fn test_target_profit_preserves_strict_threshold() {
        let mut cfg = SpreadConfig::new(100.0, 0.0, None, Some(10.0));
        cfg.add_leg(LegConfig::new(OptionType::Call, 100.0, 1, 1));
        let bt = SpreadBacktest::new("STRICT_PROFIT".to_string(), cfg);

        let result = bt
            .run(
                make_ts(4),
                vec![vec![20.0, 30.0, 31.0, 5.0]],
                vec![true, false, false, false],
                vec![false; 4],
            )
            .unwrap();

        assert_eq!(result.total_trades, 1);
        assert_eq!(result.total_pnl, d("11"));
        assert_eq!(
            result.equity_curve,
            ds(&["100", "100", "110", "111", "111", "111"])
        );
    }

    #[test]
    fn test_absent_risk_limits_preserves_position_until_end() {
        for (premiums, expected_pnl) in [
            (vec![20.0, 10.0, 9.0, 30.0], d("10")),
            (vec![20.0, 30.0, 31.0, 5.0], d("-15")),
        ] {
            let mut cfg = SpreadConfig::new(100.0, 0.0, None, None);
            cfg.add_leg(LegConfig::new(OptionType::Call, 100.0, 1, 1));
            let bt = SpreadBacktest::new("NO_LIMITS".to_string(), cfg);

            let result = bt
                .run(
                    make_ts(4),
                    vec![premiums],
                    vec![true, false, false, false],
                    vec![false; 4],
                )
                .unwrap();

            assert_eq!(result.total_trades, 1);
            assert_eq!(result.total_pnl, expected_pnl);
        }
    }

    #[test]
    fn test_batch_returns_same_count() {
        let make_item = |name: &str| {
            let cfg = straddle_config(19800.0, 50, true, 100_000.0, 0.001);
            let bt = SpreadBacktest::new(name.to_string(), cfg);
            let n = 10;
            let ts = make_ts(n);
            let call_p = vec![200.0f64; n];
            let put_p = vec![200.0f64; n];
            let (entries, exits) = make_entries_exits(n, 1, 8);
            (bt, ts, vec![call_p, put_p], entries, exits)
        };

        let items = vec![make_item("A"), make_item("B"), make_item("C")];
        let results = run_spreads_batch(items).expect("valid object batch should run");
        assert_eq!(results.len(), 3);
    }

    #[test]
    fn test_raw_batch_public_api_returns_vec() {
        let cfg = straddle_config(19800.0, 50, true, 100_000.0, 0.001);
        let n = 10;
        let items = vec![(
            "RAW".to_string(),
            cfg,
            make_ts(n),
            vec![vec![200.0; n], vec![200.0; n]],
            vec![false; n],
            vec![false; n],
        )];

        let results = run_batch(items).expect("valid raw batch should run");

        assert_eq!(results.len(), 1);
    }

    #[test]
    fn test_object_batch_public_api_returns_validation_error() {
        let cfg = straddle_config(19800.0, 50, true, 100_000.0, 0.001);
        let bt = SpreadBacktest::new("INVALID".to_string(), cfg);
        let items = vec![(
            bt,
            vec![1, 2],
            vec![vec![200.0, f64::NAN], vec![200.0, 199.0]],
            vec![false; 2],
            vec![false; 2],
        )];

        let error = run_spreads_batch(items).expect_err("invalid object batch was accepted");

        assert!(
            error
                .to_string()
                .contains("legs_premiums[0][1] must be finite and non-negative")
        );
    }

    #[test]
    fn test_raw_batch_public_api_returns_validation_error() {
        let cfg = straddle_config(19800.0, 50, true, 100_000.0, 0.001);
        let items = vec![(
            "INVALID".to_string(),
            cfg,
            vec![1, 2],
            vec![vec![200.0, f64::INFINITY], vec![200.0, 199.0]],
            vec![false; 2],
            vec![false; 2],
        )];

        let error = run_batch(items).expect_err("invalid raw batch was accepted");

        assert!(
            error
                .to_string()
                .contains("legs_premiums[0][1] must be finite and non-negative")
        );
    }

    #[test]
    fn test_parallel_premium_preflight_reports_first_invalid_coordinate() {
        let premiums = vec![
            vec![200.0, 199.0, f64::NAN],
            vec![f64::INFINITY, 198.0, 197.0],
        ];

        let error = validate_premiums_parallel(&premiums)
            .expect_err("invalid premiums passed the parallel preflight");

        assert_eq!(
            error.to_string(),
            "legs_premiums[0][2] must be finite and non-negative"
        );
    }

    #[test]
    fn test_finite_leg_product_overflow_is_rejected() {
        let mut cfg = SpreadConfig::new(100_000.0, 0.0, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 19_800.0, 2, 1));
        // 5e28 fits a decimal (the largest is about 7.9e28); twice it does not.
        let error = run_batch(vec![(
            "OVERFLOW".to_string(),
            cfg,
            vec![1, 2],
            vec![vec![0.0, 5e28]],
            vec![true, false],
            vec![false, true],
        )])
        .expect_err("finite inputs produced an overflowing leg result");

        assert!(error.to_string().contains("spread arithmetic overflow"));
    }

    #[test]
    fn test_premium_that_is_not_a_decimal_is_rejected() {
        let mut cfg = SpreadConfig::new(100_000.0, 0.0, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 19_800.0, 1, 1));
        for premium in [f64::MAX, 1e-30] {
            let error = run_batch(vec![(
                "NOT_A_DECIMAL".to_string(),
                cfg.clone(),
                vec![1, 2],
                vec![vec![0.0, premium]],
                vec![true, false],
                vec![false, true],
            )])
            .expect_err("a premium that does not fit a decimal was accepted");

            assert_eq!(
                error.to_string(),
                "legs_premiums[0][1] must fit a decimal (at most 28 places)"
            );
        }
    }

    #[test]
    fn test_finite_leg_sum_overflow_is_rejected() {
        let mut cfg = SpreadConfig::new(100_000.0, 0.0, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 19_800.0, 1, 1));
        cfg.add_leg(LegConfig::new(OptionType::Put, 19_800.0, 1, 1));
        // Each fits a decimal; the two together do not.
        let large_finite_premium = 6e28;

        let error = run_batch(vec![(
            "OVERFLOW".to_string(),
            cfg,
            vec![1, 2],
            vec![
                vec![0.0, large_finite_premium],
                vec![0.0, large_finite_premium],
            ],
            vec![true, false],
            vec![false, true],
        )])
        .expect_err("finite inputs produced an overflowing spread result");

        assert!(error.to_string().contains("spread arithmetic overflow"));
    }

    #[test]
    fn test_fees_charge_entry_and_exit_once_per_absolute_quantity() {
        let mut cfg = SpreadConfig::new(100.0, 0.1, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 100.0, -3, 2));
        let backtest = SpreadBacktest::new("FEES".to_string(), cfg);

        let result = backtest
            .run(
                vec![1, 2],
                vec![vec![10.0, 12.0]],
                vec![true, false],
                vec![false, true],
            )
            .expect("finite fee calculation should run");

        // Gross P&L is -12.0. Entry fee is 10 * 3 * 2 * 0.1 = 6.0;
        // exit fee is 12 * 3 * 2 * 0.1 = 7.2. Exactly, with no float residue.
        assert_eq!(result.total_pnl, d("-25.2"));
        assert_eq!(result.equity_curve, ds(&["100", "94", "74.8", "74.8"]));
        assert_eq!(result.total_trades, 1);
    }

    #[test]
    fn test_cross_bar_aggregate_overflow_is_rejected_by_preflight() {
        let mut cfg = SpreadConfig::new(100.0, 0.0, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 100.0, 1, 1));
        cfg.add_leg(LegConfig::new(OptionType::Put, 100.0, -1, 1));
        // Each fits a decimal; the position's P&L at bar 1 is twice one.
        let large_finite_premium = 6e28;
        let timestamps = vec![1, 2];
        let premiums = vec![
            vec![0.0, large_finite_premium],
            vec![large_finite_premium, 0.0],
        ];
        let entries = vec![true, false];
        let exits = vec![false, true];

        let error = validate_inputs(&cfg, &timestamps, &premiums, &entries, &exits)
            .expect_err("cross-bar aggregate overflow escaped preflight");

        assert_eq!(
            error.to_string(),
            "spread arithmetic overflow at premium bar 1"
        );
    }

    #[test]
    fn test_capital_too_small_for_a_decimal_is_rejected() {
        // A return used to overflow a double when the capital was 1e-300.
        // That capital is not a decimal, so it is refused up front; a return
        // worked from decimals cannot overflow.
        let mut cfg = SpreadConfig::new(1e-300, 1.0, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 100.0, 1, 100));
        let timestamps = vec![1, 2];
        let premiums = vec![vec![1e7, 1e7]];
        let entries = vec![true, false];
        let exits = vec![false, false];

        let error = validate_inputs(&cfg, &timestamps, &premiums, &entries, &exits)
            .expect_err("a capital that is not a decimal was accepted");

        assert_eq!(
            error.to_string(),
            "initial_capital must fit a decimal (at most 28 places)"
        );
    }

    #[test]
    fn test_tiny_capital_runs_with_finite_returns() {
        let mut cfg = SpreadConfig::new(1e-10, 1.0, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 100.0, 1, 100));

        let result = SpreadBacktest::new("TINY".to_string(), cfg)
            .run(
                vec![1, 2],
                vec![vec![1e7, 1e7]],
                vec![true, false],
                vec![false; 2],
            )
            .expect("a run on the smallest decimal capital");

        // Fees of 1e9 a side on 1e-10 of capital.
        assert_eq!(result.total_pnl, d("-2000000000"));
        assert!(result.sharpe_ratio.is_finite() || result.sharpe_ratio.is_nan());
        assert!(result.max_drawdown.is_finite());
    }

    #[test]
    fn test_object_batch_reports_first_item_premium_error_before_trailing_structure_error() {
        let valid_cfg = straddle_config(19_800.0, 50, true, 100_000.0, 0.001);
        let first = (
            SpreadBacktest::new("FIRST".to_string(), valid_cfg),
            vec![1, 2],
            vec![vec![200.0, f64::NAN], vec![200.0, 199.0]],
            vec![false; 2],
            vec![false; 2],
        );
        let invalid_cfg = SpreadConfig::new(100_000.0, 0.001, None, None);
        let trailing = (
            SpreadBacktest::new("TRAILING".to_string(), invalid_cfg),
            vec![1, 2],
            vec![],
            vec![false; 2],
            vec![false; 2],
        );

        let error = run_spreads_batch(vec![first, trailing])
            .expect_err("batch ignored the first invalid item");

        assert_eq!(
            error.to_string(),
            "legs_premiums[0][1] must be finite and non-negative"
        );
    }

    #[test]
    fn test_raw_batch_reports_first_item_premium_error_before_trailing_structure_error() {
        let valid_cfg = straddle_config(19_800.0, 50, true, 100_000.0, 0.001);
        let first = (
            "FIRST".to_string(),
            valid_cfg,
            vec![1, 2],
            vec![vec![200.0, f64::NAN], vec![200.0, 199.0]],
            vec![false; 2],
            vec![false; 2],
        );
        let invalid_cfg = SpreadConfig::new(100_000.0, 0.001, None, None);
        let trailing = (
            "TRAILING".to_string(),
            invalid_cfg,
            vec![1, 2],
            vec![],
            vec![false; 2],
            vec![false; 2],
        );

        let error =
            run_batch(vec![first, trailing]).expect_err("batch ignored the first invalid item");

        assert_eq!(
            error.to_string(),
            "legs_premiums[0][1] must be finite and non-negative"
        );
    }

    #[test]
    fn test_object_batch_rejects_short_premium_series_without_panicking() {
        let mut cfg = SpreadConfig::new(100_000.0, 0.0, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 19_800.0, 1, 50));
        let bt = SpreadBacktest::new("INVALID".to_string(), cfg);
        let items = vec![(
            bt,
            vec![1, 2],
            vec![vec![100.0]],
            vec![true, false],
            vec![false, true],
        )];

        let result = run_spreads_batch(items);

        assert!(result.is_err(), "malformed batch input was accepted");
    }

    #[test]
    fn test_raw_batch_rejects_short_premium_series_without_panicking() {
        let mut cfg = SpreadConfig::new(100_000.0, 0.0, None, None);
        cfg.add_leg(LegConfig::new(OptionType::Call, 19_800.0, 1, 50));
        let items = vec![(
            "INVALID".to_string(),
            cfg,
            vec![1, 2],
            vec![vec![100.0]],
            vec![true, false],
            vec![false, true],
        )];

        let result = run_batch(items);

        assert!(result.is_err(), "malformed batch input was accepted");
    }

    #[test]
    fn test_iron_condor_four_legs() {
        let cfg = iron_condor_config(20000.0, 20100.0, 19600.0, 19500.0, 50, 100_000.0, 0.001);
        assert_eq!(cfg.legs.len(), 4);
    }

    #[test]
    fn test_mismatched_legs_error() {
        let cfg = straddle_config(19800.0, 50, true, 100_000.0, 0.001); // 2 legs
        let bt = SpreadBacktest::new("ERR".to_string(), cfg);
        let n = 5;
        // Supply only 1 premium series for 2 legs
        let result = bt.run(
            make_ts(n),
            vec![vec![100.0f64; n]],
            vec![false; n],
            vec![false; n],
        );
        assert!(result.is_err());
    }
}
