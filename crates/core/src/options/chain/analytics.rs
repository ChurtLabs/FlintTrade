//! Open-interest analytics on per-strike OI and its change: the heatmap, the build-up and unwinding signals, primary
//! and secondary levels, unusual OI by z-score and the trend over sessions.

use super::num::{ratio, round_to, sample_std};
use super::{ChainError, total};
use crate::codes::codes;
use crate::indicators::numeric::mean;
use crate::options::OptionKind;

/// One strike's open interest, its change since the last session, volume and
/// prices.
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct OiRow {
    /// Strike price.
    pub strike: f64,
    /// Call OI.
    pub ce_oi: i64,
    /// Put OI.
    pub pe_oi: i64,
    /// Change in call OI; `None` when unknown.
    pub ce_change: Option<i64>,
    /// Change in put OI.
    pub pe_change: Option<i64>,
    /// Call volume.
    pub ce_volume: i64,
    /// Put volume.
    pub pe_volume: i64,
    /// Call last traded price.
    pub ce_ltp: f64,
    /// Put last traded price.
    pub pe_ltp: f64,
}

impl OiRow {
    /// Put OI over call OI; `None` without call OI.
    #[must_use]
    pub fn pcr(&self) -> Option<f64> {
        (self.ce_oi > 0).then(|| ratio(self.pe_oi, self.ce_oi))
    }

    /// Call plus put OI.
    ///
    /// # Errors
    ///
    /// [`ChainError::Overflow`] past 64 bits.
    pub fn total_oi(&self) -> Result<i64, ChainError> {
        super::add(self.ce_oi, self.pe_oi)
    }
}

/// One strike of the heatmap.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct HeatmapEntry {
    /// Strike price.
    pub strike: f64,
    /// Call OI.
    pub ce_oi: i64,
    /// Put OI.
    pub pe_oi: i64,
    /// Call OI as a percentage of the most call OI shown, to 2 places.
    pub ce_oi_pct: f64,
    /// Put OI as a percentage of the most put OI shown, to 2 places.
    pub pe_oi_pct: f64,
    /// Change in call OI.
    pub ce_change: Option<i64>,
    /// Change in put OI.
    pub pe_change: Option<i64>,
    /// The strike's PCR to 4 places.
    pub pcr: Option<f64>,
    /// Whether this is the strike nearest spot.
    pub is_atm: bool,
}

/// The OI heatmap.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Heatmap {
    /// The strikes shown, by strike.
    pub entries: Vec<HeatmapEntry>,
    /// The strike with the most call OI in the whole chain.
    pub max_ce_oi_strike: Option<f64>,
    /// The strike with the most put OI in the whole chain.
    pub max_pe_oi_strike: Option<f64>,
    /// Total call OI.
    pub total_ce_oi: i64,
    /// Total put OI.
    pub total_pe_oi: i64,
    /// Total put over total call OI, to 4 places.
    pub overall_pcr: Option<f64>,
}

impl Heatmap {
    /// Whether every percentage lies in 0 to 100, which a
    /// negative OI breaks.
    #[must_use]
    pub fn percentages_in_range(&self) -> bool {
        self.entries
            .iter()
            .all(|e| (0.0..=100.0).contains(&e.ce_oi_pct) && (0.0..=100.0).contains(&e.pe_oi_pct))
    }
}

codes! {
    /// Which way a price or a total moved.
    Direction, "direction" {
        /// Up.
        Up => "up",
        /// Down.
        Down => "down",
        /// Neither.
        Flat => "flat",
    }
}

codes! {
    /// What a strike's OI change means given the underlying's move.
    OiSignal, "OI signal" {
        /// Price up, OI up.
        LongBuildup => "LONG_BUILDUP",
        /// Price up, OI down.
        ShortCovering => "SHORT_COVERING",
        /// Price down, OI up.
        ShortBuildup => "SHORT_BUILDUP",
        /// Price down, OI down.
        LongUnwinding => "LONG_UNWINDING",
        /// Price flat, OI up.
        OiAddition => "OI_ADDITION",
        /// Price flat, OI down.
        OiReduction => "OI_REDUCTION",
        /// Price up, OI unchanged.
        PriceUpFlatOi => "PRICE_UP_FLAT_OI",
        /// Price down, OI unchanged.
        PriceDownFlatOi => "PRICE_DOWN_FLAT_OI",
        /// Nothing to read, or an unrecognised price move.
        Neutral => "NEUTRAL",
    }
}

/// The signal for a price move (`None` when not recognised) and an OI change.
#[must_use]
pub fn classify(price: Option<Direction>, oi_change: i64) -> OiSignal {
    use Direction::{Down, Flat, Up};
    let oi = match oi_change.signum() {
        1 => Up,
        -1 => Down,
        _ => Flat,
    };
    match (price, oi) {
        (Some(Up), Up) => OiSignal::LongBuildup,
        (Some(Up), Down) => OiSignal::ShortCovering,
        (Some(Down), Up) => OiSignal::ShortBuildup,
        (Some(Down), Down) => OiSignal::LongUnwinding,
        (Some(Flat), Up) => OiSignal::OiAddition,
        (Some(Flat), Down) => OiSignal::OiReduction,
        (Some(Up), Flat) => OiSignal::PriceUpFlatOi,
        (Some(Down), Flat) => OiSignal::PriceDownFlatOi,
        (Some(Flat), Flat) | (None, _) => OiSignal::Neutral,
    }
}

/// Primary and secondary support and resistance from OI.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Levels {
    /// The strike with the most positive call OI.
    pub resistance_strike: Option<f64>,
    /// Its call OI.
    pub resistance_oi: Option<i64>,
    /// The strike with the most positive put OI.
    pub support_strike: Option<f64>,
    /// Its put OI.
    pub support_oi: Option<i64>,
    /// The strike with the second most call OI.
    pub secondary_resistance: Option<f64>,
    /// The strike with the second most put OI.
    pub secondary_support: Option<f64>,
}

