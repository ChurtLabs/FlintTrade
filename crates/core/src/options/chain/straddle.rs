//! Straddle and short-premium maths (the screener's `straddle_pnl` and
//! `straddle_simulator`): a short straddle marked through a candle series
//! with re-hedges, and at-expiry figures for a short straddle, iron condor,
//! iron butterfly and any set of legs.

use super::ChainError;
use super::num::{np_round, py_max, py_round, py_round_int};
use crate::codes::codes;

/// One candle of the simulation. A missing close reads as the strike in
/// force; a missing high or low reads as the close.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Deserialize)]
pub struct StraddleCandle {
    /// Unix seconds.
    pub time: i64,
    /// Close.
    pub close: Option<f64>,
    /// High.
    pub high: Option<f64>,
    /// Low.
    pub low: Option<f64>,
}

codes! {
    /// Which way spot had moved from entry when a re-hedge was made.
    Move, "move" {
        /// Above the entry spot.
        Up => "UP",
        /// At or below it.
        Down => "DOWN",
    }
}

/// A re-hedge.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Adjustment {
    /// The candle's time.
    pub timestamp: i64,
    /// The worst P&L in the candle that set it off.
    pub trigger_pnl: f64,
    /// The new strike: the close rounded to the nearest 50.
    pub new_strike: i64,
    /// Which way spot had moved.
    pub direction: Move,
}

/// The simulated P&L, in points per unit.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct StraddlePnl {
    /// Each candle's time.
    pub timestamps: Vec<i64>,
    /// P&L at each close, to 2 places.
    pub pnl_series: Vec<f64>,
    /// The re-hedges, in order.
    pub adjustments: Vec<Adjustment>,
    /// The best P&L, to 2 places.
    pub max_pnl: f64,
    /// The worst P&L, to 2 places.
    pub min_pnl: f64,
    /// The last P&L.
    pub final_pnl: f64,
    /// Call plus put premium received.
    pub initial_premium: f64,
}

/// The straddle's estimated cost to buy back: its intrinsic value plus the
/// mean entry premium, less half the move from entry (not below 0).
fn straddle_value(spot: f64, strike: f64, ce: f64, pe: f64, entry: f64) -> f64 {
    let intrinsic = (spot - strike).abs();
    let atm_premium = (ce + pe) / 2.0;
    let decay = py_max(0.0, atm_premium - (spot - entry).abs() * 0.5);
    intrinsic + decay
}

/// A short straddle at `strike` marked at each candle's close. When the
/// worst P&L in a candle falls `adjustment_points` below the level after
/// the last re-hedge, it re-hedges to the strike nearest the close (in 50s)
/// at 90% of the buy-back cost. `open` is the first candle's open (the
/// strike when missing). No candles, or a premium at or below 0, gives an
/// empty series.
///
/// # Errors
///
/// [`ChainError::NotFinite`] or [`ChainError::Overflow`] when a re-hedge's
/// close cannot be rounded to a whole strike.
#[allow(clippy::cast_precision_loss)]
pub fn straddle_pnl(
    candles: &[StraddleCandle],
    open: Option<f64>,
    strike: f64,
    ce_premium: f64,
    pe_premium: f64,
    adjustment_points: f64,
) -> Result<StraddlePnl, ChainError> {
    let initial_premium = ce_premium + pe_premium;
    if candles.is_empty() || ce_premium <= 0.0 || pe_premium <= 0.0 {
        return Ok(StraddlePnl {
            timestamps: Vec::new(),
            pnl_series: Vec::new(),
            adjustments: Vec::new(),
            max_pnl: 0.0,
            min_pnl: 0.0,
            final_pnl: 0.0,
            initial_premium,
        });
    }
    let entry = open.unwrap_or(strike);
    let mut last_level = 0.0;
    let mut current_strike = strike;
    let mut premium = initial_premium;
    let (mut best, mut worst) = (f64::NEG_INFINITY, f64::INFINITY);
    let mut timestamps = Vec::with_capacity(candles.len());
    let mut series = Vec::with_capacity(candles.len());
    let mut adjustments = Vec::new();
    for candle in candles {
        let close = candle.close.unwrap_or(current_strike);
        let high = candle.high.unwrap_or(close);
        let low = candle.low.unwrap_or(close);
        let value = straddle_value(close, current_strike, ce_premium, pe_premium, entry);
        let pnl = premium - value;
        let high_value = straddle_value(high, current_strike, ce_premium, pe_premium, entry);
        let low_value = straddle_value(low, current_strike, ce_premium, pe_premium, entry);
        let worst_pnl = premium - py_max(high_value, low_value);
        if adjustment_points > 0.0 && last_level - worst_pnl >= adjustment_points {
            let rounded = py_round_int(close / 50.0).ok_or(if (close / 50.0).is_nan() {
                ChainError::NotFinite
            } else {
                ChainError::Overflow
            })?;
            let new_strike = rounded.checked_mul(50).ok_or(ChainError::Overflow)?;
            adjustments.push(Adjustment {
                timestamp: candle.time,
                trigger_pnl: worst_pnl,
                new_strike,
                direction: if close > entry { Move::Up } else { Move::Down },
            });
            current_strike = new_strike as f64;
            premium = py_max(0.0, value * 0.9);
            last_level = premium - value;
        }
        timestamps.push(candle.time);
        series.push(py_round(pnl, 2));
        best = py_max(best, pnl);
        worst = super::num::py_min(worst, pnl);
    }
    let final_pnl = series.last().copied().unwrap_or(0.0);
    if best == f64::NEG_INFINITY {
        best = 0.0;
    }
    if worst == f64::INFINITY {
        worst = 0.0;
    }
    Ok(StraddlePnl {
        timestamps,
        pnl_series: series,
        adjustments,
        max_pnl: py_round(best, 2),
        min_pnl: py_round(worst, 2),
        final_pnl: py_round(final_pnl, 2),
        initial_premium,
    })
}

