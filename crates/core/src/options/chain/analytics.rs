//! Open-interest analytics on per-strike OI and its change (the screener's
//! `oi_analytics`): the heatmap, the build-up and unwinding signals, primary
//! and secondary levels, unusual OI by z-score and the trend over sessions.

use super::num::{
    first_max, first_min, fsum, head, int_ratio, np_mean, py_round, sample_std, sorted_by_key,
    sorted_by_key_desc, tail,
};
use super::{ChainError, total};
use crate::codes::codes;
use crate::options::OptionKind;

/// One strike's open interest, its change since the last session, volume and
/// prices, as the screener's `OISnapshot` holds them.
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
        (self.ce_oi > 0).then(|| int_ratio(self.pe_oi, self.ce_oi))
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
    /// Whether every percentage lies in 0 to 100, as the screener's model
    /// requires (a negative OI breaks it).
    #[must_use]
    pub fn percentages_in_range(&self) -> bool {
        self.entries
            .iter()
            .all(|e| (0.0..=100.0).contains(&e.ce_oi_pct) && (0.0..=100.0).contains(&e.pe_oi_pct))
    }
}

/// The heatmap of the `n_strikes` strikes nearest a positive `spot`, or with
/// the most total OI without one, shown by strike with OI scaled to the
/// most among them.
///
/// # Errors
///
/// [`ChainError::Overflow`] when a total does not fit 64 bits.
pub fn oi_heatmap(
    chain: &[OiRow],
    n_strikes: i64,
    spot: Option<f64>,
) -> Result<Heatmap, ChainError> {
    if chain.is_empty() {
        return Ok(Heatmap {
            entries: Vec::new(),
            max_ce_oi_strike: None,
            max_pe_oi_strike: None,
            total_ce_oi: 0,
            total_pe_oi: 0,
            overall_pcr: None,
        });
    }
    let spot = spot.filter(|s| *s > 0.0);
    let order = match spot {
        Some(spot) => {
            let distance: Vec<f64> = chain.iter().map(|s| (s.strike - spot).abs()).collect();
            sorted_by_key(&distance)
        }
        None => {
            let oi = chain
                .iter()
                .map(OiRow::total_oi)
                .collect::<Result<Vec<_>, _>>()?;
            sorted_by_key_desc(&oi)
        }
    };
    let picked: Vec<OiRow> = order[head(order.len(), n_strikes)]
        .iter()
        .map(|&i| chain[i])
        .collect();
    let strikes: Vec<f64> = picked.iter().map(|s| s.strike).collect();
    let selected: Vec<OiRow> = sorted_by_key(&strikes)
        .into_iter()
        .map(|i| picked[i])
        .collect();

    let scale = |oi: Vec<i64>| match first_max(oi.iter().copied()).map(|i| oi[i]) {
        None | Some(0) => 1,
        Some(most) => most,
    };
    let max_ce = scale(selected.iter().map(|s| s.ce_oi).collect());
    let max_pe = scale(selected.iter().map(|s| s.pe_oi).collect());
    let atm = spot.and_then(|spot| {
        first_min(selected.iter().map(|s| (s.strike - spot).abs())).map(|i| selected[i].strike)
    });
    let entries = selected
        .iter()
        .map(|s| HeatmapEntry {
            strike: s.strike,
            ce_oi: s.ce_oi,
            pe_oi: s.pe_oi,
            ce_oi_pct: py_round(int_ratio(s.ce_oi, max_ce) * 100.0, 2),
            pe_oi_pct: py_round(int_ratio(s.pe_oi, max_pe) * 100.0, 2),
            ce_change: s.ce_change,
            pe_change: s.pe_change,
            pcr: s.pcr().map(|p| py_round(p, 4)),
            is_atm: atm.is_some_and(|a| s.strike == a),
        })
        .collect();
    let total_ce = total(chain.iter().map(|s| s.ce_oi))?;
    let total_pe = total(chain.iter().map(|s| s.pe_oi))?;
    let most = |oi: fn(&OiRow) -> i64| first_max(chain.iter().map(oi)).map(|i| chain[i].strike);
    Ok(Heatmap {
        entries,
        max_ce_oi_strike: if total_ce > 0 {
            most(|s| s.ce_oi)
        } else {
            None
        },
        max_pe_oi_strike: if total_pe > 0 {
            most(|s| s.pe_oi)
        } else {
            None
        },
        total_ce_oi: total_ce,
        total_pe_oi: total_pe,
        overall_pcr: (total_ce > 0).then(|| py_round(int_ratio(total_pe, total_ce), 4)),
    })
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

/// One strike's call or put signal.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct SignalEntry {
    /// Strike price.
    pub strike: f64,
    /// Call or put.
    pub option_type: OptionKind,
    /// OI now.
    pub oi: i64,
    /// Change in OI.
    pub oi_change: i64,
    /// What it means.
    pub signal: OiSignal,
}

/// Signals for every known change, the strikes whose call side reads as
/// each build-up or unwinding, and a count per signal in first-seen order.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ChangeAnalysis {
    /// Calls then puts, strike by strike.
    pub signals: Vec<SignalEntry>,
    /// Strikes with a call long build-up, ascending.
    pub long_buildups: Vec<f64>,
    /// Strikes with call short covering.
    pub short_coverings: Vec<f64>,
    /// Strikes with a call short build-up.
    pub short_buildups: Vec<f64>,
    /// Strikes with call long unwinding.
    pub long_unwindings: Vec<f64>,
    /// How many of each signal, in the order first seen.
    pub summary: Vec<(OiSignal, usize)>,
}