codes! {
    /// Whether OI was added or taken off.
    OiDirection, "OI direction" {
        /// OI rose.
        Addition => "addition",
        /// OI fell.
        Reduction => "reduction",
    }
}

/// A call or put OI change well above the usual size.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct UnusualOi {
    /// Strike price.
    pub strike: f64,
    /// Call or put.
    pub option_type: OptionKind,
    /// OI now.
    pub oi: i64,
    /// Change in OI.
    pub oi_change: i64,
    /// Size of the change as a percentage of the mean size, to 2 places.
    pub change_pct: f64,
    /// Its z-score among all changes' sizes, to 4 places.
    pub z_score: f64,
    /// Added or taken off.
    pub direction: OiDirection,
}

/// Changes whose size has a z-score of at least `threshold` among the sizes
/// of all non-zero changes (sample standard deviation), largest first.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn unusual_oi(chain: &[OiRow], threshold: f64) -> Vec<UnusualOi> {
    let mut changes = Vec::new();
    for s in chain {
        for (kind, change, oi) in [
            (OptionKind::Call, s.ce_change, s.ce_oi),
            (OptionKind::Put, s.pe_change, s.pe_oi),
        ] {
            if let Some(change) = change.filter(|c| *c != 0) {
                changes.push((s.strike, kind, oi, change));
            }
        }
    }
    if changes.is_empty() {
        return Vec::new();
    }
    let sizes: Vec<f64> = changes.iter().map(|c| c.3.unsigned_abs() as f64).collect();
    let mean = mean(&sizes);
    let std = if sizes.len() > 1 {
        sample_std(&sizes)
    } else {
        0.0
    };
    let mut unusual = Vec::new();
    for (&(strike, kind, oi, change), &size) in changes.iter().zip(&sizes) {
        let z = if std == 0.0 { 0.0 } else { (size - mean) / std };
        if z < threshold {
            continue;
        }
        let pct = if mean > 0.0 { size / mean * 100.0 } else { 0.0 };
        unusual.push(UnusualOi {
            strike,
            option_type: kind,
            oi,
            oi_change: change,
            change_pct: round_to(pct, 2),
            z_score: round_to(z, 4),
            direction: if change > 0 {
                OiDirection::Addition
            } else {
                OiDirection::Reduction
            },
        });
    }
    unusual.sort_by(|a: &UnusualOi, b| b.z_score.abs().total_cmp(&a.z_score.abs()));
    unusual
}

/// One session's totals.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct TrendSession {
    /// 0 for the oldest session shown.
    pub session_idx: usize,
    /// Total call OI.
    pub total_ce_oi: i64,
    /// Total put OI.
    pub total_pe_oi: i64,
    /// Total put over total call OI, to 4 places.
    pub overall_pcr: Option<f64>,
}

/// The totals of the last sessions and which way each moved.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OiTrend {
    /// Oldest first.
    pub sessions: Vec<TrendSession>,
    /// The sign of the least-squares slope of total call OI.
    pub ce_trend: Direction,
    /// The sign of the slope of total put OI.
    pub pe_trend: Direction,
    /// The sign of the slope of the PCR, over sessions that have one.
    pub pcr_trend: Direction,
}

/// The sign of the least-squares slope of `points` (`x`, `y`); fewer than two
/// points are flat.
#[must_use]
#[allow(clippy::cast_precision_loss, clippy::cast_possible_wrap)]
pub fn slope_sign(points: &[(usize, f64)]) -> Direction {
    let Some(&(_, first)) = points.first() else {
        return Direction::Flat;
    };
    let count = points.len() as i64;
    let sum_x: i64 = points.iter().map(|p| p.0 as i64).sum();
    // The slope's sign is that of the sum of (x - mean x) * y. Measured from
    // the first value, a flat series sums to exactly zero.
    let slope: f64 = points
        .iter()
        .map(|&(x, y)| (count * x as i64 - sum_x) as f64 * (y - first))
        .sum();
    if slope > 0.0 {
        Direction::Up
    } else if slope < 0.0 {
        Direction::Down
    } else {
        Direction::Flat
    }
}

/// The totals of each session of `history` (oldest first) and their trends.
///
/// # Errors
///
/// [`ChainError::Overflow`] when a total does not fit 64 bits.
#[allow(clippy::cast_precision_loss)]
pub fn oi_trend(history: &[Vec<OiRow>]) -> Result<OiTrend, ChainError> {
    let sessions = history
        .iter()
        .enumerate()
        .map(|(idx, rows)| {
            let ce = total(rows.iter().map(|s| s.ce_oi))?;
            let pe = total(rows.iter().map(|s| s.pe_oi))?;
            Ok(TrendSession {
                session_idx: idx,
                total_ce_oi: ce,
                total_pe_oi: pe,
                overall_pcr: (ce > 0).then(|| round_to(ratio(pe, ce), 4)),
            })
        })
        .collect::<Result<Vec<_>, ChainError>>()?;
    let series = |f: fn(&TrendSession) -> Option<f64>| -> Vec<(usize, f64)> {
        sessions
            .iter()
            .filter_map(|s| f(s).map(|v| (s.session_idx, v)))
            .collect()
    };
    Ok(OiTrend {
        ce_trend: slope_sign(&series(|s| Some(s.total_ce_oi as f64))),
        pe_trend: slope_sign(&series(|s| Some(s.total_pe_oi as f64))),
        pcr_trend: slope_sign(&series(|s| s.overall_pcr)),
        sessions,
    })
}
