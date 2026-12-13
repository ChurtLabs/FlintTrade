//! The Monte Carlo functions: `simulate`, `confidence_intervals` and
//! `simulate_correlated`.

use std::collections::HashMap;

use flinttrade_backtest::monte_carlo;
use pyo3::prelude::*;

use crate::value_error;

/// Simulate GBM paths for a single asset.
///
/// Args:
///     historical_returns: List of fractional per-period returns.
///     n_paths: Number of paths.
///     n_steps: Steps per path.
///
/// Returns:
///     List of lists, each inner list is one simulated price path.
#[pyfunction]
#[pyo3(signature = (historical_returns, n_paths, n_steps))]
pub fn simulate(
    historical_returns: Vec<f64>,
    n_paths: usize,
    n_steps: usize,
) -> PyResult<Vec<Vec<f64>>> {
    monte_carlo::simulate(&historical_returns, n_paths, n_steps).map_err(value_error)
}

/// Compute confidence-interval terminal values from simulated paths.
///
/// Args:
///     paths: Output from `simulate()`.
///     levels: Quantile levels, e.g. [0.05, 0.50, 0.95].
///
/// Returns:
///     Dict mapping "p{pct}" keys to terminal-value quantiles.
#[pyfunction]
pub fn confidence_intervals(paths: Vec<Vec<f64>>, levels: Vec<f64>) -> HashMap<String, f64> {
    monte_carlo::confidence_intervals(&paths, &levels)
}

/// Simulate correlated multi-asset GBM paths using Cholesky decomposition.
///
/// Args:
///     asset_returns: One list per asset of historical fractional returns.
///     correlation_matrix: Flat row-major n×n correlation matrix.
///     n_paths: Number of paths.
///     n_steps: Steps per path.
///
/// Returns:
///     List of length n_assets, each containing n_paths paths of n_steps values.
#[pyfunction]
#[pyo3(signature = (asset_returns, correlation_matrix, n_paths, n_steps))]
pub fn simulate_correlated(
    asset_returns: Vec<Vec<f64>>,
    correlation_matrix: Vec<f64>,
    n_paths: usize,
    n_steps: usize,
) -> PyResult<Vec<Vec<Vec<f64>>>> {
    monte_carlo::simulate_correlated(&asset_returns, &correlation_matrix, n_paths, n_steps)
        .map_err(value_error)
}
