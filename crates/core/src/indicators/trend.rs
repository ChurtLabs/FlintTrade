//! Trend: Wilder's ADX and DMI, Supertrend, Parabolic SAR and the Ichimoku
//! lines.

use super::numeric::{self, py_max, py_min};
use super::volatility::Atr;
use super::{IndicatorResult, check_period, check_same, or_nan};

// ---------------------------------------------------------------------------
// ADX and DMI
// ---------------------------------------------------------------------------

/// One bar of the directional movement system.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DmiBar {
    /// +DI, 0 to 100.
    pub plus_di: f64,
    /// -DI, 0 to 100.
    pub minus_di: f64,
    /// ADX, once `2 * period` bars are in.
    pub adx: Option<f64>,
}

/// Wilder's directional movement system, one bar at a time. True range,
/// +DM and -DM are summed over bars 1 to `period`, then smoothed with
/// `sum - sum / period + current`; ADX is the mean of the first `period` DX
/// values, then Wilder-smoothed.
#[derive(Debug, Clone, PartialEq)]
pub struct Dmi {
    period: usize,
    prev: Option<(f64, f64, f64)>,
    seed: Vec<(f64, f64, f64)>,
    sums: Option<(f64, f64, f64)>,
    dx_seed: Vec<f64>,
    adx: Option<f64>,
}

fn dx(plus: f64, minus: f64, tr: f64) -> f64 {
    if tr == 0.0 {
        return 0.0;
    }
    let pdi = 100.0 * plus / tr;
    let mdi = 100.0 * minus / tr;
    let denom = pdi + mdi;
    if denom != 0.0 {
        100.0 * (pdi - mdi).abs() / denom
    } else {
        0.0
    }
}

fn di(dm: f64, tr: f64) -> f64 {
    if tr != 0.0 { 100.0 * dm / tr } else { 0.0 }
}

impl Dmi {
    /// A new system over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            period,
            prev: None,
            seed: Vec::with_capacity(period),
            sums: None,
            dx_seed: Vec::with_capacity(period),
            adx: None,
        })
    }

    /// Adds a bar and returns +DI and -DI once `period + 1` bars are in.
    pub fn update(&mut self, high: f64, low: f64, close: f64) -> Option<DmiBar> {
        let (ph, pl, pc) = self.prev.replace((high, low, close))?;
        let up = high - ph;
        let down = pl - low;
        let plus_dm = if up > down && up > 0.0 { up } else { 0.0 };
        let minus_dm = if down > up && down > 0.0 { down } else { 0.0 };
        let tr = py_max(py_max(high - low, (high - pc).abs()), (low - pc).abs());
        let p = self.period as f64;
        let (s_tr, s_plus, s_minus) = match self.sums {
            Some((t, sp, sm)) => (
                t - t / p + tr,
                sp - sp / p + plus_dm,
                sm - sm / p + minus_dm,
            ),
            None => {
                self.seed.push((tr, plus_dm, minus_dm));
                if self.seed.len() < self.period {
                    return None;
                }
                let column = |f: fn(&(f64, f64, f64)) -> f64| -> f64 {
                    numeric::sum(&self.seed.iter().map(f).collect::<Vec<_>>())
                };
                let sums = (column(|s| s.0), column(|s| s.1), column(|s| s.2));
                self.seed.clear();
                sums
            }
        };
        self.sums = Some((s_tr, s_plus, s_minus));
        let dx_now = dx(s_plus, s_minus, s_tr);
        self.adx = match self.adx {
            Some(prev) => Some((prev * (p - 1.0) + dx_now) / p),
            None => {
                self.dx_seed.push(dx_now);
                if self.dx_seed.len() == self.period {
                    let seed = numeric::mean(&self.dx_seed);
                    self.dx_seed.clear();
                    Some(seed)
                } else {
                    None
                }
            }
        };
        Some(DmiBar {
            plus_di: di(s_plus, s_tr),
            minus_di: di(s_minus, s_tr),
            adx: self.adx,
        })
    }
}

fn run_dmi(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    period: usize,
) -> IndicatorResult<Vec<Option<DmiBar>>> {
    let n = check_same(&[high, low, close], 2)?;
    let mut state = Dmi::new(period)?;
    Ok((0..n)
        .map(|i| state.update(high[i], low[i], close[i]))
        .collect())
}

