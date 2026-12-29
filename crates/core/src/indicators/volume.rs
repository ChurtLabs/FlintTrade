//! Volume: on-balance volume, accumulation/distribution, price-volume trend,
//! the money flow index, Chaikin money flow, and VWAP with its deviation
//! bands.

use super::numeric::{self, Window};
use super::{IndicatorResult, check_period, check_same, or_nan};

// ---------------------------------------------------------------------------
// OBV, A/D, PVT
// ---------------------------------------------------------------------------

/// On-balance volume, one bar at a time. It starts at zero; a higher close
/// adds the bar's volume, a lower close takes it away, an unchanged close
/// leaves it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Obv {
    prev_close: Option<f64>,
    value: f64,
}

impl Obv {
    /// A new running total at zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a bar and returns the running total.
    pub fn update(&mut self, close: f64, volume: f64) -> f64 {
        if let Some(prev) = self.prev_close {
            if close > prev {
                self.value += volume;
            } else if close < prev {
                self.value -= volume;
            }
        }
        self.prev_close = Some(close);
        self.value
    }
}

/// On-balance volume, starting at zero.
pub fn obv(close: &[f64], volume: &[f64]) -> IndicatorResult<Vec<f64>> {
    check_same(&[close, volume], 1)?;
    let mut state = Obv::new();
    Ok(close
        .iter()
        .zip(volume)
        .map(|(&c, &v)| state.update(c, v))
        .collect())
}

/// Close location value: where the close sits in the bar, -1 to 1 (0 on a
/// bar with no range).
fn clv(high: f64, low: f64, close: f64) -> f64 {
    let hl = high - low;
    if hl != 0.0 {
        (close - low - (high - close)) / hl
    } else {
        0.0
    }
}

/// Accumulation/distribution line. Like FlintTrade's indicator package it
/// starts at zero on the first bar and adds money flow from the second.
pub fn ad(high: &[f64], low: &[f64], close: &[f64], volume: &[f64]) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close, volume], 1)?;
    let mut out = vec![0.0; n];
    for i in 1..n {
        out[i] = out[i - 1] + clv(high[i], low[i], close[i]) * volume[i];
    }
    Ok(out)
}

/// Price-volume trend, starting at zero (a zero previous close adds nothing).
pub fn pvt(close: &[f64], volume: &[f64]) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[close, volume], 1)?;
    let mut out = vec![0.0; n];
    for i in 1..n {
        let prev = close[i - 1];
        let pct = if prev != 0.0 {
            (close[i] - prev) / prev
        } else {
            0.0
        };
        out[i] = out[i - 1] + pct * volume[i];
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// MFI and CMF
// ---------------------------------------------------------------------------

/// Money flow index, one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Mfi {
    prev_typical: Option<f64>,
    rising: Window,
    falling: Window,
}

impl Mfi {
    /// A new index over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            prev_typical: None,
            rising: Window::new(period),
            falling: Window::new(period),
        })
    }

    /// Adds a bar and returns the index, 0 to 100, once `period + 1` bars
    /// are in: 100 when there is no negative flow.
    pub fn update(&mut self, high: f64, low: f64, close: f64, volume: f64) -> Option<f64> {
        let tp = (high + low + close) / 3.0;
        let prev = self.prev_typical.replace(tp)?;
        let flow = tp * volume;
        self.rising.push(if tp > prev { flow } else { 0.0 });
        self.falling.push(if tp < prev { flow } else { 0.0 });
        if !self.rising.is_full() {
            return None;
        }
        let up = numeric::sum(&self.rising.ordered());
        let down = numeric::sum(&self.falling.ordered());
        Some(if down == 0.0 {
            100.0
        } else {
            100.0 - 100.0 / (1.0 + up / down)
        })
    }
}

/// Money flow index over `period` bars, 0 to 100 (100 when there is no
/// negative flow). Needs `period + 1` bars.
pub fn mfi(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    volume: &[f64],
    period: usize,
) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close, volume], period + 1)?;
    let mut state = Mfi::new(period)?;
    Ok((0..n)
        .map(|i| or_nan(state.update(high[i], low[i], close[i], volume[i])))
        .collect())
}

/// Chaikin money flow over `period` bars (0 when the window has no volume).
pub fn cmf(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    volume: &[f64],
    period: usize,
) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close, volume], period)?;
    check_period(period, 1)?;
    let mfv: Vec<f64> = (0..n)
        .map(|i| clv(high[i], low[i], close[i]) * volume[i])
        .collect();
    let mut out = vec![f64::NAN; n];
    for i in period - 1..n {
        let sum_vol = numeric::sum(&volume[i + 1 - period..=i]);
        out[i] = if sum_vol > 0.0 {
            numeric::sum(&mfv[i + 1 - period..=i]) / sum_vol
        } else {
            0.0
        };
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// VWAP
// ---------------------------------------------------------------------------

/// Volume-weighted average of the typical price `(high + low + close) / 3`,
/// one bar at a time, restarting at each anchor (a new session).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Vwap {
    cum_pv: f64,
    cum_vol: f64,
}

