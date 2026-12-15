//! The IV smile and skew of one expiry, where today's IV sits in its
//! history, and the term structure of ATM IV (the screener's `iv_smile` and
//! `iv_analysis`). IVs are in percent; a missing IV is 0.

use super::ChainRow;
use super::num::{first_min, py_max, py_round, py_sum0, sorted_by_key};

/// One strike of the smile.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct SmilePoint {
    /// Strike price.
    pub strike: f64,
    /// `(strike - spot) / spot` in percent, to 3 places.
    pub moneyness: f64,
    /// Call IV, 0 when not positive.
    pub call_iv: f64,
    /// Put IV, 0 when not positive.
    pub put_iv: f64,
    /// The mean of both IVs when both are positive, else the larger, to 4
    /// places.
    pub mid_iv: f64,
    /// Call delta as quoted.
    pub call_delta: f64,
    /// Put delta as quoted.
    pub put_delta: f64,
}

/// The smile of one expiry.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Smile {
    /// Strikes in ascending order.
    pub points: Vec<SmilePoint>,
    /// IV at the strike nearest spot, as `mid_iv` reads it, to 4 places.
    pub atm_iv: f64,
    /// The strike nearest spot (the first of equals); 0 without strikes.
    pub atm_strike: f64,
    /// The 25-delta put's IV less the 25-delta call's, to 4 places; 0 when
    /// either is missing.
    pub skew: f64,
}

fn positive(iv: f64) -> f64 {
    if iv > 0.0 { iv } else { 0.0 }
}

fn mid(call: f64, put: f64) -> f64 {
    if call > 0.0 && put > 0.0 {
        (call + put) / 2.0
    } else {
        py_max(call, put)
    }
}

/// The strike nearest 25 delta on the call (`call`) or put side: among
/// out-of-the-money strikes with a delta, else any with a delta, else the
/// strike nearest 10% out of the money.
fn quarter_delta(rows: &[ChainRow], call: bool, spot: f64) -> Option<&ChainRow> {
    if rows.is_empty() {
        return None;
    }
    let has_delta = |s: &ChainRow| {
        if call {
            s.ce_delta > 0.0
        } else {
            s.pe_delta < 0.0
        }
    };
    let otm = |s: &ChainRow| {
        if call {
            s.strike > spot
        } else {
            s.strike < spot
        }
    };
    let distance = |s: &ChainRow| {
        if call {
            (s.ce_delta - 0.25).abs()
        } else {
            (s.pe_delta.abs() - 0.25).abs()
        }
    };
    let mut candidates: Vec<&ChainRow> = rows.iter().filter(|s| otm(s) && has_delta(s)).collect();
    if candidates.is_empty() {
        candidates = rows.iter().filter(|s| has_delta(s)).collect();
    }
    if candidates.is_empty() {
        let target = if call { spot * 1.10 } else { spot * 0.90 };
        return first_min(rows.iter().map(|s| (s.strike - target).abs())).map(|i| &rows[i]);
    }
    first_min(candidates.iter().map(|s| distance(s))).map(|i| candidates[i])
}

/// The smile of `rows` around a positive `spot`. Without strikes, or with
/// spot at or below 0, every figure is 0.
#[must_use]
pub fn iv_smile(rows: &[ChainRow], spot: f64) -> Smile {
    if rows.is_empty() || spot <= 0.0 {
        return Smile {
            points: Vec::new(),
            atm_iv: 0.0,
            atm_strike: 0.0,
            skew: 0.0,
        };
    }
    let strikes: Vec<f64> = rows.iter().map(|r| r.strike).collect();
    let sorted: Vec<ChainRow> = sorted_by_key(&strikes)
        .into_iter()
        .map(|i| rows[i])
        .collect();
    let points = sorted
        .iter()
        .map(|s| {
            let (call, put) = (positive(s.ce_iv), positive(s.pe_iv));
            SmilePoint {
                strike: s.strike,
                moneyness: py_round((s.strike - spot) / spot * 100.0, 3),
                call_iv: call,
                put_iv: put,
                mid_iv: py_round(mid(call, put), 4),
                call_delta: s.ce_delta,
                put_delta: s.pe_delta,
            }
        })
        .collect();
    let atm = first_min(sorted.iter().map(|s| (s.strike - spot).abs())).map(|i| sorted[i]);
    let (atm_strike, atm_iv) = atm.map_or((spot, 0.0), |a| {
        (a.strike, mid(positive(a.ce_iv), positive(a.pe_iv)))
    });
    let mut skew = 0.0;
    if let (Some(put), Some(call)) = (
        quarter_delta(&sorted, false, spot),
        quarter_delta(&sorted, true, spot),
    ) {
        let (put_iv, call_iv) = (positive(put.pe_iv), positive(call.ce_iv));
        if put_iv > 0.0 && call_iv > 0.0 {
            skew = py_round(put_iv - call_iv, 4);
        }
    }
    Smile {
        points,
        atm_iv: py_round(atm_iv, 4),
        atm_strike,
        skew,
    }
}

/// One strike of the skew.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct SkewPoint {
    /// Strike price.
    pub strike: f64,
    /// Call IV as quoted.
    pub ce_iv: f64,
    /// Put IV as quoted.
    pub pe_iv: f64,
    /// Strike over spot; 0 when spot is not positive.
    pub moneyness: f64,
}