/// Wilder's ADX. Needs two bars; the first `2 * period - 1` values are NaN.
pub fn adx(high: &[f64], low: &[f64], close: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    Ok(run_dmi(high, low, close, period)?
        .into_iter()
        .map(|bar| or_nan(bar.and_then(|b| b.adx)))
        .collect())
}

/// Wilder's directional indicators: `(+DI, -DI)`. Needs two bars; the first
/// `period` values are NaN.
pub fn dmi(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    period: usize,
) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    let bars = run_dmi(high, low, close, period)?;
    Ok((
        bars.iter().map(|b| or_nan(b.map(|b| b.plus_di))).collect(),
        bars.iter().map(|b| or_nan(b.map(|b| b.minus_di))).collect(),
    ))
}

// ---------------------------------------------------------------------------
// Supertrend
// ---------------------------------------------------------------------------

/// One bar of Supertrend.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SupertrendBar {
    /// The trailing band: the lower band in an uptrend, the upper band in a
    /// downtrend.
    pub value: f64,
    /// Whether the trend is up.
    pub uptrend: bool,
}

/// Which way a Supertrend points on its first bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SupertrendStart {
    /// Up when the close is above the lower band. FlintTrade's usual start.
    #[default]
    ByClose,
    /// Down whatever the close, as TradingView's `ta.supertrend` starts.
    Down,
}

/// Supertrend on Wilder's ATR, one bar at a time. [`SupertrendStart`] says
/// which way it points on the first bar after the ATR warms up.
#[derive(Debug, Clone, PartialEq)]
pub struct Supertrend {
    atr: Atr,
    multiplier: f64,
    start: SupertrendStart,
    prev_close: Option<f64>,
    bands: Option<(f64, f64, bool)>,
}

impl Supertrend {
    /// A new Supertrend with an ATR over `period` bars, `multiplier` ATRs
    /// wide, whose first direction follows the close.
    pub fn new(period: usize, multiplier: f64) -> IndicatorResult<Self> {
        Self::with_start(period, multiplier, SupertrendStart::ByClose)
    }

    /// A new Supertrend with the given start.
    pub fn with_start(
        period: usize,
        multiplier: f64,
        start: SupertrendStart,
    ) -> IndicatorResult<Self> {
        Ok(Self {
            atr: Atr::new(period)?,
            multiplier,
            start,
            prev_close: None,
            bands: None,
        })
    }

    /// Adds a bar and returns the trailing band once the ATR is seeded.
    pub fn update(&mut self, high: f64, low: f64, close: f64) -> Option<SupertrendBar> {
        let prev_close = self.prev_close.replace(close);
        let atr = self.atr.update(high, low, close)?;
        let hl2 = (high + low) / 2.0;
        let basic_upper = hl2 + self.multiplier * atr;
        let basic_lower = hl2 - self.multiplier * atr;
        let (upper, lower, uptrend) = match (self.bands, prev_close) {
            (Some((prev_upper, prev_lower, was_up)), Some(pc)) => {
                let lower = if basic_lower > prev_lower || pc < prev_lower {
                    basic_lower
                } else {
                    prev_lower
                };
                let upper = if basic_upper < prev_upper || pc > prev_upper {
                    basic_upper
                } else {
                    prev_upper
                };
                // As the Python: an uptrend holds unless the close falls
                // below the lower band.
                let uptrend = if was_up {
                    close.partial_cmp(&lower) != Some(std::cmp::Ordering::Less)
                } else {
                    close > upper
                };
                (upper, lower, uptrend)
            }
            _ => {
                let uptrend = match self.start {
                    SupertrendStart::ByClose => close > basic_lower,
                    SupertrendStart::Down => false,
                };
                (basic_upper, basic_lower, uptrend)
            }
        };
        self.bands = Some((upper, lower, uptrend));
        Some(SupertrendBar {
            value: if uptrend { lower } else { upper },
            uptrend,
        })
    }
}

