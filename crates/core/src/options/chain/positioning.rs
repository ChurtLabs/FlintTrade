//! Open-interest positioning on one chain or two snapshots of it: the
//! put-call ratio, OI change per strike, support and resistance from OI, OI
//! spurts, the strikes with the most OI and the OI profile.

use super::num::{StrikeMap, first_max, ratio};
use super::{ChainError, ChainRow, add, diff, total};
use crate::codes::codes;

codes! {
    /// What the put-call ratio of open interest suggests.
    PcrSentiment, "PCR sentiment" {
        /// PCR above 1.
        Bullish => "BULLISH",
        /// PCR below 0.7.
        Bearish => "BEARISH",
        /// PCR from 0.7 to 1.
        Neutral => "NEUTRAL",
        /// No call open interest to divide by.
        Unavailable => "UNAVAILABLE",
    }
}

/// The put-call ratios of a chain and the totals behind them.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Pcr {
    /// Put OI over call OI; `None` without call OI.
    pub pcr_oi: Option<f64>,
    /// Put volume over call volume; `None` without call volume.
    pub pcr_volume: Option<f64>,
    /// Total call OI.
    pub total_ce_oi: i64,
    /// Total put OI.
    pub total_pe_oi: i64,
    /// Total call volume.
    pub total_ce_volume: i64,
    /// Total put volume.
    pub total_pe_volume: i64,
    /// What the OI ratio suggests.
    pub sentiment: PcrSentiment,
}

/// The sentiment code for a put-call ratio of open interest.
#[must_use]
pub fn sentiment(pcr_oi: Option<f64>) -> PcrSentiment {
    match pcr_oi {
        None => PcrSentiment::Unavailable,
        Some(p) if p > 1.0 => PcrSentiment::Bullish,
        Some(p) if p < 0.7 => PcrSentiment::Bearish,
        Some(_) => PcrSentiment::Neutral,
    }
}

/// The put-call ratios of open interest and volume.
///
/// # Errors
///
/// [`ChainError::Overflow`] when a total does not fit 64 bits.
pub fn pcr(rows: &[ChainRow]) -> Result<Pcr, ChainError> {
    let ce_oi = total(rows.iter().map(|r| r.ce_oi))?;
    let pe_oi = total(rows.iter().map(|r| r.pe_oi))?;
    let ce_vol = total(rows.iter().map(|r| r.ce_volume))?;
    let pe_vol = total(rows.iter().map(|r| r.pe_volume))?;
    let pcr_oi = (ce_oi > 0).then(|| ratio(pe_oi, ce_oi));
    Ok(Pcr {
        pcr_oi,
        pcr_volume: (ce_vol > 0).then(|| ratio(pe_vol, ce_vol)),
        total_ce_oi: ce_oi,
        total_pe_oi: pe_oi,
        total_ce_volume: ce_vol,
        total_pe_volume: pe_vol,
        sentiment: sentiment(pcr_oi),
    })
}

/// One strike's open interest now and before.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct OiChange {
    /// Strike price.
    pub strike: f64,
    /// Call OI now.
    pub ce_oi: i64,
    /// Call OI before; `None` when the strike was not listed.
    pub ce_oi_prev: Option<i64>,
    /// Change in call OI.
    pub ce_oi_change: Option<i64>,
    /// Put OI now.
    pub pe_oi: i64,
    /// Put OI before.
    pub pe_oi_prev: Option<i64>,
    /// Change in put OI.
    pub pe_oi_change: Option<i64>,
}

