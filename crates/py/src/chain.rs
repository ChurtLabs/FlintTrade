//! Bindings for `flinttrade_core::options::chain`, the screener's
//! option-chain analytics.
//!
//! Chain rows are read straight from the screener's objects by attribute:
//! `StrikeData` (`strike_price`, `ce_oi`, ...) and `OISnapshot` (`strike`,
//! `ce_oi`, `ce_change`, ...). Answers come back as plain dicts, lists and
//! tuples whose keys match the core's field names, with codes as strings.
//! Refusals raise `ValueError` or `OverflowError`, mostly with a stable
//! code; where the screener's callers expect Python's own message, that
//! message.

use pyo3::exceptions::{PyOverflowError, PyValueError};
use pyo3::prelude::*;

use flinttrade_core::options::chain::analytics::{self, Direction, OiRow};
use flinttrade_core::options::chain::basis::{self, BasisInput, CashFutureRow, CrossRow};
use flinttrade_core::options::chain::gamma;
use flinttrade_core::options::chain::portfolio::{self, PainError, PcrPosition, PositionIn};
use flinttrade_core::options::chain::positioning;
use flinttrade_core::options::chain::smile;
use flinttrade_core::options::chain::straddle::{
    self, ButterflyLegs, CondorLegs, CurveLeg, StraddleCandle,
};
use flinttrade_core::options::chain::{ChainError, ChainRow};
use flinttrade_core::options::{OptionKind, RiskFreeRate};

use crate::to_py::to_py;

/// A `StrikeData`, read by attribute.
#[derive(FromPyObject)]
struct StrikeIn {
    #[pyo3(attribute("strike_price"))]
    strike: f64,
    #[pyo3(attribute)]
    ce_oi: i64,
    #[pyo3(attribute)]
    pe_oi: i64,
    #[pyo3(attribute)]
    ce_volume: i64,
    #[pyo3(attribute)]
    pe_volume: i64,
    #[pyo3(attribute)]
    ce_iv: f64,
    #[pyo3(attribute)]
    pe_iv: f64,
    #[pyo3(attribute)]
    ce_delta: f64,
    #[pyo3(attribute)]
    pe_delta: f64,
    #[pyo3(attribute)]
    ce_gamma: f64,
    #[pyo3(attribute)]
    pe_gamma: f64,
    #[pyo3(attribute)]
    ce_ltp: f64,
    #[pyo3(attribute)]
    pe_ltp: f64,
}

impl From<StrikeIn> for ChainRow {
    fn from(s: StrikeIn) -> Self {
        Self {
            strike: s.strike,
            ce_oi: s.ce_oi,
            pe_oi: s.pe_oi,
            ce_volume: s.ce_volume,
            pe_volume: s.pe_volume,
            ce_iv: s.ce_iv,
            pe_iv: s.pe_iv,
            ce_delta: s.ce_delta,
            pe_delta: s.pe_delta,
            ce_gamma: s.ce_gamma,
            pe_gamma: s.pe_gamma,
            ce_ltp: s.ce_ltp,
            pe_ltp: s.pe_ltp,
        }
    }
}

/// An `OISnapshot`, read by attribute.
#[derive(FromPyObject)]
struct OiIn {
    #[pyo3(attribute)]
    strike: f64,
    #[pyo3(attribute)]
    ce_oi: i64,
    #[pyo3(attribute)]
    pe_oi: i64,
    #[pyo3(attribute)]
    ce_change: Option<i64>,
    #[pyo3(attribute)]
    pe_change: Option<i64>,
    #[pyo3(attribute)]
    ce_volume: i64,
    #[pyo3(attribute)]
    pe_volume: i64,
    #[pyo3(attribute)]
    ce_ltp: f64,
    #[pyo3(attribute)]
    pe_ltp: f64,
}

impl From<OiIn> for OiRow {
    fn from(s: OiIn) -> Self {
        Self {
            strike: s.strike,
            ce_oi: s.ce_oi,
            pe_oi: s.pe_oi,
            ce_change: s.ce_change,
            pe_change: s.pe_change,
            ce_volume: s.ce_volume,
            pe_volume: s.pe_volume,
            ce_ltp: s.ce_ltp,
            pe_ltp: s.pe_ltp,
        }
    }
}

fn chain_rows(rows: Vec<StrikeIn>) -> Vec<ChainRow> {
    rows.into_iter().map(ChainRow::from).collect()
}

