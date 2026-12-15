//! Portfolio aggregates (the screener's `greeks` and `portfolio_greeks`):
//! signed position exposures and their exact totals, IV percentile and rank
//! of a series, Greeks P&L attribution, the put-call ratio of bought lots and
//! the payout surface over candidate settlement prices.

use super::ChainError;
use super::num::{first_max, first_min, fsum, int_ratio, py_round, sorted_by_key};
use crate::codes::codes;
use crate::options::OptionKind;

/// One position's Greeks per unit and its signed size (lots times lot size,
/// negative when sold).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
pub struct PositionIn {
    /// Delta per unit.
    pub delta: f64,
    /// Gamma per unit.
    pub gamma: f64,
    /// Theta per unit.
    pub theta: f64,
    /// Vega per unit.
    pub vega: f64,
    /// Signed units.
    pub weight: i64,
}

/// A position's exposures.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Exposure {
    /// Delta times the signed size.
    pub delta: f64,
    /// Gamma times the signed size.
    pub gamma: f64,
    /// Theta times the signed size.
    pub theta: f64,
    /// Vega times the signed size.
    pub vega: f64,
}

/// Every position's exposure and the exact totals.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Exposures {
    /// In input order.
    pub positions: Vec<Exposure>,
    /// Correctly rounded total delta (`math.fsum`).
    pub net_delta: f64,
    /// Total gamma.
    pub net_gamma: f64,
    /// Total theta.
    pub net_theta: f64,
    /// Total vega.
    pub net_vega: f64,
    /// Whether net delta is within 5 either side of 0.
    pub is_delta_neutral: bool,
}

/// Signed exposures and their totals.
///
/// # Errors
///
/// [`ChainError::IntermediateOverflow`] or [`ChainError::InfMinusInf`] where
/// `math.fsum` raises.
#[allow(clippy::cast_precision_loss)]
pub fn exposures(positions: &[PositionIn]) -> Result<Exposures, ChainError> {
    let scaled: Vec<Exposure> = positions
        .iter()
        .map(|p| {
            let w = p.weight as f64;
            Exposure {
                delta: p.delta * w,
                gamma: p.gamma * w,
                theta: p.theta * w,
                vega: p.vega * w,
            }
        })
        .collect();
    let net_delta = fsum(scaled.iter().map(|e| e.delta))?;
    Ok(Exposures {
        net_gamma: fsum(scaled.iter().map(|e| e.gamma))?,
        net_theta: fsum(scaled.iter().map(|e| e.theta))?,
        net_vega: fsum(scaled.iter().map(|e| e.vega))?,
        is_delta_neutral: net_delta.abs() < 5.0,
        net_delta,
        positions: scaled,
    })
}

/// The exact sum of `values` (`math.fsum`), for totals the screener adds
/// exactly, such as net rho.
///
/// # Errors
///
/// As [`exposures`].
pub fn exact_total(values: &[f64]) -> Result<f64, ChainError> {
    Ok(fsum(values.iter().copied())?)
}

fn finite(history: &[f64]) -> Result<(), ChainError> {
    if history.iter().all(|v| v.is_finite()) {
        Ok(())
    } else {
        Err(ChainError::NotFinite)
    }
}

