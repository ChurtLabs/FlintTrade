//! Moving averages: SMA, EMA, Wilder's RMA, WMA, DEMA, TEMA, T3, TRIMA, Hull,
//! ALMA, KAMA, McGinley Dynamic, VWMA and moving-average envelopes.

use super::numeric::{self, Window, over_valid};
use super::{
    IndicatorError, IndicatorResult, check_len, check_period, check_positive, check_same, or_nan,
};

/// Runs a one-input state type over a series.
fn run<S>(values: &[f64], mut state: S, step: impl Fn(&mut S, f64) -> Option<f64>) -> Vec<f64> {
    values
        .iter()
        .map(|&v| or_nan(step(&mut state, v)))
        .collect()
}

// ---------------------------------------------------------------------------
// SMA
// ---------------------------------------------------------------------------

/// Simple moving average, one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Sma {
    window: Window,
}

impl Sma {
    /// A new average over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            window: Window::new(period),
        })
    }

    /// Adds a bar; the mean of the last `period` values once there are that
    /// many.
    pub fn update(&mut self, value: f64) -> Option<f64> {
        self.window.push(value);
        self.window
            .is_full()
            .then(|| numeric::mean(&self.window.ordered()))
    }

    /// Forgets every bar.
    pub fn reset(&mut self) {
        self.window.clear();
    }
}

/// Simple moving average. The first `period - 1` values are NaN.
pub fn sma(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), 1)?;
    Ok(run(values, Sma::new(period)?, Sma::update))
}

// ---------------------------------------------------------------------------
// EMA
// ---------------------------------------------------------------------------

/// How an EMA starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmaSeed {
    /// The mean of the first `period` values (NaNs left out), so the first
    /// `period - 1` results are NaN. The conventional seed, and FlintTrade's
    /// indicator package's.
    Sma,
    /// The first value, so every bar has a result (pandas `ewm(adjust=False)`).
    /// Several of today's strategy helpers start this way; kept so they can
    /// move without changing their numbers.
    FirstValue,
}

/// Exponential moving average with `k = 2 / (period + 1)`, one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Ema {
    period: usize,
    seed: EmaSeed,
    k: f64,
    seed_values: Vec<f64>,
    value: Option<f64>,
}

impl Ema {
    /// A new EMA seeded with the mean of its first `period` values.
    pub fn new(period: usize) -> IndicatorResult<Self> {
        Self::with_seed(period, EmaSeed::Sma)
    }

    /// A new EMA with the given seed.
    pub fn with_seed(period: usize, seed: EmaSeed) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            period,
            seed,
            k: 2.0 / (period as f64 + 1.0),
            seed_values: Vec::with_capacity(period),
            value: None,
        })
    }

    /// Adds a bar and returns the average, once seeded.
    pub fn update(&mut self, value: f64) -> Option<f64> {
        let k = self.k;
        self.value = match (self.value, self.seed) {
            (Some(prev), _) => Some(value * k + prev * (1.0 - k)),
            (None, EmaSeed::FirstValue) => Some(value * k + value * (1.0 - k)),
            (None, EmaSeed::Sma) => {
                self.seed_values.push(value);
                if self.seed_values.len() == self.period {
                    let seed = numeric::nan_mean(&self.seed_values);
                    self.seed_values.clear();
                    Some(seed)
                } else {
                    None
                }
            }
        };
        self.value
    }

    /// The current average, if seeded.
    pub fn value(&self) -> Option<f64> {
        self.value
    }

    /// Forgets every bar.
    pub fn reset(&mut self) {
        self.seed_values.clear();
        self.value = None;
    }
}

/// Exponential moving average seeded with the mean of the first `period`
/// values. The first `period - 1` values are NaN.
pub fn ema(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    ema_seeded(values, period, EmaSeed::Sma)
}

/// Exponential moving average with the given seed.
pub fn ema_seeded(values: &[f64], period: usize, seed: EmaSeed) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), 1)?;
    Ok(run(values, Ema::with_seed(period, seed)?, Ema::update))
}

/// EMA over the values that are not NaN, put back at their places; all NaN
/// when fewer than `period` values are valid.
fn ema_of_valid(values: &[f64], period: usize) -> Vec<f64> {
    over_valid(values, |valid| {
        if valid.len() < period {
            vec![f64::NAN; valid.len()]
        } else {
            run(
                valid,
                Ema::new(period).expect("period checked"),
                Ema::update,
            )
        }
    })
}

// ---------------------------------------------------------------------------
// RMA (Wilder)
// ---------------------------------------------------------------------------