fn oi_rows(rows: Vec<OiIn>) -> Vec<OiRow> {
    rows.into_iter().map(OiRow::from).collect()
}

fn chain_error(error: ChainError) -> PyErr {
    match error {
        ChainError::Overflow => PyOverflowError::new_err(error.code()),
        ChainError::IntermediateOverflow => {
            PyOverflowError::new_err("intermediate overflow in fsum")
        }
        ChainError::InfMinusInf => PyValueError::new_err("-inf + inf in fsum"),
        ChainError::NotFinite => PyValueError::new_err(error.code()),
    }
}

type Answer<'py> = PyResult<Bound<'py, PyAny>>;

/// A straddle candle: `(time, close, high, low)`, each price None when the
/// candle lacks it.
type CandleIn = (i64, Option<f64>, Option<f64>, Option<f64>);

// ---------------------------------------------------------------------------
// Positioning
// ---------------------------------------------------------------------------

/// Put-call ratios of OI and volume, the totals and the sentiment code.
#[pyfunction]
fn chain_pcr(py: Python<'_>, rows: Vec<StrikeIn>) -> Answer<'_> {
    to_py(
        py,
        &positioning::pcr(&chain_rows(rows)).map_err(chain_error)?,
    )
}

/// OI change per strike of `current` against `previous`.
#[pyfunction]
fn chain_oi_change(py: Python<'_>, current: Vec<StrikeIn>, previous: Vec<StrikeIn>) -> Answer<'_> {
    let got =
        positioning::oi_change(&chain_rows(current), &chain_rows(previous)).map_err(chain_error)?;
    to_py(py, &got)
}

/// Resistance and support at the most positive call and put OI.
#[pyfunction]
fn chain_support_resistance(py: Python<'_>, rows: Vec<StrikeIn>) -> Answer<'_> {
    to_py(py, &positioning::support_resistance(&chain_rows(rows)))
}

/// OI changes of at least `threshold_pct` percent, largest first.
#[pyfunction]
fn chain_oi_spurt(
    py: Python<'_>,
    current: Vec<StrikeIn>,
    previous: Vec<StrikeIn>,
    threshold_pct: f64,
) -> Answer<'_> {
    let got = positioning::oi_spurt(&chain_rows(current), &chain_rows(previous), threshold_pct)
        .map_err(chain_error)?;
    to_py(py, &got)
}

/// Positions of the first `n` strikes by call and by put OI.
#[pyfunction]
fn chain_top_oi_strikes(py: Python<'_>, rows: Vec<StrikeIn>, n: i64) -> Answer<'_> {
    to_py(py, &positioning::top_oi_strikes(&chain_rows(rows), n))
}

/// The OI profile, with changes against `previous` when given.
#[pyfunction]
#[pyo3(signature = (current, previous=None))]
fn chain_oi_profile(
    py: Python<'_>,
    current: Vec<StrikeIn>,
    previous: Option<Vec<StrikeIn>>,
) -> Answer<'_> {
    let previous = previous.map(chain_rows);
    let got =
        positioning::oi_profile(&chain_rows(current), previous.as_deref()).map_err(chain_error)?;
    to_py(py, &got)
}

// ---------------------------------------------------------------------------
// OI analytics
// ---------------------------------------------------------------------------

/// The OI heatmap of the strikes nearest a positive spot, else the most
/// active.
#[pyfunction]
#[pyo3(signature = (rows, n_strikes, spot=None))]
fn chain_oi_heatmap(
    py: Python<'_>,
    rows: Vec<OiIn>,
    n_strikes: i64,
    spot: Option<f64>,
) -> Answer<'_> {
    to_py(
        py,
        &analytics::oi_heatmap(&oi_rows(rows), n_strikes, spot).map_err(chain_error)?,
    )
}

/// Build-up and unwinding signals for a price move code (`up`, `down`,
/// `flat`; anything else reads as neutral).
#[pyfunction]
fn chain_oi_change_analysis<'py>(
    py: Python<'py>,
    rows: Vec<OiIn>,
    price_change: &str,
) -> Answer<'py> {
    let got =
        analytics::oi_change_analysis(&oi_rows(rows), Direction::from_code(price_change).ok());
    to_py(py, &got)
}

/// The signal code for one OI change under a price move (`up`, `down` or
/// `flat`; anything else reads as neutral).
#[pyfunction]
fn chain_oi_signal(price_change: &str, oi_change: i64) -> &'static str {
    analytics::classify(Direction::from_code(price_change).ok(), oi_change).code()
}