/// A short straddle's figures at expiry; money figures are per lot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct ShortStraddle {
    /// Call plus put premium per unit, to 2 places.
    pub total_premium: f64,
    /// Premium per lot, to 2 places.
    pub max_profit: f64,
    /// Premium per unit, to 2 places.
    pub max_profit_per_unit: f64,
    /// Strike less premium, to 2 places.
    pub breakeven_low: f64,
    /// Strike plus premium, to 2 places.
    pub breakeven_high: f64,
    /// P&L per lot with spot `adjustment_points` above the strike.
    pub loss_at_plus_n: f64,
    /// P&L per lot with spot `adjustment_points` below the strike.
    pub loss_at_minus_n: f64,
    /// Whether spot is within 2% of the strike.
    pub is_atm: bool,
}

#[allow(clippy::cast_precision_loss)]
fn short_straddle_at(spot: f64, strike: f64, ce: f64, pe: f64, lot_size: i64) -> f64 {
    let call_loss = py_max(0.0, spot - strike);
    let put_loss = py_max(0.0, strike - spot);
    py_round(((ce + pe) - (call_loss + put_loss)) * lot_size as f64, 2)
}

/// A short straddle at `strike`.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn short_straddle(
    spot: f64,
    strike: f64,
    call_premium: f64,
    put_premium: f64,
    lot_size: i64,
    adjustment_points: f64,
) -> ShortStraddle {
    let total = call_premium + put_premium;
    ShortStraddle {
        total_premium: py_round(total, 2),
        max_profit: py_round(total * lot_size as f64, 2),
        max_profit_per_unit: py_round(total, 2),
        breakeven_low: py_round(strike - total, 2),
        breakeven_high: py_round(strike + total, 2),
        loss_at_plus_n: py_round(
            short_straddle_at(
                strike + adjustment_points,
                strike,
                call_premium,
                put_premium,
                lot_size,
            ),
            2,
        ),
        loss_at_minus_n: py_round(
            short_straddle_at(
                strike - adjustment_points,
                strike,
                call_premium,
                put_premium,
                lot_size,
            ),
            2,
        ),
        is_atm: (spot - strike).abs() / py_max(spot, 1e-9) <= 0.02,
    }
}

/// The strikes and premiums of an iron condor's four legs.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
pub struct CondorLegs {
    /// The call sold.
    pub sell_call_strike: f64,
    /// The call bought above it.
    pub buy_call_strike: f64,
    /// The put sold.
    pub sell_put_strike: f64,
    /// The put bought below it.
    pub buy_put_strike: f64,
    /// Premium received for the call.
    pub sell_call_premium: f64,
    /// Premium paid for the call hedge.
    pub buy_call_premium: f64,
    /// Premium received for the put.
    pub sell_put_premium: f64,
    /// Premium paid for the put hedge.
    pub buy_put_premium: f64,
}

/// An iron condor's figures at expiry, to 2 places; money figures per lot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct IronCondor {
    /// Net credit per unit.
    pub net_premium: f64,
    /// Net credit per lot.
    pub max_profit: f64,
    /// The call spread's worst loss per lot.
    pub max_loss_call: f64,
    /// The put spread's worst loss per lot.
    pub max_loss_put: f64,
    /// The larger of the two.
    pub max_loss: f64,
    /// Sold put less the credit.
    pub breakeven_low: f64,
    /// Sold call plus the credit.
    pub breakeven_high: f64,
}

