//! The futures basis (the screener's `synthetic_future` and
//! `cash_future_arbitrage`): the synthetic future from put-call parity, the
//! cost of carry, the implied basis, and the cash-future and cross-exchange
//! scans. The rate is a decimal per year, continuously compounded, always
//! passed in; days are calendar days over a 365-day year.

use super::num::{py_round, sorted_by_key_desc};
use crate::codes::codes;

codes! {
    /// The input a basis figure refused.
    BasisInput, "basis input" {
        /// The call price is negative.
        CallPrice => "call_price",
        /// The put price is negative.
        PutPrice => "put_price",
        /// The strike is not positive.
        Strike => "strike",
        /// The days to expiry are negative.
        DaysToExpiry => "days_to_expiry",
        /// The rate is negative.
        RiskFreeRate => "risk_free_rate",
        /// The synthetic future is not positive.
        Synthetic => "synthetic",
        /// The future's price is not positive.
        ActualFuture => "actual_future",
        /// Spot is not positive.
        Spot => "spot",
    }
}

fn refuse(bad: bool, input: BasisInput) -> Result<(), BasisInput> {
    if bad { Err(input) } else { Ok(()) }
}

/// The synthetic future `C - P + K e^(-r t)`, to 2 places.
///
/// # Errors
///
/// The first input refused: a negative price, days or rate, or a strike at
/// or below 0.
pub fn synthetic_future_price(
    call_price: f64,
    put_price: f64,
    strike: f64,
    days_to_expiry: f64,
    rate: f64,
) -> Result<f64, BasisInput> {
    refuse(call_price < 0.0, BasisInput::CallPrice)?;
    refuse(put_price < 0.0, BasisInput::PutPrice)?;
    refuse(strike <= 0.0, BasisInput::Strike)?;
    refuse(days_to_expiry < 0.0, BasisInput::DaysToExpiry)?;
    refuse(rate < 0.0, BasisInput::RiskFreeRate)?;
    let t = days_to_expiry / 365.0;
    Ok(py_round(
        call_price - put_price + strike * (-rate * t).exp(),
        2,
    ))
}

/// Synthetic less actual future, to 2 places.
///
/// # Errors
///
/// [`BasisInput::Synthetic`] or [`BasisInput::ActualFuture`] for a price at
/// or below 0.
pub fn synthetic_spread(synthetic: f64, actual_future: f64) -> Result<f64, BasisInput> {
    refuse(synthetic <= 0.0, BasisInput::Synthetic)?;
    refuse(actual_future <= 0.0, BasisInput::ActualFuture)?;
    Ok(py_round(synthetic - actual_future, 2))
}

/// The cost of carry `K (e^(r t) - 1)`, to 2 places.
///
/// # Errors
///
/// The first input refused.
pub fn cost_of_carry(strike: f64, days_to_expiry: f64, rate: f64) -> Result<f64, BasisInput> {
    refuse(strike <= 0.0, BasisInput::Strike)?;
    refuse(days_to_expiry < 0.0, BasisInput::DaysToExpiry)?;
    refuse(rate < 0.0, BasisInput::RiskFreeRate)?;
    let t = days_to_expiry / 365.0;
    Ok(py_round(strike * ((rate * t).exp() - 1.0), 2))
}

/// The synthetic future at a strike of spot, less spot, to 2 places.
///
/// # Errors
///
/// [`BasisInput::Spot`] for spot at or below 0, else as
/// [`synthetic_future_price`].
pub fn implied_basis(
    call_price: f64,
    put_price: f64,
    spot: f64,
    days_to_expiry: f64,
    rate: f64,
) -> Result<f64, BasisInput> {
    refuse(spot <= 0.0, BasisInput::Spot)?;
    let synthetic = synthetic_future_price(call_price, put_price, spot, days_to_expiry, rate)?;
    Ok(py_round(synthetic - spot, 2))
}

codes! {
    /// What a cash-future basis suggests against the funding rate.
    BasisSignal, "basis signal" {
        /// The future is rich: buy spot, sell the future.
        CashAndCarry => "cash_and_carry",
        /// The future is cheap: sell spot, buy the future.
        Reverse => "reverse",
        /// Within the threshold.
        Fair => "fair",
    }
}

/// One underlying's cash-future basis.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct CashFuture {
    /// Spot, to 2 places.
    pub spot: f64,
    /// The future, to 2 places.
    pub future_price: f64,
    /// Future less spot, to 2 places.
    pub basis: f64,
    /// Basis as a percentage of spot, to 3 places.
    pub basis_pct: f64,
    /// Spot's carry to expiry, `S (e^(r t) - 1)`, to 2 places.
    pub fair_basis: f64,
    /// Basis less fair basis, to 2 places.
    pub mispricing: f64,
    /// The basis as a yearly return (at least one day), to 2 places.
    pub annualised_return_pct: f64,
    /// Against the rate and threshold.
    pub signal: BasisSignal,
}