/// Primary and secondary levels from OI.
#[pyfunction]
fn chain_support_resistance_levels(py: Python<'_>, rows: Vec<OiIn>) -> Answer<'_> {
    to_py(py, &analytics::support_resistance_levels(&oi_rows(rows)))
}

/// OI changes with a z-score of at least `threshold`, largest first.
#[pyfunction]
fn chain_unusual_oi(py: Python<'_>, rows: Vec<OiIn>, threshold: f64) -> Answer<'_> {
    to_py(py, &analytics::unusual_oi(&oi_rows(rows), threshold))
}

/// Totals and trends of the last `n_sessions` sessions.
#[pyfunction]
fn chain_oi_trend(py: Python<'_>, history: Vec<Vec<OiIn>>, n_sessions: i64) -> Answer<'_> {
    let history: Vec<Vec<OiRow>> = history.into_iter().map(oi_rows).collect();
    to_py(
        py,
        &analytics::oi_trend(&history, n_sessions).map_err(chain_error)?,
    )
}

// ---------------------------------------------------------------------------
// Smile
// ---------------------------------------------------------------------------

/// The IV smile around `spot`.
#[pyfunction]
fn chain_iv_smile(py: Python<'_>, rows: Vec<StrikeIn>, spot: f64) -> Answer<'_> {
    to_py(py, &smile::iv_smile(&chain_rows(rows), spot))
}

/// The IV skew of the strikes near ATM.
#[pyfunction]
fn chain_iv_skew(py: Python<'_>, near: Vec<StrikeIn>, spot: f64, atm_strike: f64) -> Answer<'_> {
    to_py(py, &smile::iv_skew(&chain_rows(near), spot, atm_strike))
}

/// IV percentile and rank of `current` among `history`.
#[pyfunction]
fn chain_iv_percentile(py: Python<'_>, current: f64, history: Vec<f64>) -> Answer<'_> {
    to_py(py, &smile::iv_percentile(current, &history))
}

/// The term structure of `(days, (call_iv, put_iv) or None)` expiries.
#[pyfunction]
fn chain_iv_term_structure(py: Python<'_>, expiries: Vec<(f64, Option<(f64, f64)>)>) -> Answer<'_> {
    to_py(py, &smile::iv_term_structure(&expiries))
}

// ---------------------------------------------------------------------------
// Straddles
// ---------------------------------------------------------------------------

/// The short straddle marked through `(time, close, high, low)` candles.
#[pyfunction]
fn chain_straddle_pnl(
    py: Python<'_>,
    candles: Vec<CandleIn>,
    open: Option<f64>,
    strike: f64,
    ce_premium: f64,
    pe_premium: f64,
    adjustment_points: f64,
) -> Answer<'_> {
    let candles: Vec<StraddleCandle> = candles
        .into_iter()
        .map(|(time, close, high, low)| StraddleCandle {
            time,
            close,
            high,
            low,
        })
        .collect();
    let got = straddle::straddle_pnl(
        &candles,
        open,
        strike,
        ce_premium,
        pe_premium,
        adjustment_points,
    )
    .map_err(|e| match e {
        // Python's own words for round() of a NaN or an infinity.
        ChainError::NotFinite => PyValueError::new_err("cannot convert float NaN to integer"),
        _ => PyOverflowError::new_err("cannot convert float infinity to integer"),
    })?;
    to_py(py, &got)
}

/// A short straddle's figures at expiry.
#[pyfunction]
fn chain_short_straddle(
    py: Python<'_>,
    spot: f64,
    strike: f64,
    call_premium: f64,
    put_premium: f64,
    lot_size: i64,
    adjustment_points: f64,
) -> Answer<'_> {
    let got = straddle::short_straddle(
        spot,
        strike,
        call_premium,
        put_premium,
        lot_size,
        adjustment_points,
    );
    to_py(py, &got)
}

/// A short iron condor's figures at expiry.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
fn chain_iron_condor(
    py: Python<'_>,
    sell_call_strike: f64,
    buy_call_strike: f64,
    sell_put_strike: f64,
    buy_put_strike: f64,
    sell_call_premium: f64,
    buy_call_premium: f64,
    sell_put_premium: f64,
    buy_put_premium: f64,
    lot_size: i64,
) -> Answer<'_> {
    let legs = CondorLegs {
        sell_call_strike,
        buy_call_strike,
        sell_put_strike,
        buy_put_strike,
        sell_call_premium,
        buy_call_premium,
        sell_put_premium,
        buy_put_premium,
    };
    to_py(py, &straddle::iron_condor(&legs, lot_size))
}

/// A short iron butterfly's figures at expiry.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
fn chain_iron_butterfly(
    py: Python<'_>,
    atm_strike: f64,
    buy_call_strike: f64,
    buy_put_strike: f64,
    sell_call_premium: f64,
    sell_put_premium: f64,
    buy_call_premium: f64,
    buy_put_premium: f64,
    lot_size: i64,
) -> Answer<'_> {
    let legs = ButterflyLegs {
        atm_strike,
        buy_call_strike,
        buy_put_strike,
        sell_call_premium,
        sell_put_premium,
        buy_call_premium,
        buy_put_premium,
    };
    to_py(py, &straddle::iron_butterfly(&legs, lot_size))
}

/// P&L per unit at expiry at each spot for `(is_call, is_sell, strike,
/// premium, quantity)` legs.
#[pyfunction]
fn chain_pnl_curve(spots: Vec<f64>, legs: Vec<(bool, bool, f64, f64, f64)>) -> Vec<f64> {
    let legs: Vec<CurveLeg> = legs
        .into_iter()
        .map(|(is_call, is_sell, strike, premium, quantity)| CurveLeg {
            is_call,
            is_sell,
            strike,
            premium,
            quantity,
        })
        .collect();
    straddle::pnl_curve(&spots, &legs)
}

// ---------------------------------------------------------------------------
// Basis
// ---------------------------------------------------------------------------

/// A refused basis input: `ValueError` whose argument is the input's name.
fn basis_error(input: BasisInput) -> PyErr {
    PyValueError::new_err(input.code())
}

/// The synthetic future `C - P + K e^(-r t)`, to 2 places.
#[pyfunction]
fn chain_synthetic_future_price(
    call_price: f64,
    put_price: f64,
    strike: f64,
    days_to_expiry: f64,
    rate: f64,
) -> PyResult<f64> {
    basis::synthetic_future_price(call_price, put_price, strike, days_to_expiry, rate)
        .map_err(basis_error)
}

/// Synthetic less actual future, to 2 places.
#[pyfunction]
fn chain_synthetic_spread(synthetic: f64, actual_future: f64) -> PyResult<f64> {
    basis::synthetic_spread(synthetic, actual_future).map_err(basis_error)
}

/// The cost of carry `K (e^(r t) - 1)`, to 2 places.
#[pyfunction]
fn chain_cost_of_carry(strike: f64, days_to_expiry: f64, rate: f64) -> PyResult<f64> {
    basis::cost_of_carry(strike, days_to_expiry, rate).map_err(basis_error)
}

/// The synthetic future at spot, less spot, to 2 places.
#[pyfunction]
fn chain_implied_basis(
    call_price: f64,
    put_price: f64,
    spot: f64,
    days_to_expiry: f64,
    rate: f64,
) -> PyResult<f64> {
    basis::implied_basis(call_price, put_price, spot, days_to_expiry, rate).map_err(basis_error)
}

/// A future's basis against spot, or None for unusable inputs.
#[pyfunction]
fn chain_cash_future(
    py: Python<'_>,
    spot: f64,
    future_price: f64,
    days_to_expiry: i64,
    rate: f64,
    edge_threshold_pct: f64,
) -> Answer<'_> {
    to_py(
        py,
        &basis::cash_future(spot, future_price, days_to_expiry, rate, edge_threshold_pct),
    )
}

/// The gap between two exchanges' prices, or None for unusable prices.
#[pyfunction]
fn chain_cross_exchange(py: Python<'_>, price_a: f64, price_b: f64) -> Answer<'_> {
    to_py(py, &basis::cross_exchange(price_a, price_b))
}

/// Both scans over `(spot, future, days)` and `(price_a, price_b)` rows:
/// `(position, figures)` pairs, largest dislocation first.
#[pyfunction]
fn chain_arbitrage_scan(
    py: Python<'_>,
    cash: Vec<(f64, f64, i64)>,
    cross: Vec<(f64, f64)>,
    rate: f64,
    edge_threshold_pct: f64,
) -> Answer<'_> {
    let cash: Vec<CashFutureRow> = cash
        .into_iter()
        .map(|(spot, future_price, days_to_expiry)| CashFutureRow {
            spot,
            future_price,
            days_to_expiry,
        })
        .collect();
    let cross: Vec<CrossRow> = cross
        .into_iter()
        .map(|(price_a, price_b)| CrossRow { price_a, price_b })
        .collect();
    to_py(
        py,
        &basis::arbitrage_scan(&cash, &cross, rate, edge_threshold_pct),
    )
}

// ---------------------------------------------------------------------------
// Gamma
// ---------------------------------------------------------------------------

/// OI walls: `{"index", "option_type"}` for the top `n` call then put OI.
#[pyfunction]
fn chain_oi_walls(py: Python<'_>, rows: Vec<StrikeIn>, n: i64) -> Answer<'_> {
    to_py(py, &gamma::oi_walls(&chain_rows(rows), n))
}

/// Positions of the `n` largest absolute net gamma exposures.
#[pyfunction]
fn chain_top_gamma(nets: Vec<Option<f64>>, n: i64) -> Vec<usize> {
    gamma::top_gamma(&nets, n)
}

/// The gamma density surface, or None without strikes or a positive spot.
/// The intraday view needs `rate` with `rate_from`.
#[pyfunction]
#[pyo3(signature = (rows, atm_strike, spot, days, rate=None, rate_from=None))]
fn chain_gamma_density<'py>(
    py: Python<'py>,
    rows: Vec<StrikeIn>,
    atm_strike: f64,
    spot: f64,
    days: f64,
    rate: Option<f64>,
    rate_from: Option<&str>,
) -> Answer<'py> {
    let rate = match (rate, rate_from) {
        (Some(rate), Some(from)) => {
            let day = crate::day(from).map_err(|_| PyValueError::new_err("INVALID_RATE_DATE"))?;
            Some(RiskFreeRate::new(rate, day).map_err(|e| PyValueError::new_err(e.code()))?)
        }
        (None, _) => None,
        (Some(_), None) => return Err(PyValueError::new_err("MISSING_RATE_DATE")),
    };
    let got = gamma::gamma_density(&chain_rows(rows), atm_strike, spot, days, rate)
        .map_err(|e| PyValueError::new_err(e.code()))?;
    to_py(py, &got)
}

// ---------------------------------------------------------------------------
// Portfolio
// ---------------------------------------------------------------------------

/// Signed exposures of `(delta, gamma, theta, vega, signed_units)` and their
/// exact totals.
#[pyfunction]
fn chain_exposures(py: Python<'_>, positions: Vec<(f64, f64, f64, f64, i64)>) -> Answer<'_> {
    let positions: Vec<PositionIn> = positions
        .into_iter()
        .map(|(delta, gamma, theta, vega, weight)| PositionIn {
            delta,
            gamma,
            theta,
            vega,
            weight,
        })
        .collect();
    to_py(py, &portfolio::exposures(&positions).map_err(chain_error)?)
}

/// The exact sum of `values` (`math.fsum`).
#[pyfunction]
fn chain_exact_total(values: Vec<f64>) -> PyResult<f64> {
    portfolio::exact_total(&values).map_err(chain_error)
}

fn history_error(error: ChainError) -> PyErr {
    match error {
        ChainError::NotFinite => PyValueError::new_err("IV history must contain finite readings"),
        other => chain_error(other),
    }
}

/// The share of earlier readings below the last one.
#[pyfunction]
fn chain_iv_percentile_series(history: Vec<f64>) -> PyResult<f64> {
    portfolio::iv_percentile_series(&history).map_err(history_error)
}

/// The last reading within the range of all readings.
#[pyfunction]
fn chain_iv_rank_series(history: Vec<f64>) -> PyResult<f64> {
    portfolio::iv_rank_series(&history).map_err(history_error)
}

/// Delta, gamma, theta and vega P&L and their exact total.
#[pyfunction]
#[allow(clippy::too_many_arguments)]
fn chain_pnl_attribution(
    net_delta: f64,
    net_gamma: f64,
    net_theta: f64,
    net_vega: f64,
    spot_move: f64,
    iv_change: f64,
    days: f64,
) -> PyResult<(f64, f64, f64, f64, f64)> {
    let [d, g, t, v, total] = portfolio::pnl_attribution(
        net_delta, net_gamma, net_theta, net_vega, spot_move, iv_change, days,
    )
    .map_err(chain_error)?;
    Ok((d, g, t, v, total))
}

/// Bought put lots over bought call lots for `(option_type, is_buy, lots)`.
#[pyfunction]
fn chain_portfolio_pcr(positions: Vec<(String, bool, i64)>) -> PyResult<f64> {
    let positions: Vec<PcrPosition> = positions
        .iter()
        .map(|(kind, is_buy, lots)| PcrPosition {
            kind: OptionKind::from_code(kind).ok(),
            is_buy: *is_buy,
            lots: *lots,
        })
        .collect();
    portfolio::portfolio_pcr(&positions).map_err(chain_error)
}

/// The payout surface over candidate settlement prices.
#[pyfunction]
fn chain_pain_surface(
    py: Python<'_>,
    strikes: Vec<f64>,
    ce_oi: Vec<i64>,
    pe_oi: Vec<i64>,
    lot_size: i64,
) -> Answer<'_> {
    let got = portfolio::pain_surface(&strikes, &ce_oi, &pe_oi, lot_size).map_err(|e| {
        PyValueError::new_err(match e {
            PainError::NoStrikes => "strikes list must not be empty",
            PainError::LengthMismatch => {
                "Length mismatch between strikes and open-interest observations"
            }
        })
    })?;
    to_py(py, &got)
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(chain_pcr, module)?)?;
    module.add_function(wrap_pyfunction!(chain_oi_change, module)?)?;
    module.add_function(wrap_pyfunction!(chain_support_resistance, module)?)?;
    module.add_function(wrap_pyfunction!(chain_oi_spurt, module)?)?;
    module.add_function(wrap_pyfunction!(chain_top_oi_strikes, module)?)?;
    module.add_function(wrap_pyfunction!(chain_oi_profile, module)?)?;
    module.add_function(wrap_pyfunction!(chain_oi_heatmap, module)?)?;
    module.add_function(wrap_pyfunction!(chain_oi_change_analysis, module)?)?;
    module.add_function(wrap_pyfunction!(chain_oi_signal, module)?)?;
    module.add_function(wrap_pyfunction!(chain_support_resistance_levels, module)?)?;
    module.add_function(wrap_pyfunction!(chain_unusual_oi, module)?)?;
    module.add_function(wrap_pyfunction!(chain_oi_trend, module)?)?;
    module.add_function(wrap_pyfunction!(chain_iv_smile, module)?)?;
    module.add_function(wrap_pyfunction!(chain_iv_skew, module)?)?;
    module.add_function(wrap_pyfunction!(chain_iv_percentile, module)?)?;
    module.add_function(wrap_pyfunction!(chain_iv_term_structure, module)?)?;
    module.add_function(wrap_pyfunction!(chain_straddle_pnl, module)?)?;
    module.add_function(wrap_pyfunction!(chain_short_straddle, module)?)?;
    module.add_function(wrap_pyfunction!(chain_iron_condor, module)?)?;
    module.add_function(wrap_pyfunction!(chain_iron_butterfly, module)?)?;
    module.add_function(wrap_pyfunction!(chain_pnl_curve, module)?)?;
    module.add_function(wrap_pyfunction!(chain_synthetic_future_price, module)?)?;
    module.add_function(wrap_pyfunction!(chain_synthetic_spread, module)?)?;
    module.add_function(wrap_pyfunction!(chain_cost_of_carry, module)?)?;
    module.add_function(wrap_pyfunction!(chain_implied_basis, module)?)?;
    module.add_function(wrap_pyfunction!(chain_cash_future, module)?)?;
    module.add_function(wrap_pyfunction!(chain_cross_exchange, module)?)?;
    module.add_function(wrap_pyfunction!(chain_arbitrage_scan, module)?)?;
    module.add_function(wrap_pyfunction!(chain_oi_walls, module)?)?;
    module.add_function(wrap_pyfunction!(chain_top_gamma, module)?)?;
    module.add_function(wrap_pyfunction!(chain_gamma_density, module)?)?;
    module.add_function(wrap_pyfunction!(chain_exposures, module)?)?;
    module.add_function(wrap_pyfunction!(chain_exact_total, module)?)?;
    module.add_function(wrap_pyfunction!(chain_iv_percentile_series, module)?)?;
    module.add_function(wrap_pyfunction!(chain_iv_rank_series, module)?)?;
    module.add_function(wrap_pyfunction!(chain_pnl_attribution, module)?)?;
    module.add_function(wrap_pyfunction!(chain_portfolio_pcr, module)?)?;
    module.add_function(wrap_pyfunction!(chain_pain_surface, module)?)?;
    Ok(())
}