/// Reads each known OI change against the underlying's move.
#[must_use]
pub fn oi_change_analysis(chain: &[OiRow], price: Option<Direction>) -> ChangeAnalysis {
    let mut signals = Vec::new();
    let mut summary: Vec<(OiSignal, usize)> = Vec::new();
    let mut lists: [Vec<f64>; 4] = Default::default();
    for s in chain {
        for (kind, change, oi) in [
            (OptionKind::Call, s.ce_change, s.ce_oi),
            (OptionKind::Put, s.pe_change, s.pe_oi),
        ] {
            let Some(change) = change else { continue };
            let signal = classify(price, change);
            signals.push(SignalEntry {
                strike: s.strike,
                option_type: kind,
                oi,
                oi_change: change,
                signal,
            });
            match summary.iter_mut().find(|(k, _)| *k == signal) {
                Some((_, count)) => *count += 1,
                None => summary.push((signal, 1)),
            }
            if kind == OptionKind::Call {
                let slot = match signal {
                    OiSignal::LongBuildup => Some(0),
                    OiSignal::ShortCovering => Some(1),
                    OiSignal::ShortBuildup => Some(2),
                    OiSignal::LongUnwinding => Some(3),
                    _ => None,
                };
                if let Some(slot) = slot {
                    lists[slot].push(s.strike);
                }
            }
        }
    }
    let ascending = |v: &Vec<f64>| sorted_by_key(v).into_iter().map(|i| v[i]).collect();
    ChangeAnalysis {
        signals,
        long_buildups: ascending(&lists[0]),
        short_coverings: ascending(&lists[1]),
        short_buildups: ascending(&lists[2]),
        long_unwindings: ascending(&lists[3]),
        summary,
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

/// Levels from the strikes with positive OI, most first (equals in chain
/// order).
#[must_use]
pub fn support_resistance_levels(chain: &[OiRow]) -> Levels {
    let ranked = |oi: fn(&OiRow) -> i64| -> Vec<OiRow> {
        let kept: Vec<OiRow> = chain.iter().copied().filter(|s| oi(s) > 0).collect();
        let keys: Vec<i64> = kept.iter().map(oi).collect();
        sorted_by_key_desc(&keys)
            .into_iter()
            .map(|i| kept[i])
            .collect()
    };
    let ce = ranked(|s| s.ce_oi);
    let pe = ranked(|s| s.pe_oi);
    Levels {
        resistance_strike: ce.first().map(|s| s.strike),
        resistance_oi: ce.first().map(|s| s.ce_oi),
        support_strike: pe.first().map(|s| s.strike),
        support_oi: pe.first().map(|s| s.pe_oi),
        secondary_resistance: ce.get(1).map(|s| s.strike),
        secondary_support: pe.get(1).map(|s| s.strike),
    }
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
    let mean = np_mean(&sizes);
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
            change_pct: py_round(pct, 2),
            z_score: py_round(z, 4),
            direction: if change > 0 {
                OiDirection::Addition
            } else {
                OiDirection::Reduction
            },
        });
    }
    let keys: Vec<f64> = unusual.iter().map(|u| u.z_score.abs()).collect();
    sorted_by_key_desc(&keys)
        .into_iter()
        .map(|i| unusual[i])
        .collect()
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

/// The exact sign of the least-squares slope of `points` (`x`, `y`); fewer
/// than two points are flat. Python fits with `np.polyfit`, whose rounding
/// can give a flat series a tiny slope; this sign is exact.
#[must_use]
#[allow(clippy::cast_precision_loss, clippy::cast_possible_wrap)]
pub fn slope_sign(points: &[(usize, f64)]) -> Direction {
    if points.len() < 2 {
        return Direction::Flat;
    }
    let k = points.len() as i128;
    let sum_x: i128 = points.iter().map(|p| p.0 as i128).sum();
    // k * sum((x - mean_x) * y) = sum((k x - sum_x) y); each product is
    // split exactly into a rounded part and its error, and `fsum` adds them
    // exactly, so the sign is exact.
    let mut terms = Vec::with_capacity(points.len() * 2);
    for &(x, y) in points {
        let c = (k * x as i128 - sum_x) as f64;
        let p = c * y;
        terms.push(p);
        terms.push(c.mul_add(y, -p));
    }
    match fsum(terms) {
        Ok(s) if s > 0.0 => Direction::Up,
        Ok(s) if s < 0.0 => Direction::Down,
        _ => Direction::Flat,
    }
}

/// Totals for the last `n_sessions` sessions of `history` (oldest first;
/// Python's `history[-n:]`, so `0` keeps them all) and their trends.
///
/// # Errors
///
/// [`ChainError::Overflow`] when a total does not fit 64 bits.
#[allow(clippy::cast_precision_loss)]
pub fn oi_trend(history: &[Vec<OiRow>], n_sessions: i64) -> Result<OiTrend, ChainError> {
    let recent = &history[tail(history.len(), n_sessions)];
    let sessions = recent
        .iter()
        .enumerate()
        .map(|(idx, rows)| {
            let ce = total(rows.iter().map(|s| s.ce_oi))?;
            let pe = total(rows.iter().map(|s| s.pe_oi))?;
            Ok(TrendSession {
                session_idx: idx,
                total_ce_oi: ce,
                total_pe_oi: pe,
                overall_pcr: (ce > 0).then(|| py_round(int_ratio(pe, ce), 4)),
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