/// The OI change at each strike of `current` against `previous`, matched by
/// strike (the last of equal strikes in `previous`).
///
/// # Errors
///
/// [`ChainError::Overflow`] when a change does not fit 64 bits.
pub fn oi_change(current: &[ChainRow], previous: &[ChainRow]) -> Result<Vec<OiChange>, ChainError> {
    let before = StrikeMap::new(previous.iter().map(|r| r.strike));
    current
        .iter()
        .map(|s| {
            let prev = before.get(s.strike).map(|i| &previous[i]);
            Ok(OiChange {
                strike: s.strike,
                ce_oi: s.ce_oi,
                ce_oi_prev: prev.map(|p| p.ce_oi),
                ce_oi_change: prev.map(|p| diff(s.ce_oi, p.ce_oi)).transpose()?,
                pe_oi: s.pe_oi,
                pe_oi_prev: prev.map(|p| p.pe_oi),
                pe_oi_change: prev.map(|p| diff(s.pe_oi, p.pe_oi)).transpose()?,
            })
        })
        .collect()
}

/// The first row with the most positive value of `oi`.
pub(crate) fn most_positive(rows: &[ChainRow], oi: impl Fn(&ChainRow) -> i64) -> Option<&ChainRow> {
    let candidates: Vec<&ChainRow> = rows.iter().filter(|r| oi(r) > 0).collect();
    first_max(candidates.iter().map(|r| oi(r))).map(|i| candidates[i])
}

/// One strike of the OI profile.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct ProfileRow {
    /// Strike price.
    pub strike: f64,
    /// Call OI.
    pub ce_oi: i64,
    /// Put OI.
    pub pe_oi: i64,
    /// Call OI less put OI.
    pub oi_butterfly: i64,
    /// Change in call OI; `None` without an earlier figure.
    pub ce_oi_change: Option<i64>,
    /// Change in put OI.
    pub pe_oi_change: Option<i64>,
    /// Net change (call plus put).
    pub oi_change: Option<i64>,
    /// Call volume.
    pub ce_volume: i64,
    /// Put volume.
    pub pe_volume: i64,
}

/// The OI profile: strikes in ascending order with their butterfly and
/// change, and the strikes with the most call and put OI.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct OiProfile {
    /// One row per strike, by strike (equal strikes in chain order).
    pub rows: Vec<ProfileRow>,
    /// Whether any strike had an earlier figure.
    pub oi_change_available: bool,
    /// The strike with the most positive call OI.
    pub max_ce_strike: Option<f64>,
    /// The strike with the most positive put OI.
    pub max_pe_strike: Option<f64>,
}

/// The OI profile of `current`, with changes against `previous` when given.
///
/// # Errors
///
/// [`ChainError::Overflow`] when a figure does not fit 64 bits.
pub fn oi_profile(
    current: &[ChainRow],
    previous: Option<&[ChainRow]>,
) -> Result<OiProfile, ChainError> {
    let previous = previous.unwrap_or(&[]);
    let before = StrikeMap::new(previous.iter().map(|r| r.strike));
    let mut sorted = current.to_vec();
    sorted.sort_by(|a, b| a.strike.total_cmp(&b.strike));
    let mut rows = Vec::with_capacity(sorted.len());
    let mut comparable = false;
    for s in &sorted {
        let prev = before.get(s.strike).map(|i| &previous[i]);
        comparable |= prev.is_some();
        let ce = prev.map(|p| diff(s.ce_oi, p.ce_oi)).transpose()?;
        let pe = prev.map(|p| diff(s.pe_oi, p.pe_oi)).transpose()?;
        let net = match (ce, pe) {
            (Some(c), Some(p)) => Some(add(c, p)?),
            _ => None,
        };
        rows.push(ProfileRow {
            strike: s.strike,
            ce_oi: s.ce_oi,
            pe_oi: s.pe_oi,
            oi_butterfly: diff(s.ce_oi, s.pe_oi)?,
            ce_oi_change: ce,
            pe_oi_change: pe,
            oi_change: net,
            ce_volume: s.ce_volume,
            pe_volume: s.pe_volume,
        });
    }
    Ok(OiProfile {
        rows,
        oi_change_available: comparable,
        max_ce_strike: most_positive(&sorted, |r| r.ce_oi).map(|r| r.strike),
        max_pe_strike: most_positive(&sorted, |r| r.pe_oi).map(|r| r.strike),
    })
}
