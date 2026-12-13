//! Bindings for `flinttrade_core::options`: Black-76 and Black–Scholes prices
//! and Greeks, implied volatility, forwards, time to expiry, open-interest
//! units and payoff analysis.
//!
//! Option kinds cross as `CE`/`PE`, sides as `BUY`/`SELL` and leg kinds as
//! `CE`/`PE`/`FUT`. Prices, volatilities, rates and times are floats, as the
//! option maths is statistical. A refusal raises `ValueError` whose only
//! argument is the stable code (`NON_POSITIVE_STRIKE`, ...). Implied
//! volatility returns `(None, reason_code)` rather than raising when there is
//! no answer, because that is an ordinary outcome for a market price.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use flinttrade_core::codes::{OptionKind, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::black_scholes::BlackScholes;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::forward::{self, ParityQuote};
use flinttrade_core::options::oi::{OiUnit, OpenInterest};
use flinttrade_core::options::payoff::{self, Leg, LegKind, Underlying};
use flinttrade_core::options::{Greeks, InputError, expiry, normal};

fn input_error(error: InputError) -> PyErr {
    PyValueError::new_err(error.code())
}

fn code_error<E>(code: &'static str) -> impl FnOnce(E) -> PyErr {
    move |_| PyValueError::new_err(code)
}

fn option_kind(code: &str) -> PyResult<OptionKind> {
    OptionKind::from_code(code).map_err(code_error("UNKNOWN_OPTION_KIND"))
}

/// Greeks per unit as a dict: delta, gamma, vega (per volatility point),
/// theta (per calendar day), rho (per rate point) and `valuation`
/// (`LIVE` or `SETTLED`).
#[derive(IntoPyObject)]
struct GreeksOut {
    delta: f64,
    gamma: f64,
    vega: f64,
    theta: f64,
    rho: f64,
    valuation: &'static str,
}

impl From<Greeks> for GreeksOut {
    fn from(g: Greeks) -> Self {
        Self {
            delta: g.delta,
            gamma: g.gamma,
            vega: g.vega,
            theta: g.theta,
            rho: g.rho,
            valuation: g.valuation.code(),
        }
    }
}

fn black76(kind: &str, forward: f64, strike: f64, years: f64, rate: f64) -> PyResult<Black76> {
    Black76::new(option_kind(kind)?, forward, strike, years, rate).map_err(input_error)
}

fn black_scholes(
    kind: &str,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
) -> PyResult<BlackScholes> {
    BlackScholes::new(option_kind(kind)?, spot, strike, years, rate).map_err(input_error)
}

/// Black-76 price of one unit on `forward`, discounted at `rate`.
#[pyfunction]
fn options_black76_price(
    kind: &str,
    forward: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
) -> PyResult<f64> {
    black76(kind, forward, strike, years, rate)?
        .price(volatility)
        .map_err(input_error)
}

/// Black-76 Greeks per unit, with the forward held fixed.
#[pyfunction]
fn options_black76_greeks(
    kind: &str,
    forward: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
) -> PyResult<GreeksOut> {
    black76(kind, forward, strike, years, rate)?
        .greeks(volatility)
        .map(GreeksOut::from)
        .map_err(input_error)
}

/// Black–Scholes price of one unit on `spot` (no dividends).
#[pyfunction]
fn options_black_scholes_price(
    kind: &str,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
) -> PyResult<f64> {
    black_scholes(kind, spot, strike, years, rate)?
        .price(volatility)
        .map_err(input_error)
}

/// Black–Scholes Greeks per unit, with spot held fixed.
#[pyfunction]
fn options_black_scholes_greeks(
    kind: &str,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
) -> PyResult<GreeksOut> {
    black_scholes(kind, spot, strike, years, rate)?
        .greeks(volatility)
        .map(GreeksOut::from)
        .map_err(input_error)
}