/// Wilder's running moving average (`alpha = 1 / period`), seeded with the
/// mean of the first `period` values, one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Rma {
    period: usize,
    seed_values: Vec<f64>,
    value: Option<f64>,
}

impl Rma {
    /// A new average over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            period,
            seed_values: Vec::with_capacity(period),
            value: None,
        })
    }

    /// Adds a bar and returns the average, once seeded.
    pub fn update(&mut self, value: f64) -> Option<f64> {
        let alpha = 1.0 / self.period as f64;
        self.value = match self.value {
            Some(prev) => Some(alpha * value + (1.0 - alpha) * prev),
            None => {
                self.seed_values.push(value);
                if self.seed_values.len() == self.period {
                    let seed = numeric::mean(&self.seed_values);
                    self.seed_values.clear();
                    Some(seed)
                } else {
                    None
                }
            }
        };
        self.value
    }
}

/// Wilder's running moving average. The first `period - 1` values are NaN.
pub fn rma(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), 1)?;
    Ok(run(values, Rma::new(period)?, Rma::update))
}

// ---------------------------------------------------------------------------
// WMA
// ---------------------------------------------------------------------------

/// Linearly weighted moving average (weights 1 to `period`, newest heaviest),
/// one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Wma {
    window: Window,
    period: usize,
}

impl Wma {
    /// A new average over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            window: Window::new(period),
            period,
        })
    }

    /// Adds a bar and returns the average once `period` bars are in.
    pub fn update(&mut self, value: f64) -> Option<f64> {
        self.window.push(value);
        if !self.window.is_full() {
            return None;
        }
        let denom = (self.period * (self.period + 1)) as f64 / 2.0;
        let mut total = 0.0;
        for (i, v) in self.window.ordered().into_iter().enumerate() {
            total += v * (i + 1) as f64;
        }
        Some(total / denom)
    }
}

/// Linearly weighted moving average. The first `period - 1` values are NaN.
pub fn wma(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), 1)?;
    Ok(run(values, Wma::new(period)?, Wma::update))
}

// ---------------------------------------------------------------------------
// Multi-pass EMAs
// ---------------------------------------------------------------------------

/// Double EMA: `2 * EMA - EMA(EMA)`. The first `2 * (period - 1)` values are
/// NaN.
pub fn dema(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    let e1 = ema(values, period)?;
    let e2 = ema_of_valid(&e1, period);
    Ok(e1
        .iter()
        .zip(&e2)
        .map(|(a, b)| {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else {
                2.0 * a - b
            }
        })
        .collect())
}

/// Triple EMA: `3 * e1 - 3 * e2 + e3`. The first `3 * (period - 1)` values
/// are NaN.
pub fn tema(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    let e1 = ema(values, period)?;
    let e2 = ema_of_valid(&e1, period);
    let e3 = ema_of_valid(&e2, period);
    Ok((0..values.len())
        .map(|i| {
            if e1[i].is_nan() || e2[i].is_nan() || e3[i].is_nan() {
                f64::NAN
            } else {
                3.0 * e1[i] - 3.0 * e2[i] + e3[i]
            }
        })
        .collect())
}

/// Tillson's T3: six EMA passes combined with the volume factor `vfactor`
/// (in `(0, 1]`, usually 0.7).
pub fn t3(values: &[f64], period: usize, vfactor: f64) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), period)?;
    check_period(period, 1)?;
    if !(vfactor > 0.0 && vfactor <= 1.0) {
        return Err(IndicatorError::BadParameter);
    }
    let v2 = vfactor * vfactor;
    let v3 = v2 * vfactor;
    let c1 = -v3;
    let c2 = 3.0 * v2 + 3.0 * v3;
    let c3 = -6.0 * v2 - 3.0 * vfactor - 3.0 * v3;
    let c4 = 1.0 + 3.0 * vfactor + v3 + 3.0 * v2;

    // A pass with too few valid values leaves the series as it was, as the
    // Python does.
    let pass = |series: &Vec<f64>| -> Vec<f64> {
        if series.iter().filter(|v| !v.is_nan()).count() < period {
            series.clone()
        } else {
            ema_of_valid(series, period)
        }
    };
    let e1 = ema(values, period)?;
    let e2 = pass(&e1);
    let e3 = pass(&e2);
    let e4 = pass(&e3);
    let e5 = pass(&e4);
    let e6 = pass(&e5);
    Ok((0..values.len())
        .map(|i| {
            if [e3[i], e4[i], e5[i], e6[i]].iter().any(|v| v.is_nan()) {
                f64::NAN
            } else {
                c1 * e6[i] + c2 * e5[i] + c3 * e4[i] + c4 * e3[i]
            }
        })
        .collect())
}

