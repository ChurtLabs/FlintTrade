//! The options strategy classes: `Greeks`, `black_scholes_greeks`,
//! `OptionStrategyType`, `OptionsConfig` and `OptionsStrategy`.

use flinttrade_backtest::Decimal;
use flinttrade_backtest::Strategy;
use flinttrade_backtest::strategies::options::{
    self as engine, Greeks, OptionStrategyType, OptionsConfig, OptionsStrategy,
};
use pyo3::prelude::*;

use crate::money::Money;
use crate::types::PyBacktestResult;
use crate::value_error;

/// Computed BSM Greeks for one option.
#[pyclass(name = "Greeks", get_all, from_py_object)]
#[derive(Clone, Debug, Default)]
pub struct PyGreeks {
    pub delta: f64,
    pub gamma: f64,
    pub theta: f64, // per calendar day
    pub vega: f64,  // per 1% move in IV
    pub rho: f64,
}

impl From<Greeks> for PyGreeks {
    fn from(greeks: Greeks) -> Self {
        PyGreeks {
            delta: greeks.delta,
            gamma: greeks.gamma,
            theta: greeks.theta,
            vega: greeks.vega,
            rho: greeks.rho,
        }
    }
}

#[pymethods]
impl PyGreeks {
    fn __repr__(&self) -> String {
        format!(
            "Greeks(Δ={:.4} Γ={:.4} Θ={:.4} V={:.4} ρ={:.4})",
            self.delta, self.gamma, self.theta, self.vega, self.rho
        )
    }
}

/// Black-Scholes Greeks on spot, from flinttrade-core.
///
/// Args:
///     spot: Underlying price.
///     strike: Option strike price.
///     r: Risk-free rate (annual, e.g. 0.065 = 6.5%).
///     implied_volatility: Implied volatility (annual, e.g. 0.20 = 20%).
///     t: Time to expiry in **years**.
///     is_call: true for call, false for put.
///
/// At or after expiry (`t <= 0`) the option is settled: delta 1 in the money
/// (-1 for a put), 0 otherwise, every other Greek 0. A spot or strike at or
/// below zero, or no volatility with time left, gives every Greek 0.
#[pyfunction]
pub fn black_scholes_greeks(
    spot: f64,
    strike: f64,
    r: f64,
    implied_volatility: f64,
    t: f64,
    is_call: bool,
) -> PyGreeks {
    engine::black_scholes_greeks(spot, strike, r, implied_volatility, t, is_call).into()
}

/// Which options strategy to backtest.
#[pyclass(name = "OptionStrategyType", eq, eq_int, from_py_object)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PyOptionStrategyType {
    /// ATM call + ATM put (same strike).
    Straddle,
    /// OTM call + OTM put (different strikes).
    Strangle,
}

impl From<OptionStrategyType> for PyOptionStrategyType {
    fn from(kind: OptionStrategyType) -> Self {
        match kind {
            OptionStrategyType::Straddle => Self::Straddle,
            OptionStrategyType::Strangle => Self::Strangle,
        }
    }
}

impl From<PyOptionStrategyType> for OptionStrategyType {
    fn from(kind: PyOptionStrategyType) -> Self {
        match kind {
            PyOptionStrategyType::Straddle => Self::Straddle,
            PyOptionStrategyType::Strangle => Self::Strangle,
        }
    }
}

/// Configuration for an options strategy backtest.
#[pyclass(name = "OptionsConfig", get_all, set_all, from_py_object)]
#[derive(Clone, Debug)]
pub struct PyOptionsConfig {
    /// Straddle or Strangle.
    pub strategy_type: PyOptionStrategyType,
    /// Units per contract (e.g. 50 for NIFTY).
    pub lot_size: usize,
    /// Strike spacing (e.g. 50 for NIFTY), a `Decimal`.
    pub strike_interval: Money,
    /// True = sell premium; false = buy premium.
    pub short: bool,
    /// Flat commission per leg per trade in INR, a `Decimal`.
    pub commission: Money,
    /// One-way slippage fraction, a `Decimal`.
    pub slippage_pct: Money,
    /// Annual risk-free rate (e.g. 0.065).
    pub risk_free_rate: f64,
}

impl From<OptionsConfig> for PyOptionsConfig {
    fn from(config: OptionsConfig) -> Self {
        PyOptionsConfig {
            strategy_type: config.strategy_type.into(),
            lot_size: config.lot_size,
            strike_interval: Money(config.strike_interval),
            short: config.short,
            commission: Money(config.commission),
            slippage_pct: Money(config.slippage_pct),
            risk_free_rate: config.risk_free_rate,
        }
    }
}

impl From<PyOptionsConfig> for OptionsConfig {
    fn from(config: PyOptionsConfig) -> Self {
        OptionsConfig::new(
            config.strategy_type.into(),
            config.lot_size,
            config.strike_interval.0,
            config.short,
            config.commission.0,
            config.slippage_pct.0,
            config.risk_free_rate,
        )
    }
}

#[pymethods]
impl PyOptionsConfig {
    #[new]
    #[pyo3(
        signature = (
            strategy_type = PyOptionStrategyType::Straddle,
            lot_size = 50,
            strike_interval = Money(Decimal::from(50)),
            short = true,
            commission = Money(Decimal::from(40)),
            slippage_pct = Money(Decimal::new(1, 3)),
            risk_free_rate = 0.065
        ),
        text_signature = "(strategy_type=OptionStrategyType.Straddle, lot_size=50, strike_interval=50, short=True, commission=40, slippage_pct=Decimal('0.001'), risk_free_rate=0.065)"
    )]
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        strategy_type: PyOptionStrategyType,
        lot_size: usize,
        strike_interval: Money,
        short: bool,
        commission: Money,
        slippage_pct: Money,
        risk_free_rate: f64,
    ) -> Self {
        OptionsConfig::new(
            strategy_type.into(),
            lot_size,
            strike_interval.0,
            short,
            commission.0,
            slippage_pct.0,
            risk_free_rate,
        )
        .into()
    }

    fn __repr__(&self) -> String {
        format!(
            "OptionsConfig(type={:?}, lot={}, short={}, commission={:.0})",
            self.strategy_type, self.lot_size, self.short, self.commission.0
        )
    }
}

/// Options strategy (straddle / strangle) with BSM Greeks tracking.
///
/// Supply entry/exit signals as boolean arrays aligned with the bar series.
#[pyclass(name = "OptionsStrategy")]
pub struct PyOptionsStrategy(OptionsStrategy);

#[pymethods]
impl PyOptionsStrategy {
    #[new]
    pub fn new(name: String, config: PyOptionsConfig) -> Self {
        Self(OptionsStrategy::new(name, config.into()))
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
    /// Money comes back as `Decimal`.
    pub fn run(
        &mut self,
        spot_bars: Vec<[f64; 6]>,
        call_bars: Vec<[f64; 6]>,
        put_bars: Vec<[f64; 6]>,
        entries: Vec<bool>,
        exits: Vec<bool>,
        initial_capital: Money,
    ) -> PyResult<PyBacktestResult> {
        self.0
            .run(
                spot_bars,
                call_bars,
                put_bars,
                entries,
                exits,
                initial_capital.0,
            )
            .map(PyBacktestResult::from)
            .map_err(value_error)
    }

    fn __repr__(&self) -> String {
        format!(
            "OptionsStrategy(name='{}', config={:?})",
            self.0.name(),
            self.0.config().strategy_type
        )
    }
}