/// Black-76 implied volatility of `price`: `(volatility, None)`, or
/// `(None, reason)` with a code such as `BELOW_INTRINSIC` when there is none.
#[pyfunction]
fn options_implied_volatility(
    kind: &str,
    price: f64,
    forward: f64,
    strike: f64,
    years: f64,
    rate: f64,
) -> PyResult<(Option<f64>, Option<&'static str>)> {
    Ok(
        match black76(kind, forward, strike, years, rate)?.implied_volatility(price) {
            Ok(volatility) => (Some(volatility), None),
            Err(reason) => (None, Some(reason.code())),
        },
    )
}

/// The standard normal distribution function.
#[pyfunction]
fn options_normal_cdf(x: f64) -> f64 {
    normal::cdf(x)
}

/// The forward from the best source given: `future` first, then put-call
/// parity on `quotes` (`(strike, call, put)` triples), then `spot` carried at
/// `rate` less `carry_yield`. Returns `(price, source_code)` or `None`.
#[pyfunction]
#[pyo3(signature = (years, rate, *, future=None, quotes=Vec::new(), spot=None, carry_yield=0.0))]
fn options_forward(
    years: f64,
    rate: f64,
    future: Option<f64>,
    quotes: Vec<(f64, f64, f64)>,
    spot: Option<f64>,
    carry_yield: f64,
) -> Option<(f64, &'static str)> {
    let quotes: Vec<ParityQuote> = quotes
        .into_iter()
        .map(|(strike, call, put)| ParityQuote { strike, call, put })
        .collect();
    forward::choose(future, &quotes, spot, rate, carry_yield, years)
        .map(|chosen| (chosen.price, chosen.source.code()))
}

fn ist_millis(millis: i64) -> PyResult<IstDateTime> {
    IstDateTime::from_unix_millis(millis).ok_or_else(|| PyValueError::new_err("INVALID_TIME"))
}

/// Years from `valuation_ms` to the expiry cut-off `cutoff_ms` (both Unix
/// milliseconds), 0 at or after the cut-off.
#[pyfunction]
fn options_years_to_expiry(valuation_ms: i64, cutoff_ms: i64) -> PyResult<f64> {
    Ok(expiry::years_to_expiry(
        ist_millis(valuation_ms)?,
        ist_millis(cutoff_ms)?,
    ))
}

/// Open interest converted with its unit (`CONTRACTS`, `UNITS` or
/// `UNKNOWN`): `(contracts as a decimal string or None, units or None)`.
#[pyfunction]
fn options_open_interest(
    value: u64,
    unit: &str,
    lot_size: u64,
) -> PyResult<(Option<String>, Option<u64>)> {
    let unit = OiUnit::from_code(unit).map_err(code_error("UNKNOWN_OI_UNIT"))?;
    let oi = OpenInterest { value, unit };
    Ok((
        oi.in_contracts(lot_size).map(|c| c.normalize().to_string()),
        oi.in_units(lot_size),
    ))
}

/// Legs as `(kind, side, quantity, strike, entry_price)` tuples: kind `CE`,
/// `PE` or `FUT`, side `BUY` or `SELL`, quantity in units.
type LegIn = (String, String, u64, f64, f64);

fn legs(input: Vec<LegIn>) -> PyResult<Vec<Leg>> {
    input
        .into_iter()
        .map(|(kind, side, quantity, strike, entry)| {
            let kind = LegKind::from_code(&kind).map_err(code_error("UNKNOWN_LEG_KIND"))?;
            let side = Side::from_code(&side).map_err(code_error("UNKNOWN_SIDE"))?;
            Leg::new(kind, side, quantity, strike, entry).map_err(input_error)
        })
        .collect()
}

fn underlying(kind: &str, price: f64) -> PyResult<Underlying> {
    match kind {
        "FORWARD" => Ok(Underlying::Forward(price)),
        "SPOT" => Ok(Underlying::Spot(price)),
        _ => Err(PyValueError::new_err("UNKNOWN_UNDERLYING")),
    }
}