/// Supertrend: `(values, uptrend)`. Needs two bars; values are NaN and the
/// trend reads up until the ATR over `period` bars is seeded.
pub fn supertrend(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    period: usize,
    multiplier: f64,
) -> IndicatorResult<(Vec<f64>, Vec<bool>)> {
    let n = check_same(&[high, low, close], 2)?;
    let mut state = Supertrend::new(period, multiplier)?;
    let mut values = vec![f64::NAN; n];
    let mut uptrend = vec![true; n];
    for i in 0..n {
        if let Some(bar) = state.update(high[i], low[i], close[i]) {
            values[i] = bar.value;
            uptrend[i] = bar.uptrend;
        }
    }
    Ok((values, uptrend))
}

// ---------------------------------------------------------------------------
// Parabolic SAR
// ---------------------------------------------------------------------------

/// One bar of Parabolic SAR.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SarBar {
    /// The stop-and-reverse level.
    pub sar: f64,
    /// Whether the trend is up.
    pub uptrend: bool,
}

/// Wilder's Parabolic SAR, one bar at a time. It starts in an uptrend with
/// the first bar's low as the SAR and its high as the extreme point.
#[derive(Debug, Clone, PartialEq)]
pub struct ParabolicSar {
    af_step: f64,
    af_max: f64,
    started: bool,
    up: bool,
    af: f64,
    ep: f64,
    sar: f64,
    prev: [Option<(f64, f64)>; 2],
}

impl ParabolicSar {
    /// A new SAR whose acceleration rises by `af_step` to at most `af_max`.
    pub fn new(af_step: f64, af_max: f64) -> Self {
        Self {
            af_step,
            af_max,
            started: false,
            up: true,
            af: af_step,
            ep: 0.0,
            sar: 0.0,
            prev: [None, None],
        }
    }

    /// Adds a bar and returns the SAR from the second bar on.
    pub fn update(&mut self, high: f64, low: f64) -> Option<SarBar> {
        let [last, before] = self.prev;
        self.prev = [Some((high, low)), last];
        if !self.started {
            self.started = true;
            self.ep = high;
            self.sar = low;
            return None;
        }
        let (h1, l1) = last.expect("a previous bar");
        let mut sar = self.sar + self.af * (self.ep - self.sar);
        if self.up {
            sar = py_min(sar, l1);
            if let Some((_, l2)) = before {
                sar = py_min(sar, l2);
            }
        } else {
            sar = py_max(sar, h1);
            if let Some((h2, _)) = before {
                sar = py_max(sar, h2);
            }
        }
        if self.up && low < sar {
            self.up = false;
            sar = self.ep;
            self.ep = low;
            self.af = self.af_step;
        } else if !self.up && high > sar {
            self.up = true;
            sar = self.ep;
            self.ep = high;
            self.af = self.af_step;
        } else if self.up && high > self.ep {
            self.ep = high;
            self.af = py_min(self.af + self.af_step, self.af_max);
        } else if !self.up && low < self.ep {
            self.ep = low;
            self.af = py_min(self.af + self.af_step, self.af_max);
        }
        self.sar = sar;
        Some(SarBar {
            sar,
            uptrend: self.up,
        })
    }
}

/// Parabolic SAR: `(sar, uptrend)`. Needs two bars; the first SAR is NaN.
pub fn parabolic_sar(
    high: &[f64],
    low: &[f64],
    af_step: f64,
    af_max: f64,
) -> IndicatorResult<(Vec<f64>, Vec<bool>)> {
    let n = check_same(&[high, low], 2)?;
    let mut state = ParabolicSar::new(af_step, af_max);
    let mut sar = vec![f64::NAN; n];
    let mut uptrend = vec![true; n];
    for i in 0..n {
        if let Some(bar) = state.update(high[i], low[i]) {
            sar[i] = bar.sar;
            uptrend[i] = bar.uptrend;
        }
    }
    Ok((sar, uptrend))
}

// ---------------------------------------------------------------------------
// Ichimoku
// ---------------------------------------------------------------------------