/// The basis of a future against spot. `None` for a price at or below 0
/// or negative days.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn cash_future(
    spot: f64,
    future_price: f64,
    days_to_expiry: i64,
    rate: f64,
    edge_threshold_pct: f64,
) -> Option<CashFuture> {
    if spot <= 0.0 || future_price <= 0.0 || days_to_expiry < 0 {
        return None;
    }
    let basis = future_price - spot;
    let fair = spot * ((rate * (days_to_expiry.max(0) as f64 / 365.0)).exp() - 1.0);
    let t = days_to_expiry.max(1) as f64 / 365.0;
    let annualised = (basis / spot) / t * 100.0;
    let edge = annualised - rate * 100.0;
    let signal = if edge >= edge_threshold_pct {
        BasisSignal::CashAndCarry
    } else if edge <= -edge_threshold_pct {
        BasisSignal::Reverse
    } else {
        BasisSignal::Fair
    };
    Some(CashFuture {
        spot: py_round(spot, 2),
        future_price: py_round(future_price, 2),
        basis: py_round(basis, 2),
        basis_pct: py_round(basis / spot * 100.0, 3),
        fair_basis: py_round(fair, 2),
        mispricing: py_round(basis - fair, 2),
        annualised_return_pct: py_round(annualised, 2),
        signal,
    })
}

/// One instrument's price gap across two exchanges.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct CrossExchange {
    /// Price on the first exchange, to 2 places.
    pub price_a: f64,
    /// Price on the second, to 2 places.
    pub price_b: f64,
    /// The gap, to 2 places.
    pub spread: f64,
    /// The gap as a percentage of the mid, to 3 places.
    pub spread_pct: f64,
    /// Whether to buy on the first exchange (its price is not higher).
    pub buy_on_a: bool,
}

/// The gap between two prices. `None` for a price at or below 0.
#[must_use]
pub fn cross_exchange(price_a: f64, price_b: f64) -> Option<CrossExchange> {
    if price_a <= 0.0 || price_b <= 0.0 {
        return None;
    }
    let spread = (price_a - price_b).abs();
    let mid = (price_a + price_b) / 2.0;
    let pct = if mid > 0.0 { spread / mid * 100.0 } else { 0.0 };
    Some(CrossExchange {
        price_a: py_round(price_a, 2),
        price_b: py_round(price_b, 2),
        spread: py_round(spread, 2),
        spread_pct: py_round(pct, 3),
        buy_on_a: price_a <= price_b,
    })
}

/// A row of the cash-future scan.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
pub struct CashFutureRow {
    /// Spot.
    pub spot: f64,
    /// The future.
    pub future_price: f64,
    /// Calendar days to the future's expiry.
    pub days_to_expiry: i64,
}

/// A row of the cross-exchange scan.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
pub struct CrossRow {
    /// Price on the first exchange.
    pub price_a: f64,
    /// Price on the second.
    pub price_b: f64,
}

/// Both scans, largest dislocation first; each entry is the row's position
/// and its figures.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ArbitrageScan {
    /// By the size of the yearly edge over the rate.
    pub cash_future: Vec<(usize, CashFuture)>,
    /// By spread percentage.
    pub cross_exchange: Vec<(usize, CrossExchange)>,
}

/// Scans rows for basis dislocations, dropping unusable rows and ranking
/// the rest (equal sizes in input order).
#[must_use]
pub fn arbitrage_scan(
    cash: &[CashFutureRow],
    cross: &[CrossRow],
    rate: f64,
    edge_threshold_pct: f64,
) -> ArbitrageScan {
    let cf: Vec<(usize, CashFuture)> = cash
        .iter()
        .enumerate()
        .filter_map(|(i, r)| {
            cash_future(
                r.spot,
                r.future_price,
                r.days_to_expiry,
                rate,
                edge_threshold_pct,
            )
            .map(|o| (i, o))
        })
        .collect();
    let keys: Vec<f64> = cf
        .iter()
        .map(|(_, o)| (o.annualised_return_pct - rate * 100.0).abs())
        .collect();
    let cash_future = sorted_by_key_desc(&keys)
        .into_iter()
        .map(|i| cf[i])
        .collect();
    let cx: Vec<(usize, CrossExchange)> = cross
        .iter()
        .enumerate()
        .filter_map(|(i, r)| cross_exchange(r.price_a, r.price_b).map(|o| (i, o)))
        .collect();
    let keys: Vec<f64> = cx.iter().map(|(_, o)| o.spread_pct).collect();
    let cross_exchange = sorted_by_key_desc(&keys)
        .into_iter()
        .map(|i| cx[i])
        .collect();
    ArbitrageScan {
        cash_future,
        cross_exchange,
    }
}