/// IV across the strikes near ATM.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Skew {
    /// Strikes in ascending order.
    pub points: Vec<SkewPoint>,
    /// The mean of call and put IV at the ATM strike (the last such row),
    /// 0 when their sum is not positive or no row is at the ATM strike.
    pub atm_iv: f64,
    /// The lowest strike's put IV less the highest strike's call IV; 0 for
    /// fewer than three strikes.
    pub skew_slope: f64,
}

/// The skew of `near`, the strikes near ATM.
#[must_use]
pub fn iv_skew(near: &[ChainRow], spot: f64, atm_strike: f64) -> Skew {
    let mut atm_iv = 0.0;
    let mut points = Vec::with_capacity(near.len());
    for s in near {
        points.push(SkewPoint {
            strike: s.strike,
            ce_iv: s.ce_iv,
            pe_iv: s.pe_iv,
            moneyness: if spot > 0.0 { s.strike / spot } else { 0.0 },
        });
        if s.strike == atm_strike {
            atm_iv = if s.ce_iv + s.pe_iv > 0.0 {
                (s.ce_iv + s.pe_iv) / 2.0
            } else {
                0.0
            };
        }
    }
    let strikes: Vec<f64> = points.iter().map(|p| p.strike).collect();
    let points: Vec<SkewPoint> = sorted_by_key(&strikes)
        .into_iter()
        .map(|i| points[i])
        .collect();
    let skew_slope = match (points.first(), points.last()) {
        (Some(low), Some(high)) if points.len() >= 3 => low.pe_iv - high.ce_iv,
        _ => 0.0,
    };
    Skew {
        points,
        atm_iv,
        skew_slope,
    }
}

/// Where today's IV sits in its history.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct IvPercentile {
    /// Percentage of readings below today's.
    pub percentile: f64,
    /// Today's IV within the range of readings, in percent; 50 for a
    /// history with no range.
    pub iv_rank: f64,
    /// The lowest reading.
    pub iv_min: f64,
    /// The highest reading.
    pub iv_max: f64,
    /// The mean reading.
    pub iv_mean: f64,
    /// Percentile above 80.
    pub is_high: bool,
    /// Percentile below 20.
    pub is_low: bool,
}

/// IV percentile and rank of `current` among `history`; all 0 without
/// history.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn iv_percentile(current: f64, history: &[f64]) -> IvPercentile {
    if history.is_empty() {
        return IvPercentile {
            percentile: 0.0,
            iv_rank: 0.0,
            iv_min: 0.0,
            iv_max: 0.0,
            iv_mean: 0.0,
            is_high: false,
            is_low: true,
        };
    }
    let sorted: Vec<f64> = sorted_by_key(history)
        .into_iter()
        .map(|i| history[i])
        .collect();
    let below = sorted.iter().filter(|v| **v < current).count();
    let percentile = below as f64 / sorted.len() as f64 * 100.0;
    let (low, high) = (sorted[0], sorted[sorted.len() - 1]);
    let range = high - low;
    IvPercentile {
        percentile,
        iv_rank: if range > 0.0 {
            (current - low) / range * 100.0
        } else {
            50.0
        },
        iv_min: low,
        iv_max: high,
        iv_mean: py_sum0(history) / history.len() as f64,
        is_high: percentile > 80.0,
        is_low: percentile < 20.0,
    }
}

/// One expiry's ATM IVs.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct TermPoint {
    /// The expiry's position in the input.
    pub index: usize,
    /// ATM call IV, 0 when the ATM strike is missing.
    pub atm_ce_iv: f64,
    /// ATM put IV.
    pub atm_pe_iv: f64,
    /// Their mean, 0 when their sum is not positive.
    pub avg_iv: f64,
}

/// ATM IV across expiries.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TermStructure {
    /// By days to expiry, nearest first (equal days in input order).
    pub points: Vec<TermPoint>,
    /// The nearest expiry's IV below the farthest's.
    pub is_contango: bool,
    /// The nearest expiry's IV above the farthest's.
    pub is_backwardation: bool,
}

/// The term structure of expiries given as days to expiry and the ATM
/// strike's call and put IV (`None` when the chain has no ATM strike).
#[must_use]
pub fn iv_term_structure(expiries: &[(f64, Option<(f64, f64)>)]) -> TermStructure {
    let points: Vec<TermPoint> = expiries
        .iter()
        .enumerate()
        .map(|(index, (_, atm))| {
            let (ce, pe) = atm.unwrap_or((0.0, 0.0));
            let avg = match atm {
                Some(_) if ce + pe > 0.0 => (ce + pe) / 2.0,
                _ => 0.0,
            };
            TermPoint {
                index,
                atm_ce_iv: ce,
                atm_pe_iv: pe,
                avg_iv: avg,
            }
        })
        .collect();
    let days: Vec<f64> = expiries.iter().map(|e| e.0).collect();
    let points: Vec<TermPoint> = sorted_by_key(&days)
        .into_iter()
        .map(|i| points[i])
        .collect();
    let (near, far) = (
        points.first().map(|p| p.avg_iv),
        points.last().map(|p| p.avg_iv),
    );
    let two = points.len() >= 2;
    TermStructure {
        is_contango: two && near < far,
        is_backwardation: two && near > far,
        points,
    }
}