/// The Ichimoku lines, each one value per bar.
#[derive(Debug, Clone, PartialEq)]
pub struct IchimokuLines {
    /// Tenkan-sen: the midpoint of the `conversion` range.
    pub tenkan: Vec<f64>,
    /// Kijun-sen: the midpoint of the `base` range.
    pub kijun: Vec<f64>,
    /// Senkou span A: the mean of tenkan and kijun, at the bar it is computed
    /// on (not shifted forward).
    pub senkou_a: Vec<f64>,
    /// Senkou span B: the midpoint of the `span_b` range, not shifted forward.
    pub senkou_b: Vec<f64>,
    /// Chikou span: the close `displacement` bars later.
    pub chikou: Vec<f64>,
}

/// The Ichimoku lines. Like FlintTrade's indicator package, the leading spans
/// stay at the bar they are computed on; a chart shifts them forward by
/// `displacement`.
pub fn ichimoku(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    conversion: usize,
    base: usize,
    span_b: usize,
    displacement: usize,
) -> IndicatorResult<IchimokuLines> {
    let n = check_same(&[high, low, close], 1)?;
    for period in [conversion, base, span_b] {
        check_period(period, 1)?;
    }
    let mid = |period: usize| -> Vec<f64> {
        let mut out = vec![f64::NAN; n];
        for i in period.saturating_sub(1)..n {
            if i + 1 >= period {
                out[i] = (numeric::max(&high[i + 1 - period..=i])
                    + numeric::min(&low[i + 1 - period..=i]))
                    / 2.0;
            }
        }
        out
    };
    let tenkan = mid(conversion);
    let kijun = mid(base);
    let senkou_a = tenkan
        .iter()
        .zip(&kijun)
        .map(|(t, k)| {
            if t.is_nan() || k.is_nan() {
                f64::NAN
            } else {
                (t + k) / 2.0
            }
        })
        .collect();
    let senkou_b = mid(span_b);
    let mut chikou = vec![f64::NAN; n];
    if displacement < n {
        chikou[..n - displacement].copy_from_slice(&close[displacement..]);
    }
    Ok(IchimokuLines {
        tenkan,
        kijun,
        senkou_a,
        senkou_b,
        chikou,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adx_waits_for_two_periods() {
        let high: Vec<f64> = (0..10).map(|i| 10.0 + f64::from(i)).collect();
        let low: Vec<f64> = high.iter().map(|h| h - 1.0).collect();
        let close: Vec<f64> = high.iter().map(|h| h - 0.5).collect();
        let out = adx(&high, &low, &close, 3).unwrap();
        assert!(out[4].is_nan());
        assert_eq!(out[5], 100.0);
        let (plus, minus) = dmi(&high, &low, &close, 3).unwrap();
        assert!(plus[2].is_nan());
        assert!(plus[3] > 0.0);
        assert_eq!(minus[3], 0.0);
    }

    #[test]
    fn supertrend_needs_two_bars() {
        assert!(supertrend(&[1.0], &[1.0], &[1.0], 1, 3.0).is_err());
    }

    /// Worked by hand: period 1 and multiplier 1, so the ATR is each bar's
    /// true range. Bars (high, low, close): (12, 10, 11), (13, 11, 12),
    /// (17, 13, 16). Bands: 9 to 13, then 10 to 13 (the upper one may only
    /// fall), then the close of 16 passes 13 and turns the trend up.
    #[test]
    fn supertrend_can_start_down() {
        let mut state = Supertrend::with_start(1, 1.0, SupertrendStart::Down).unwrap();
        let bars = [(12.0, 10.0, 11.0), (13.0, 11.0, 12.0), (17.0, 13.0, 16.0)];
        let got: Vec<_> = bars
            .iter()
            .map(|&(h, l, c)| state.update(h, l, c).map(|b| (b.value, b.uptrend)).unwrap())
            .collect();
        assert_eq!(got, [(13.0, false), (13.0, false), (10.0, true)]);
        let mut usual = Supertrend::new(1, 1.0).unwrap();
        assert!(usual.update(12.0, 10.0, 11.0).unwrap().uptrend);
    }

    #[test]
    fn sar_starts_on_the_second_bar() {
        let (sar, up) = parabolic_sar(&[10.0, 11.0, 12.0], &[9.0, 10.0, 11.0], 0.02, 0.2).unwrap();
        assert!(sar[0].is_nan());
        // 9.02 moved up past the first bar's low is held at that low.
        assert_eq!(sar[1], 9.0);
        assert!(up[2]);
    }
}