/// Profit or loss at expiry at each price in `prices`.
#[pyfunction]
fn options_payoff_at_expiry(legs_in: Vec<LegIn>, prices: Vec<f64>) -> PyResult<Vec<f64>> {
    let legs = legs(legs_in)?;
    Ok(prices
        .into_iter()
        .map(|price| payoff::pnl_at_expiry(&legs, price))
        .collect())
}

/// Exact payoff summary: `max_profit`/`max_loss` (None when unbounded) with
/// `max_profit_kind`/`max_loss_kind` (`FINITE` or `UNBOUNDED`), `breakevens`
/// and `net_premium`.
#[derive(IntoPyObject)]
struct SummaryOut {
    max_profit: Option<f64>,
    max_profit_kind: &'static str,
    max_loss: Option<f64>,
    max_loss_kind: &'static str,
    breakevens: Vec<f64>,
    net_premium: f64,
}

#[pyfunction]
fn options_payoff_summary(legs_in: Vec<LegIn>) -> PyResult<SummaryOut> {
    let summary = payoff::summary(&legs(legs_in)?);
    Ok(SummaryOut {
        max_profit: summary.max_profit.amount(),
        max_profit_kind: summary.max_profit.code(),
        max_loss: summary.max_loss.amount(),
        max_loss_kind: summary.max_loss.code(),
        breakevens: summary.breakevens,
        net_premium: summary.net_premium,
    })
}

/// Probability of a profit at expiry under the lognormal at the forward.
#[pyfunction]
fn options_probability_of_profit(
    legs_in: Vec<LegIn>,
    forward: f64,
    volatility: f64,
    years: f64,
) -> PyResult<f64> {
    payoff::probability_of_profit(&legs(legs_in)?, forward, volatility, years).map_err(input_error)
}

/// Profit or loss now, with legs priced on `underlying_kind` (`FORWARD` for
/// Black-76, `SPOT` for Black–Scholes) at `underlying`.
#[pyfunction]
fn options_position_value(
    legs_in: Vec<LegIn>,
    underlying_kind: &str,
    underlying_price: f64,
    volatility: f64,
    years: f64,
    rate: f64,
) -> PyResult<f64> {
    payoff::value_before_expiry(
        &legs(legs_in)?,
        underlying(underlying_kind, underlying_price)?,
        volatility,
        years,
        rate,
    )
    .map_err(input_error)
}

/// The position's Greeks (signed quantities times per-unit Greeks).
#[pyfunction]
fn options_position_greeks(
    legs_in: Vec<LegIn>,
    underlying_kind: &str,
    underlying_price: f64,
    volatility: f64,
    years: f64,
    rate: f64,
) -> PyResult<GreeksOut> {
    payoff::position_greeks(
        &legs(legs_in)?,
        underlying(underlying_kind, underlying_price)?,
        volatility,
        years,
        rate,
    )
    .map(GreeksOut::from)
    .map_err(input_error)
}

pub(crate) fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(options_black76_price, module)?)?;
    module.add_function(wrap_pyfunction!(options_black76_greeks, module)?)?;
    module.add_function(wrap_pyfunction!(options_black_scholes_price, module)?)?;
    module.add_function(wrap_pyfunction!(options_black_scholes_greeks, module)?)?;
    module.add_function(wrap_pyfunction!(options_implied_volatility, module)?)?;
    module.add_function(wrap_pyfunction!(options_normal_cdf, module)?)?;
    module.add_function(wrap_pyfunction!(options_forward, module)?)?;
    module.add_function(wrap_pyfunction!(options_years_to_expiry, module)?)?;
    module.add_function(wrap_pyfunction!(options_open_interest, module)?)?;
    module.add_function(wrap_pyfunction!(options_payoff_at_expiry, module)?)?;
    module.add_function(wrap_pyfunction!(options_payoff_summary, module)?)?;
    module.add_function(wrap_pyfunction!(options_probability_of_profit, module)?)?;
    module.add_function(wrap_pyfunction!(options_position_value, module)?)?;
    module.add_function(wrap_pyfunction!(options_position_greeks, module)?)?;
    Ok(())
}
