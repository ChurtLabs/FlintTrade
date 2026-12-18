//! flinttrade-backtest-py: the `tick_engine` Python module.
//!
//! PyO3 bindings for `flinttrade-backtest`. maturin builds this crate from
//! `packages/core/ticks` (distribution `flinttrade-ticks`), and Python imports
//! it as `tick_engine` exactly as before the engine moved into the Cargo
//! workspace: the same classes, functions, signatures, reprs and errors.
//!
//! Each Python class here wraps or mirrors an engine type and adds only what
//! Python needs: constructors with defaults, attribute access, strict numeric
//! argument checks and `__repr__`. The simulation itself stays in the engine.
//!
//! Money (prices, fills, premiums, commissions, P&L, capital, equity) reaches
//! Python as `decimal.Decimal`; money arguments take an `int`, `Decimal`,
//! `str` or `float` (read through its shortest text). Bars and premium
//! series are still lists of floats, each read the same way. Ratios, Greeks
//! and quantities are floats.
//!
//! # Example (Python)
//! ```python
//! from tick_engine import TickSimulator
//!
//! sim = TickSimulator(initial_capital=100_000, slippage_pct="0.001", commission=20, tick_size="0.05")
//! bars = [[t, o, h, l, c, v], ...]   # [timestamp, open, high, low, close, volume]
//! result = sim.run_ema_crossover(bars, fast_period=9, slow_period=21)
//! print(result.total_pnl)   # decimal.Decimal: money is exact
//!
//! from tick_engine import SessionTracker, SessionConfig
//! tracker = SessionTracker(SessionConfig())
//!
//! from tick_engine import simulate, confidence_intervals
//! paths = simulate(returns, n_paths=1000, n_steps=252)
//! ci = confidence_intervals(paths, [0.05, 0.50, 0.95])
//! ```

use flinttrade_backtest::EngineError;
use pyo3::prelude::*;

mod money;
mod monte_carlo;
mod options;
mod pairs;
mod session;
mod simulator;
mod spreads;
mod types;

/// Every engine error reaches Python as `ValueError` with the engine's
/// diagnostic as its message.
pub(crate) fn value_error(error: EngineError) -> PyErr {
    pyo3::exceptions::PyValueError::new_err(error.to_string())
}

#[pymodule]
fn tick_engine(m: &Bound<'_, PyModule>) -> PyResult<()> {
    // ---- Legacy v0.1 classes (backward compatible) ----
    m.add_class::<simulator::PyBar>()?;
    m.add_class::<simulator::PyTrade>()?;
    m.add_class::<simulator::PySimulationResult>()?;
    m.add_class::<simulator::PyTickSimulator>()?;

    // ---- Shared types ----
    m.add_class::<types::PyTick>()?;
    m.add_class::<types::PySignal>()?;
    m.add_class::<types::PyBacktestResult>()?;

    // ---- Session tracker ----
    m.add_class::<session::PySessionConfig>()?;
    m.add_class::<session::PySessionState>()?;
    m.add_class::<session::PySessionTracker>()?;

    // ---- Options strategy ----
    m.add_class::<options::PyOptionStrategyType>()?;
    m.add_class::<options::PyOptionsConfig>()?;
    m.add_class::<options::PyOptionsStrategy>()?;
    m.add_class::<options::PyGreeks>()?;
    m.add_function(wrap_pyfunction!(options::black_scholes_greeks, m)?)?;

    // ---- Pairs strategy ----
    m.add_class::<pairs::PyPairsStrategy>()?;

    // ---- Spread / multi-leg strategy ----
    m.add_class::<spreads::PyOptionType>()?;
    m.add_class::<spreads::PyLegConfig>()?;
    m.add_class::<spreads::PySpreadConfig>()?;
    m.add_class::<spreads::PySpreadBacktest>()?;

    // Convenience constructors
    m.add_function(wrap_pyfunction!(spreads::straddle_config, m)?)?;
    m.add_function(wrap_pyfunction!(spreads::strangle_config, m)?)?;
    m.add_function(wrap_pyfunction!(spreads::iron_condor_config, m)?)?;

    // Parallel batch functions
    m.add_function(wrap_pyfunction!(spreads::run_spreads_batch, m)?)?;
    m.add_function(wrap_pyfunction!(spreads::run_batch, m)?)?;

    // ---- Monte Carlo ----
    m.add_function(wrap_pyfunction!(monte_carlo::simulate, m)?)?;
    m.add_function(wrap_pyfunction!(monte_carlo::confidence_intervals, m)?)?;
    m.add_function(wrap_pyfunction!(monte_carlo::simulate_correlated, m)?)?;

    Ok(())
}