/// Triangular moving average: an SMA of an SMA, each over
/// `ceil(period / 2)` bars. `period` is at least 2.
pub fn trima(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), period)?;
    check_period(period, 2)?;
    let half = period.div_ceil(2);
    let first = sma(values, half)?;
    Ok(over_valid(&first, |valid| {
        if valid.len() < half {
            vec![f64::NAN; valid.len()]
        } else {
            run(valid, Sma::new(half).expect("period checked"), Sma::update)
        }
    }))
}

// ---------------------------------------------------------------------------
// Hull, ALMA, KAMA, McGinley
// ---------------------------------------------------------------------------

/// Hull moving average, one bar at a time:
/// `WMA(2 * WMA(period / 2) - WMA(period), floor(sqrt(period)))`.
#[derive(Debug, Clone, PartialEq)]
pub struct Hull {
    half: Wma,
    full: Wma,
    smooth: Wma,
}

impl Hull {
    /// A new average over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            half: Wma::new((period / 2).max(1))?,
            full: Wma::new(period)?,
            smooth: Wma::new(((period as f64).sqrt() as usize).max(1))?,
        })
    }

    /// Adds a bar and returns the average once
    /// `period + floor(sqrt(period)) - 1` bars are in.
    pub fn update(&mut self, value: f64) -> Option<f64> {
        let half = self.half.update(value);
        let full = self.full.update(value);
        self.smooth.update(2.0 * half? - full?)
    }
}

/// Hull moving average. The first `period + floor(sqrt(period)) - 2` values
/// are NaN.
pub fn hull(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), 1)?;
    Ok(run(values, Hull::new(period)?, Hull::update))
}

/// Arnaud Legoux moving average: Gaussian weights centred at
/// `floor(offset * (period - 1))` with width `period / sigma`.
pub fn alma(values: &[f64], period: usize, offset: f64, sigma: f64) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), period)?;
    check_period(period, 1)?;
    if sigma <= 0.0 || sigma.is_nan() {
        return Err(IndicatorError::BadParameter);
    }
    let n = values.len();
    let mut out = vec![f64::NAN; n];
    let m = (offset * (period - 1) as f64).floor();
    let s = period as f64 / sigma;
    let weights: Vec<f64> = (0..period)
        .map(|j| {
            let d = j as f64 - m;
            (-(d * d) / (2.0 * s * s)).exp()
        })
        .collect();
    let w_sum = numeric::sum(&weights);
    if w_sum == 0.0 {
        return Ok(out);
    }
    for i in period - 1..n {
        let window = &values[i + 1 - period..=i];
        let mut dot = 0.0;
        for (v, w) in window.iter().zip(&weights) {
            dot += v * w;
        }
        out[i] = dot / w_sum;
    }
    Ok(out)
}

/// Kaufman's adaptive moving average. Seeded with the close at bar `period`;
/// the first `period` values are NaN. `fast_period` must be below
/// `slow_period`.
pub fn kama(
    values: &[f64],
    period: usize,
    fast_period: usize,
    slow_period: usize,
) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), period + 1)?;
    check_period(period, 1)?;
    if fast_period >= slow_period {
        return Err(IndicatorError::BadParameter);
    }
    let n = values.len();
    let mut out = vec![f64::NAN; n];
    let fast_sc = 2.0 / (fast_period as f64 + 1.0);
    let slow_sc = 2.0 / (slow_period as f64 + 1.0);
    let sc_range = fast_sc - slow_sc;
    out[period] = values[period];
    let abs_diff: Vec<f64> = values.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    for i in period + 1..n {
        let direction = (values[i] - values[i - period]).abs();
        let noise = numeric::sum(&abs_diff[i - period..i]);
        let er = if noise != 0.0 { direction / noise } else { 0.0 };
        let sc = (er * sc_range + slow_sc).powi(2);
        out[i] = out[i - 1] + sc * (values[i] - out[i - 1]);
    }
    Ok(out)
}

