//! Bindings for `flinttrade_core::options`: Black-76 and Black–Scholes prices
//! and Greeks, implied volatility, forwards, time to expiry, open-interest
//! units with gamma exposure and max pain, and payoff analysis.
//!
//! Option kinds cross as `CE`/`PE`, sides as `BUY`/`SELL` and leg kinds as
//! `CE`/`PE`/`FUT`. Prices, volatilities, rates and times are floats, as the
//! option maths is statistical. Every function that discounts takes the
//! risk-free rate (the 91-day Treasury bill yield) as `rate` with the keyword
//! `rate_from`, the ISO date it applies from; there is no default rate. A
//! refusal raises `ValueError` whose only argument is the stable code (`NON_POSITIVE_STRIKE`, ...). Implied
//! volatility returns `(None, reason_code)` rather than raising when there is
//! no answer, because that is an ordinary outcome for a market price.

use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

use flinttrade_core::brokers::{self, Broker};
use flinttrade_core::codes::{OptionKind, Side};
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::options::black_scholes::BlackScholes;
use flinttrade_core::options::black76::Black76;
use flinttrade_core::options::forward::{self, ParityQuote};
use flinttrade_core::options::oi::{self, GexStrike, PainStrike};
use flinttrade_core::options::oi::{OiUnit, OpenInterest};
use flinttrade_core::options::payoff::{self, Leg, LegKind, Underlying};
use flinttrade_core::options::{Greeks, InputError, RiskFreeRate, expiry, normal};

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

/// The dated rate from `rate` and its ISO start date `rate_from`.
fn risk_free(rate: f64, rate_from: &str) -> PyResult<RiskFreeRate> {
    let from = crate::day(rate_from).map_err(code_error("INVALID_RATE_DATE"))?;
    RiskFreeRate::new(rate, from).map_err(input_error)
}

fn black76(
    kind: &str,
    forward: f64,
    strike: f64,
    years: f64,
    rate: RiskFreeRate,
) -> PyResult<Black76> {
    Black76::new(option_kind(kind)?, forward, strike, years, rate).map_err(input_error)
}

fn black_scholes(
    kind: &str,
    spot: f64,
    strike: f64,
    years: f64,
    rate: RiskFreeRate,
) -> PyResult<BlackScholes> {
    BlackScholes::new(option_kind(kind)?, spot, strike, years, rate).map_err(input_error)
}

/// Black-76 price of one unit on `forward`, discounted at `rate`.
#[pyfunction]
#[pyo3(signature = (kind, forward, strike, years, rate, volatility, *, rate_from))]
fn options_black76_price(
    kind: &str,
    forward: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
    rate_from: &str,
) -> PyResult<f64> {
    black76(kind, forward, strike, years, risk_free(rate, rate_from)?)?
        .price(volatility)
        .map_err(input_error)
}

/// Black-76 Greeks per unit, with the forward held fixed.
#[pyfunction]
#[pyo3(signature = (kind, forward, strike, years, rate, volatility, *, rate_from))]
fn options_black76_greeks(
    kind: &str,
    forward: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
    rate_from: &str,
) -> PyResult<GreeksOut> {
    black76(kind, forward, strike, years, risk_free(rate, rate_from)?)?
        .greeks(volatility)
        .map(GreeksOut::from)
        .map_err(input_error)
}

/// Black–Scholes price of one unit on `spot` (no dividends).
#[pyfunction]
#[pyo3(signature = (kind, spot, strike, years, rate, volatility, *, rate_from))]
fn options_black_scholes_price(
    kind: &str,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
    rate_from: &str,
) -> PyResult<f64> {
    black_scholes(kind, spot, strike, years, risk_free(rate, rate_from)?)?
        .price(volatility)
        .map_err(input_error)
}

/// Black–Scholes Greeks per unit, with spot held fixed.
#[pyfunction]
#[pyo3(signature = (kind, spot, strike, years, rate, volatility, *, rate_from))]
fn options_black_scholes_greeks(
    kind: &str,
    spot: f64,
    strike: f64,
    years: f64,
    rate: f64,
    volatility: f64,
    rate_from: &str,
) -> PyResult<GreeksOut> {
    black_scholes(kind, spot, strike, years, risk_free(rate, rate_from)?)?
        .greeks(volatility)
        .map(GreeksOut::from)
        .map_err(input_error)
}