impl Vwap {
    /// A new VWAP with nothing traded.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a bar, restarting first when `anchor` is set. `None` until some
    /// volume has traded in the session.
    pub fn update(
        &mut self,
        high: f64,
        low: f64,
        close: f64,
        volume: f64,
        anchor: bool,
    ) -> Option<f64> {
        if anchor {
            *self = Self::default();
        }
        let tp = (high + low + close) / 3.0;
        self.cum_pv += tp * volume;
        self.cum_vol += volume;
        (self.cum_vol > 0.0).then_some(self.cum_pv / self.cum_vol)
    }
}

/// VWAP from the first bar with no session restarts (what the indicator
/// route draws today). NaN until some volume has traded.
pub fn vwap(high: &[f64], low: &[f64], close: &[f64], volume: &[f64]) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close, volume], 1)?;
    vwap_anchored(high, low, close, volume, &vec![false; n])
}

/// VWAP that restarts on every bar whose `anchors` entry is set.
pub fn vwap_anchored(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    volume: &[f64],
    anchors: &[bool],
) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close, volume], 1)?;
    if anchors.len() != n {
        return Err(super::IndicatorError::LengthMismatch);
    }
    let mut state = Vwap::new();
    Ok((0..n)
        .map(|i| super::or_nan(state.update(high[i], low[i], close[i], volume[i], anchors[i])))
        .collect())
}

/// Where VWAP restarts, given each bar's IST minute of the day
/// (`hours * 60 + minutes`): when the clock goes backwards (a new day) or the
/// bar opens at one of `reset_minutes` (FlintTrade uses 09:15, 555).
pub fn session_anchors(minutes_of_day: &[u16], reset_minutes: &[u16]) -> Vec<bool> {
    minutes_of_day
        .iter()
        .enumerate()
        .map(|(i, m)| (i > 0 && *m < minutes_of_day[i - 1]) || reset_minutes.contains(m))
        .collect()
}

/// One bar of VWAP with its volume-weighted deviation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VwapBandsBar {
    /// The session VWAP.
    pub vwap: f64,
    /// The running volume-weighted deviation; band `k` is `vwap ± k * sigma`.
    pub sigma: f64,
}

/// VWAP with deviation bands, one bar at a time, restarting at each anchor.
/// The deviation accumulates `(typical price - VWAP so far)^2 * volume`, as
/// the screener's VWAP-band view does today.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct VwapBands {
    cum_pv: f64,
    cum_vol: f64,
    cum_var: f64,
}

impl VwapBands {
    /// New bands with nothing traded.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a bar, restarting first when `anchor` is set. `None` until some
    /// volume has traded in the session.
    pub fn update(
        &mut self,
        high: f64,
        low: f64,
        close: f64,
        volume: f64,
        anchor: bool,
    ) -> Option<VwapBandsBar> {
        if anchor {
            *self = Self::default();
        }
        let tp = (high + low + close) / 3.0;
        self.cum_pv += tp * volume;
        self.cum_vol += volume;
        if self.cum_vol <= 0.0 {
            return None;
        }
        let vwap = self.cum_pv / self.cum_vol;
        let d = tp - vwap;
        self.cum_var += d * d * volume;
        Some(VwapBandsBar {
            vwap,
            sigma: (self.cum_var / self.cum_vol).sqrt(),
        })
    }
}

/// VWAP and its deviation for every bar: `(vwap, sigma)`, restarting on every
/// bar whose `anchors` entry is set.
pub fn vwap_bands(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    volume: &[f64],
    anchors: &[bool],
) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    let n = check_same(&[high, low, close, volume], 1)?;
    if anchors.len() != n {
        return Err(super::IndicatorError::LengthMismatch);
    }
    let mut state = VwapBands::new();
    let (mut vwap, mut sigma) = (vec![f64::NAN; n], vec![f64::NAN; n]);
    for i in 0..n {
        if let Some(bar) = state.update(high[i], low[i], close[i], volume[i], anchors[i]) {
            vwap[i] = bar.vwap;
            sigma[i] = bar.sigma;
        }
    }
    Ok((vwap, sigma))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn obv_ignores_unchanged_closes() {
        let out = obv(&[10.0, 11.0, 11.0, 10.0], &[5.0, 7.0, 9.0, 2.0]).unwrap();
        assert_eq!(out, vec![0.0, 7.0, 7.0, 5.0]);
    }

    #[test]
    fn vwap_restarts_at_anchors() {
        let h = [10.0, 10.0, 20.0];
        let out = vwap_anchored(&h, &h, &h, &[1.0, 1.0, 1.0], &[false, false, true]).unwrap();
        assert_eq!(out, vec![10.0, 10.0, 20.0]);
    }

    #[test]
    fn vwap_is_nan_before_any_volume() {
        let h = [10.0, 12.0];
        let out = vwap(&h, &h, &h, &[0.0, 2.0]).unwrap();
        assert!(out[0].is_nan());
        assert_eq!(out[1], 12.0);
    }

    #[test]
    fn anchors_on_open_and_new_day() {
        let minutes = [555, 560, 925, 555, 560];
        assert_eq!(
            session_anchors(&minutes, &[555]),
            vec![true, false, false, true, false]
        );
        assert_eq!(
            session_anchors(&[600, 605, 600], &[]),
            vec![false, false, true]
        );
    }
}
