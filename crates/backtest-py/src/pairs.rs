//! The `PairsStrategy` class.

use flinttrade_backtest::Decimal;
use flinttrade_backtest::Strategy;
use flinttrade_backtest::strategies::pairs::PairsStrategy;
use pyo3::prelude::*;

use crate::money::Money;
use crate::types::PyBacktestResult;
use crate::value_error;

/// Pairs trading strategy driven by Z-score on the OLS spread.
///
/// Maintains a rolling window of prices for both legs and computes the
/// hedge ratio via simple linear regression. The Z-score of the residual
/// series triggers entries and exits.
#[pyclass(name = "PairsStrategy")]
pub struct PyPairsStrategy(PairsStrategy);

#[pymethods]
impl PyPairsStrategy {
    #[new]
    #[pyo3(
        signature = (
            name,
            entry_z = 2.0,
            exit_z = 0.5,
            lookback = 20,
            lot_size = 1.0,
            commission = Money(Decimal::from(20)),
            slippage_pct = Money(Decimal::new(1, 3))
        ),
        text_signature = "(name, entry_z=2.0, exit_z=0.5, lookback=20, lot_size=1.0, commission=20, slippage_pct=Decimal('0.001'))"
    )]
    pub fn new(
        name: String,
        entry_z: f64,
        exit_z: f64,
        lookback: usize,
        lot_size: f64,
        commission: Money,
        slippage_pct: Money,
    ) -> Self {
        Self(PairsStrategy::new(
            name,
            entry_z,
            exit_z,
            lookback,
            lot_size,
            commission.0,
            slippage_pct.0,
        ))
    }

    /// Run a full backtest across two aligned bar series.
    ///
    /// Each bar is `[timestamp, open, high, low, close, volume]`.
    /// Both lists must have the same length. Money comes back as `Decimal`.
    pub fn run(
        &mut self,
        leg1_bars: Vec<[f64; 6]>,
        leg2_bars: Vec<[f64; 6]>,
        initial_capital: Money,
    ) -> PyResult<PyBacktestResult> {
        self.0
            .run(leg1_bars, leg2_bars, initial_capital.0)
            .map(PyBacktestResult::from)
            .map_err(value_error)
    }

    fn __repr__(&self) -> String {
        format!(
            "PairsStrategy(name='{}', entry_z={:.1}, exit_z={:.1}, lookback={})",
            self.0.name(),
            self.0.entry_z(),
            self.0.exit_z(),
            self.0.lookback()
        )
    }
}