/// McGinley Dynamic, seeded with the SMA of the first `period` bars. Every
/// value must be above zero.
pub fn mcginley_dynamic(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), period)?;
    check_period(period, 1)?;
    check_positive(values)?;
    let n = values.len();
    let mut out = vec![f64::NAN; n];
    out[period - 1] = numeric::mean(&values[..period]);
    for i in period..n {
        let prev = out[i - 1];
        let ratio = values[i] / prev;
        let denom = period as f64 * ratio.powf(4.0);
        out[i] = if denom != 0.0 {
            prev + (values[i] - prev) / denom
        } else {
            prev
        };
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// VWMA and envelopes
// ---------------------------------------------------------------------------

/// Volume-weighted moving average, one bar at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct Vwma {
    products: Window,
    volumes: Window,
}

impl Vwma {
    /// A new average over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            products: Window::new(period),
            volumes: Window::new(period),
        })
    }

    /// Adds a bar and returns the average once `period` bars are in, or
    /// `None` while their volume adds up to zero.
    pub fn update(&mut self, close: f64, volume: f64) -> Option<f64> {
        self.products.push(close * volume);
        self.volumes.push(volume);
        if !self.volumes.is_full() {
            return None;
        }
        let total = numeric::sum(&self.volumes.ordered());
        (total > 0.0).then(|| numeric::sum(&self.products.ordered()) / total)
    }
}

/// Volume-weighted moving average. NaN where the window's volume is zero.
pub fn vwma(close: &[f64], volume: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_same(&[close, volume], period)?;
    let mut state = Vwma::new(period)?;
    Ok(close
        .iter()
        .zip(volume)
        .map(|(&c, &v)| or_nan(state.update(c, v)))
        .collect())
}

/// Which average sits in the middle of the envelopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeAverage {
    /// Simple moving average (the default).
    Sma,
    /// Exponential moving average.
    Ema,
}

impl EnvelopeAverage {
    /// The stable code: `sma` or `ema`.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Sma => "sma",
            Self::Ema => "ema",
        }
    }

    /// Reads a code, in any letter case.
    pub fn from_code(code: &str) -> IndicatorResult<Self> {
        match code.to_ascii_lowercase().as_str() {
            "sma" => Ok(Self::Sma),
            "ema" => Ok(Self::Ema),
            _ => Err(IndicatorError::BadParameter),
        }
    }
}

/// Bands `pct` percent above and below a moving average: `(upper, middle,
/// lower)`.
pub fn moving_average_envelopes(
    values: &[f64],
    period: usize,
    pct: f64,
    average: EnvelopeAverage,
) -> IndicatorResult<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    check_len(values.len(), period)?;
    if pct <= 0.0 || pct.is_nan() {
        return Err(IndicatorError::BadParameter);
    }
    let middle = match average {
        EnvelopeAverage::Sma => sma(values, period)?,
        EnvelopeAverage::Ema => ema(values, period)?,
    };
    let factor = pct / 100.0;
    let upper = middle.iter().map(|m| m * (1.0 + factor)).collect();
    let lower = middle.iter().map(|m| m * (1.0 - factor)).collect();
    Ok((upper, middle, lower))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sma_warms_up_with_nan() {
        let out = sma(&[1.0, 2.0, 3.0, 4.0], 3).unwrap();
        assert!(out[0].is_nan() && out[1].is_nan());
        assert_eq!(&out[2..], &[2.0, 3.0]);
    }

    #[test]
    fn ema_is_seeded_with_the_mean() {
        let out = ema(&[2.0, 4.0, 6.0, 8.0], 3).unwrap();
        assert!(out[1].is_nan());
        assert_eq!(out[2], 4.0);
        assert_eq!(out[3], 8.0 * 0.5 + 4.0 * 0.5);
    }

    #[test]
    fn first_value_seed_has_no_warm_up() {
        let out = ema_seeded(&[2.0, 4.0], 3, EmaSeed::FirstValue).unwrap();
        assert_eq!(out[0], 2.0);
        assert_eq!(out[1], 3.0);
    }

    #[test]
    fn periods_below_one_are_refused() {
        assert_eq!(sma(&[1.0], 0), Err(IndicatorError::BadPeriod));
        assert_eq!(ema(&[1.0], 0), Err(IndicatorError::BadPeriod));
        assert_eq!(trima(&[1.0, 2.0], 1), Err(IndicatorError::BadPeriod));
    }

    #[test]
    fn empty_series_are_refused() {
        assert_eq!(
            sma(&[], 3),
            Err(IndicatorError::TooShort { needed: 1, got: 0 })
        );
    }

    #[test]
    fn vwma_is_nan_on_zero_volume() {
        let out = vwma(&[1.0, 2.0, 3.0], &[0.0, 0.0, 1.0], 2).unwrap();
        assert!(out[1].is_nan());
        assert_eq!(out[2], 3.0);
    }
}