/// Black-76 implied volatility of `price`: `(volatility, None)`, or
/// `(None, reason)` with a code such as `BELOW_INTRINSIC` when there is none.
#[pyfunction]
#[pyo3(signature = (kind, price, forward, strike, years, rate, *, rate_from))]
fn options_implied_volatility(
    kind: &str,
    price: f64,
    forward: f64,
    strike: f64,
    years: f64,
    rate: f64,
    rate_from: &str,
) -> PyResult<(Option<f64>, Option<&'static str>)> {
    Ok(
        match black76(kind, forward, strike, years, risk_free(rate, rate_from)?)?
            .implied_volatility(price)
        {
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
/// `rate` less `carry_yield`. With a future or a chain the rate only
/// discounts. A `spot` needs its `carry_yield` (`MISSING_CARRY_YIELD`): there
/// is no default. Returns `(price, source_code)` or `None`.
#[pyfunction]
#[pyo3(signature = (years, rate, *, rate_from, future=None, quotes=Vec::new(), spot=None, carry_yield=None))]
fn options_forward(
    years: f64,
    rate: f64,
    rate_from: &str,
    future: Option<f64>,
    quotes: Vec<(f64, f64, f64)>,
    spot: Option<f64>,
    carry_yield: Option<f64>,
) -> PyResult<Option<(f64, &'static str)>> {
    let rate = risk_free(rate, rate_from)?;
    let carry_yield = match (spot, carry_yield) {
        (Some(_), None) => return Err(PyValueError::new_err("MISSING_CARRY_YIELD")),
        (_, given) => given.unwrap_or(f64::NAN),
    };
    let quotes: Vec<ParityQuote> = quotes
        .into_iter()
        .map(|(strike, call, put)| ParityQuote { strike, call, put })
        .collect();
    Ok(
        forward::choose(future, &quotes, spot, rate, carry_yield, years)
            .map(|chosen| (chosen.price, chosen.source.code())),
    )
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

/// Years for a number of calendar days to expiry (365 to the year), 0 for
/// zero, negative or non-finite days.
#[pyfunction]
fn options_years_from_days(days: f64) -> f64 {
    expiry::years_from_days(days)
}

/// Open interest converted with its unit (`CONTRACTS`, `UNITS` or
/// `UNKNOWN`): `(contracts as a decimal string or None, units or None)`.
#[pyfunction]
fn options_open_interest(
    value: u64,
    unit: &str,
    lot_size: u64,
) -> PyResult<(Option<String>, Option<u64>)> {
    let oi = open_interest(value, unit)?;
    Ok((
        oi.in_contracts(lot_size).map(|c| c.normalize().to_string()),
        oi.in_units(lot_size),
    ))
}

fn open_interest(value: u64, unit: &str) -> PyResult<OpenInterest> {
    let unit = OiUnit::from_code(unit).map_err(code_error("UNKNOWN_OI_UNIT"))?;
    Ok(OpenInterest { value, unit })
}

/// The open-interest unit (`CONTRACTS`, `UNITS` or `UNKNOWN`) of a broker's
/// market-data feeds, by broker code (`dhan`, `upstox`, ...).
#[pyfunction]
fn options_broker_oi_unit(broker: &str) -> PyResult<&'static str> {
    let broker =
        Broker::from_code(broker).ok_or_else(|| PyValueError::new_err("UNKNOWN_BROKER"))?;
    Ok(brokers::oi_unit(broker).code())
}

/// A chain row for gamma exposure: `(strike, call_gamma, put_gamma, call_oi,
/// put_oi)`, the open interest in the chain's `oi_unit`.
type GexRow = (f64, f64, f64, u64, u64);

/// Gamma exposure, `gamma x OI in units x spot^2 / 100` with puts negative:
/// `{strikes: [(strike, call, put, net)], total_call, total_put, total_net}`,
/// or `None` when the unit is `UNKNOWN` or the inputs cannot give an answer.
#[pyfunction]
fn options_gamma_exposure(
    chain: Vec<GexRow>,
    oi_unit: &str,
    spot: f64,
    lot_size: u64,
) -> PyResult<Option<GexOut>> {
    let rows = chain
        .into_iter()
        .map(|(strike, call_gamma, put_gamma, call, put)| {
            Ok(GexStrike {
                strike,
                call_gamma,
                put_gamma,
                call_oi: open_interest(call, oi_unit)?,
                put_oi: open_interest(put, oi_unit)?,
            })
        })
        .collect::<PyResult<Vec<_>>>()?;
    Ok(oi::gamma_exposure(&rows, spot, lot_size).map(|gex| GexOut {
        strikes: gex
            .strikes
            .iter()
            .map(|line| (line.strike, line.call, line.put, line.net))
            .collect(),
        total_call: gex.total_call,
        total_put: gex.total_put,
        total_net: gex.total_net,
    }))
}

#[derive(IntoPyObject)]
struct GexOut {
    strikes: Vec<(f64, f64, f64, f64)>,
    total_call: f64,
    total_put: f64,
    total_net: f64,
}

/// Max pain over `(strike, call_oi, put_oi)` rows in `oi_unit`:
/// `{strike, payout, payouts: [(strike, payout)]}` with payouts in price
/// times units of the underlying, or `None` when the unit is `UNKNOWN` or
/// the chain holds no open interest.
#[pyfunction]
fn options_max_pain(
    chain: Vec<(f64, u64, u64)>,
    oi_unit: &str,
    lot_size: u64,
) -> PyResult<Option<MaxPainOut>> {
    let rows = chain
        .into_iter()
        .map(|(strike, call, put)| {
            Ok(PainStrike {
                strike,
                call_oi: open_interest(call, oi_unit)?,
                put_oi: open_interest(put, oi_unit)?,
            })
        })
        .collect::<PyResult<Vec<_>>>()?;
    Ok(oi::max_pain(&rows, lot_size).map(|pain| MaxPainOut {
        strike: pain.strike,
        payout: pain.payout,
        payouts: pain.payouts,
    }))
}

#[derive(IntoPyObject)]
struct MaxPainOut {
    strike: f64,
    payout: f64,
    payouts: Vec<(f64, f64)>,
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
#[pyo3(signature = (legs_in, underlying_kind, underlying_price, volatility, years, rate, *, rate_from))]
fn options_position_value(
    legs_in: Vec<LegIn>,
    underlying_kind: &str,
    underlying_price: f64,
    volatility: f64,
    years: f64,
    rate: f64,
    rate_from: &str,
) -> PyResult<f64> {
    payoff::value_before_expiry(
        &legs(legs_in)?,
        underlying(underlying_kind, underlying_price)?,
        volatility,
        years,
        risk_free(rate, rate_from)?,
    )
    .map_err(input_error)
}

/// The position's Greeks (signed quantities times per-unit Greeks).
#[pyfunction]
#[pyo3(signature = (legs_in, underlying_kind, underlying_price, volatility, years, rate, *, rate_from))]
fn options_position_greeks(
    legs_in: Vec<LegIn>,
    underlying_kind: &str,
    underlying_price: f64,
    volatility: f64,
    years: f64,
    rate: f64,
    rate_from: &str,
) -> PyResult<GreeksOut> {
    payoff::position_greeks(
        &legs(legs_in)?,
        underlying(underlying_kind, underlying_price)?,
        volatility,
        years,
        risk_free(rate, rate_from)?,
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
    module.add_function(wrap_pyfunction!(options_years_from_days, module)?)?;
    module.add_function(wrap_pyfunction!(options_open_interest, module)?)?;
    module.add_function(wrap_pyfunction!(options_broker_oi_unit, module)?)?;
    module.add_function(wrap_pyfunction!(options_gamma_exposure, module)?)?;
    module.add_function(wrap_pyfunction!(options_max_pain, module)?)?;
    module.add_function(wrap_pyfunction!(options_payoff_at_expiry, module)?)?;
    module.add_function(wrap_pyfunction!(options_payoff_summary, module)?)?;
    module.add_function(wrap_pyfunction!(options_probability_of_profit, module)?)?;
    module.add_function(wrap_pyfunction!(options_position_value, module)?)?;
    module.add_function(wrap_pyfunction!(options_position_greeks, module)?)?;
    Ok(())
}