/// A short iron condor.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn iron_condor(legs: &CondorLegs, lot_size: i64) -> IronCondor {
    let lot = lot_size as f64;
    let call_credit = legs.sell_call_premium - legs.buy_call_premium;
    let put_credit = legs.sell_put_premium - legs.buy_put_premium;
    let net = call_credit + put_credit;
    let loss_call = ((legs.buy_call_strike - legs.sell_call_strike) - call_credit) * lot;
    let loss_put = ((legs.sell_put_strike - legs.buy_put_strike) - put_credit) * lot;
    IronCondor {
        net_premium: py_round(net, 2),
        max_profit: py_round(net * lot, 2),
        max_loss_call: py_round(loss_call, 2),
        max_loss_put: py_round(loss_put, 2),
        max_loss: py_round(py_max(loss_call, loss_put), 2),
        breakeven_low: py_round(legs.sell_put_strike - net, 2),
        breakeven_high: py_round(legs.sell_call_strike + net, 2),
    }
}

/// The strikes and premiums of an iron butterfly.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
pub struct ButterflyLegs {
    /// The strike both sold legs share.
    pub atm_strike: f64,
    /// The call bought above it.
    pub buy_call_strike: f64,
    /// The put bought below it.
    pub buy_put_strike: f64,
    /// Premium received for the call.
    pub sell_call_premium: f64,
    /// Premium received for the put.
    pub sell_put_premium: f64,
    /// Premium paid for the call hedge.
    pub buy_call_premium: f64,
    /// Premium paid for the put hedge.
    pub buy_put_premium: f64,
}

/// An iron butterfly's figures at expiry, to 2 places; money per lot.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct IronButterfly {
    /// Net credit per unit.
    pub net_premium: f64,
    /// Net credit per lot.
    pub max_profit: f64,
    /// Worst loss per lot above the call wing.
    pub max_loss_upside: f64,
    /// Worst loss per lot below the put wing.
    pub max_loss_downside: f64,
    /// The larger of the two.
    pub max_loss: f64,
    /// Strike less the credit.
    pub breakeven_low: f64,
    /// Strike plus the credit.
    pub breakeven_high: f64,
}

/// A short iron butterfly.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn iron_butterfly(legs: &ButterflyLegs, lot_size: i64) -> IronButterfly {
    let lot = lot_size as f64;
    let net = (legs.sell_call_premium + legs.sell_put_premium)
        - (legs.buy_call_premium + legs.buy_put_premium);
    let up = ((legs.buy_call_strike - legs.atm_strike) - net) * lot;
    let down = ((legs.atm_strike - legs.buy_put_strike) - net) * lot;
    IronButterfly {
        net_premium: py_round(net, 2),
        max_profit: py_round(net * lot, 2),
        max_loss_upside: py_round(up, 2),
        max_loss_downside: py_round(down, 2),
        max_loss: py_round(py_max(up, down), 2),
        breakeven_low: py_round(legs.atm_strike - net, 2),
        breakeven_high: py_round(legs.atm_strike + net, 2),
    }
}

/// One leg of an at-expiry P&L curve.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
pub struct CurveLeg {
    /// A call (else a put).
    pub is_call: bool,
    /// Sold (else bought).
    pub is_sell: bool,
    /// Strike; legs at or below 0 are skipped.
    pub strike: f64,
    /// Premium received or paid per unit.
    pub premium: f64,
    /// Units.
    pub quantity: f64,
}

/// `np.maximum(0.0, x)`: 0 unless `x` is above it or NaN.
fn np_maximum0(x: f64) -> f64 {
    if 0.0 >= x { 0.0 } else { x }
}

/// The P&L per unit at expiry at each spot, to 2 places (`np.round`). With
/// no spots or no legs, zeros.
#[must_use]
pub fn pnl_curve(spots: &[f64], legs: &[CurveLeg]) -> Vec<f64> {
    if spots.is_empty() || legs.is_empty() {
        return vec![0.0; spots.len()];
    }
    let mut total = vec![0.0_f64; spots.len()];
    for leg in legs.iter().filter(|l| l.strike > 0.0 || l.strike.is_nan()) {
        for (sum, &spot) in total.iter_mut().zip(spots) {
            let intrinsic = np_maximum0(if leg.is_call {
                spot - leg.strike
            } else {
                leg.strike - spot
            });
            *sum += if leg.is_sell {
                (leg.premium - intrinsic) * leg.quantity
            } else {
                (intrinsic - leg.premium) * leg.quantity
            };
        }
    }
    total.into_iter().map(|v| np_round(v, 2)).collect()
}
