//! flinttrade-backtest: FlintTrade's tick-level backtest engine.
//!
//! Plain Rust with no Python dependency. `flinttrade-backtest-py` wraps it as
//! the `tick_engine` Python module. Provides:
//! - Bar-by-bar simulation with configurable slippage, commission, lot size
//! - Built-in EMA crossover strategy
//! - Pairs trading with OLS cointegration signal
//! - Options strategy (straddle / strangle) with Black-Scholes Greeks
//! - Multi-leg spread backtesting with parallel batch execution (Rayon)
//! - Enhanced metrics: Sharpe, Sortino, Omega, SQN, Payoff, Recovery Factor
//! - Indian market session tracker (NSE/MCX/CDS)
//! - Monte Carlo GBM simulation with Cholesky correlated paths
//!
//! The NSE session clock, the Black-Scholes Greeks and the EMA come from
//! `flinttrade-core` (`session`, `options`, `indicators`); the engine keeps
//! thin adapters that hold its call signatures and, where the core differs
//! with no signed-off register row, its old answers (docs/RUST.md, "The tick
//! engine"). `crates/backtest/tests/core_port.rs` checks every case against
//! vectors recorded from the engine's own copies before they were deleted.
//!
//! # Example
//! ```
//! use flinttrade_backtest::TickSimulator;
//!
//! let sim = TickSimulator::new(100_000.0, 0.001, 20.0, 1.0);
//! let bars = [
//!     [1.0, 100.0, 101.0, 99.0, 100.5, 10.0],
//!     [2.0, 101.0, 102.0, 100.0, 101.5, 10.0],
//! ];
//! let result = sim.run(&bars, &[1, 0]).unwrap();
//! assert_eq!(result.total_trades, 1);
//! ```

pub mod errors;
pub mod metrics;
pub mod monte_carlo;
pub mod session;
pub mod simulator;
pub mod strategies;
pub mod types;

pub use errors::EngineError;
pub use session::{SessionConfig, SessionState, SessionTracker, nse_cash_phase_on};
pub use simulator::{Bar, SimulationResult, TickSimulator, Trade};
pub use strategies::{
    options::{Greeks, OptionStrategyType, OptionsConfig, OptionsStrategy, black_scholes_greeks},
    pairs::{PairsStrategy, Strategy},
    spreads::{
        LegConfig, OptionType, RawSpreadBatchItem, SpreadBacktest, SpreadBatchItem, SpreadConfig,
        iron_condor_config, run_batch, run_batch_checked, run_spreads_batch,
        run_spreads_batch_checked, straddle_config, strangle_config,
    },
};
pub use types::{BacktestResult, Signal, Tick};