/// The share of earlier readings below the last one (`bisect_left` on the
/// sorted earlier readings), from 0 to 1; 0 for fewer than two readings.
///
/// # Errors
///
/// [`ChainError::NotFinite`] when a reading is NaN or infinite.
#[allow(clippy::cast_precision_loss)]
pub fn iv_percentile_series(history: &[f64]) -> Result<f64, ChainError> {
    finite(history)?;
    let Some((&current, earlier)) = history.split_last().filter(|_| history.len() >= 2) else {
        return Ok(0.0);
    };
    let prior: Vec<f64> = sorted_by_key(earlier)
        .into_iter()
        .map(|i| earlier[i])
        .collect();
    let (mut lo, mut hi) = (0, prior.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if prior[mid] < current {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    Ok(lo as f64 / prior.len() as f64)
}

/// The last reading within the range of all readings, from 0 to 1; 0 for
/// fewer than two readings or no range.
///
/// # Errors
///
/// [`ChainError::NotFinite`] when a reading is NaN or infinite.
pub fn iv_rank_series(history: &[f64]) -> Result<f64, ChainError> {
    finite(history)?;
    if history.len() < 2 {
        return Ok(0.0);
    }
    let low = history[first_min(history.iter().copied()).unwrap_or(0)];
    let high = history[first_max(history.iter().copied()).unwrap_or(0)];
    let last = history[history.len() - 1];
    Ok(if high > low {
        (last - low) / (high - low)
    } else {
        0.0
    })
}

/// Greeks P&L for a move: delta, gamma (to 4 places), theta and vega P&L to
/// 2 places, and their exact total to 2 places.
///
/// # Errors
///
/// As [`exposures`].
pub fn pnl_attribution(
    net_delta: f64,
    net_gamma: f64,
    net_theta: f64,
    net_vega: f64,
    spot_move: f64,
    iv_change: f64,
    days: f64,
) -> Result<[f64; 5], ChainError> {
    let parts = [
        net_delta * spot_move,
        net_gamma * (spot_move * spot_move) / 2.0,
        net_theta * days,
        net_vega * iv_change,
    ];
    let total = fsum(parts)?;
    Ok([
        py_round(parts[0], 2),
        py_round(parts[1], 4),
        py_round(parts[2], 2),
        py_round(parts[3], 2),
        py_round(total, 2),
    ])
}

/// A position for the put-call ratio.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcrPosition {
    /// Call, put, or neither (`None`).
    pub kind: Option<OptionKind>,
    /// Bought (else sold).
    pub is_buy: bool,
    /// Lots.
    pub lots: i64,
}

/// Bought put lots over bought call lots, to 4 places; 0 without call lots.
///
/// # Errors
///
/// [`ChainError::Overflow`] when a total does not fit 64 bits.
pub fn portfolio_pcr(positions: &[PcrPosition]) -> Result<f64, ChainError> {
    let lots = |kind| {
        super::total(
            positions
                .iter()
                .filter(|p| p.is_buy && p.kind == Some(kind))
                .map(|p| p.lots),
        )
    };
    let (calls, puts) = (lots(OptionKind::Call)?, lots(OptionKind::Put)?);
    Ok(if calls == 0 {
        0.0
    } else {
        py_round(int_ratio(puts, calls), 4)
    })
}

/// The payout to holders at each candidate settlement price.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct PainSurface {
    /// The price with the largest payout (the first of equals).
    pub max_pain_strike: f64,
    /// Each distinct price and its payout to 2 places, in first-seen order
    /// (a repeated price keeps its first place and its last payout).
    pub pain_by_strike: Vec<(f64, f64)>,
    /// The price with the smallest payout.
    pub min_pain_strike: f64,
}

/// Payouts `lot_size * sum_j (max(K_i - K_j, 0) CE_j + max(K_j - K_i, 0)
/// PE_j)` at each strike `K_i`, added in strike order.
///
/// # Errors
///
/// [`PainError`] without strikes or when the lists differ in length.
#[allow(clippy::cast_precision_loss)]
pub fn pain_surface(
    strikes: &[f64],
    ce_oi: &[i64],
    pe_oi: &[i64],
    lot_size: i64,
) -> Result<PainSurface, PainError> {
    if strikes.is_empty() {
        return Err(PainError::NoStrikes);
    }
    if strikes.len() != ce_oi.len() || strikes.len() != pe_oi.len() {
        return Err(PainError::LengthMismatch);
    }
    let payouts: Vec<f64> = strikes
        .iter()
        .map(|&k| {
            let calls: f64 = dot(strikes.iter().map(|&j| np_max0(k - j)), ce_oi);
            let puts: f64 = dot(strikes.iter().map(|&j| np_max0(-(k - j))), pe_oi);
            (calls + puts) * lot_size as f64
        })
        .collect();
    let mut surface: Vec<(f64, f64)> = Vec::with_capacity(strikes.len());
    for (&k, &p) in strikes.iter().zip(&payouts) {
        let value = py_round(p, 2);
        // The dict keeps a repeated key's first place and its last value.
        match surface
            .iter_mut()
            .find(|(seen, _)| !seen.is_nan() && *seen == k)
        {
            Some(slot) => slot.1 = value,
            None => surface.push((k, value)),
        }
    }
    let max = first_max(surface.iter().map(|s| s.1)).unwrap_or(0);
    let min = first_min(surface.iter().map(|s| s.1)).unwrap_or(0);
    Ok(PainSurface {
        max_pain_strike: surface[max].0,
        min_pain_strike: surface[min].0,
        pain_by_strike: surface,
    })
}

/// `np.maximum(x, 0)`.
fn np_max0(x: f64) -> f64 {
    if x >= 0.0 || x.is_nan() { x } else { 0.0 }
}

#[allow(clippy::cast_precision_loss)]
fn dot(row: impl Iterator<Item = f64>, oi: &[i64]) -> f64 {
    row.zip(oi).fold(0.0, |acc, (a, &b)| acc + a * b as f64)
}

codes! {
    /// Why the payout surface has no answer.
    PainError, "pain surface error" {
        /// No strikes.
        NoStrikes => "NO_STRIKES",
        /// The strike and OI lists differ in length.
        LengthMismatch => "LENGTH_MISMATCH",
    }
}
