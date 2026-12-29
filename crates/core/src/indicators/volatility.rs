//! Volatility: true range, ATR, Bollinger Bands, Keltner, Donchian and STARC
//! channels, the chandelier exit and historical volatility.

use super::average::{ema, sma};
use super::numeric::{self, Window};
use super::{IndicatorResult, check_len, check_period, check_positive, check_same, or_nan};

/// NumPy's `np.maximum`: NaN when either side is NaN.
fn np_maximum(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if b > a {
        b
    } else {
        a
    }
}

/// True range of a bar: `high - low` for the first bar, then the largest of
/// `high - low`, `|high - previous close|` and `|low - previous close|`.
fn bar_true_range(high: f64, low: f64, prev_close: Option<f64>) -> f64 {
    match prev_close {
        None => high - low,
        Some(pc) => np_maximum(high - low, np_maximum((high - pc).abs(), (low - pc).abs())),
    }
}

/// True range of every bar.
pub fn true_range(high: &[f64], low: &[f64], close: &[f64]) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close], 1)?;
    Ok((0..n)
        .map(|i| bar_true_range(high[i], low[i], (i > 0).then(|| close[i - 1])))
        .collect())
}

// ---------------------------------------------------------------------------
// ATR
// ---------------------------------------------------------------------------

/// Average true range with Wilder's smoothing, seeded with the mean of the
/// first `period` true ranges (the first bar's is `high - low`), one bar at a
/// time.
#[derive(Debug, Clone, PartialEq)]
pub struct Atr {
    period: usize,
    seed: Vec<f64>,
    prev_close: Option<f64>,
    value: Option<f64>,
}

impl Atr {
    /// A new ATR over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            period,
            seed: Vec::with_capacity(period),
            prev_close: None,
            value: None,
        })
    }

    /// Adds a bar and returns the ATR once `period` bars are in.
    pub fn update(&mut self, high: f64, low: f64, close: f64) -> Option<f64> {
        let tr = bar_true_range(high, low, self.prev_close);
        self.prev_close = Some(close);
        let p = self.period as f64;
        self.value = match self.value {
            Some(prev) => Some((prev * (p - 1.0) + tr) / p),
            None => {
                self.seed.push(tr);
                if self.seed.len() == self.period {
                    let seed = numeric::mean(&self.seed);
                    self.seed.clear();
                    Some(seed)
                } else {
                    None
                }
            }
        };
        self.value
    }

    /// The current ATR, once seeded.
    pub fn value(&self) -> Option<f64> {
        self.value
    }

    /// Forgets every bar.
    pub fn reset(&mut self) {
        self.seed.clear();
        self.prev_close = None;
        self.value = None;
    }
}

/// Average true range (Wilder). Needs two bars; the first `period - 1` values
/// are NaN, and every value is NaN when there are fewer than `period` bars.
pub fn atr(high: &[f64], low: &[f64], close: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    let n = check_same(&[high, low, close], 2)?;
    let mut state = Atr::new(period)?;
    Ok((0..n)
        .map(|i| or_nan(state.update(high[i], low[i], close[i])))
        .collect())
}

// ---------------------------------------------------------------------------
// Standard deviation
// ---------------------------------------------------------------------------

/// Population standard deviation of the last `period` values, one bar at a
/// time.
#[derive(Debug, Clone, PartialEq)]
pub struct StdDev {
    window: Window,
}

impl StdDev {
    /// A new deviation over `period` bars (at least 1).
    pub fn new(period: usize) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            window: Window::new(period),
        })
    }

    /// Adds a bar and returns the deviation once `period` bars are in.
    pub fn update(&mut self, value: f64) -> Option<f64> {
        self.window.push(value);
        self.window
            .is_full()
            .then(|| numeric::pop_std(&self.window.ordered()))
    }
}

/// Population standard deviation. The first `period - 1` values are NaN.
pub fn std_dev(values: &[f64], period: usize) -> IndicatorResult<Vec<f64>> {
    check_len(values.len(), period)?;
    let mut state = StdDev::new(period)?;
    Ok(values.iter().map(|&v| or_nan(state.update(v))).collect())
}

// ---------------------------------------------------------------------------
// Bollinger Bands
// ---------------------------------------------------------------------------

/// One bar of Bollinger Bands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BollingerBar {
    /// Middle band plus `std_dev` standard deviations.
    pub upper: f64,
    /// The simple moving average.
    pub middle: f64,
    /// Middle band minus `std_dev` standard deviations.
    pub lower: f64,
}

/// Bollinger Bands (SMA and population standard deviation), one bar at a
/// time.
#[derive(Debug, Clone, PartialEq)]
pub struct BollingerBands {
    window: Window,
    std_dev: f64,
}

impl BollingerBands {
    /// New bands over `period` bars (at least 1), `std_dev` deviations wide.
    pub fn new(period: usize, std_dev: f64) -> IndicatorResult<Self> {
        check_period(period, 1)?;
        Ok(Self {
            window: Window::new(period),
            std_dev,
        })
    }

    /// Adds a bar and returns the bands once `period` bars are in.
    pub fn update(&mut self, close: f64) -> Option<BollingerBar> {
        self.window.push(close);
        if !self.window.is_full() {
            return None;
        }
        let values = self.window.ordered();
        let middle = numeric::mean(&values);
        let std = numeric::pop_std(&values);
        Some(BollingerBar {
            upper: middle + self.std_dev * std,
            middle,
            lower: middle - self.std_dev * std,
        })
    }
}

/// Bollinger Bands: `(upper, middle, lower)`. The middle band is the SMA and
/// the width uses the population standard deviation.
pub fn bollinger_bands(
    close: &[f64],
    period: usize,
    std_dev: f64,
) -> IndicatorResult<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    check_len(close.len(), period)?;
    let mut state = BollingerBands::new(period, std_dev)?;
    let n = close.len();
    let (mut upper, mut middle, mut lower) =
        (vec![f64::NAN; n], vec![f64::NAN; n], vec![f64::NAN; n]);
    for (i, &c) in close.iter().enumerate() {
        if let Some(bar) = state.update(c) {
            upper[i] = bar.upper;
            middle[i] = bar.middle;
            lower[i] = bar.lower;
        }
    }
    Ok((upper, middle, lower))
}

// ---------------------------------------------------------------------------
// Channels
// ---------------------------------------------------------------------------

/// Bands `multiplier` ATRs either side of a middle line.
fn around(middle: Vec<f64>, atr: &[f64], multiplier: f64) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let upper = middle
        .iter()
        .zip(atr)
        .map(|(m, a)| m + multiplier * a)
        .collect();
    let lower = middle
        .iter()
        .zip(atr)
        .map(|(m, a)| m - multiplier * a)
        .collect();
    (upper, middle, lower)
}

/// Keltner Channels: an EMA of the close with bands `multiplier` ATRs away.
pub fn keltner_channels(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    ema_period: usize,
    atr_period: usize,
    multiplier: f64,
) -> IndicatorResult<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    check_same(&[high, low, close], 1)?;
    let middle = ema(close, ema_period)?;
    let atr_values = atr(high, low, close, atr_period)?;
    Ok(around(middle, &atr_values, multiplier))
}

/// STARC Bands: an SMA of the close with bands `multiplier` ATRs away.
pub fn starc_bands(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    sma_period: usize,
    atr_period: usize,
    multiplier: f64,
) -> IndicatorResult<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    check_same(&[high, low, close], sma_period.max(atr_period))?;
    let middle = sma(close, sma_period)?;
    let atr_values = atr(high, low, close, atr_period)?;
    Ok(around(middle, &atr_values, multiplier))
}

/// Donchian Channels: the highest high, the midpoint and the lowest low over
/// `period` bars.
pub fn donchian_channels(
    high: &[f64],
    low: &[f64],
    period: usize,
) -> IndicatorResult<(Vec<f64>, Vec<f64>, Vec<f64>)> {
    let n = check_same(&[high, low], period.max(1))?;
    check_period(period, 1)?;
    let (mut upper, mut middle, mut lower) =
        (vec![f64::NAN; n], vec![f64::NAN; n], vec![f64::NAN; n]);
    for i in period - 1..n {
        upper[i] = numeric::max(&high[i + 1 - period..=i]);
        lower[i] = numeric::min(&low[i + 1 - period..=i]);
        if !upper[i].is_nan() && !lower[i].is_nan() {
            middle[i] = (upper[i] + lower[i]) / 2.0;
        }
    }
    Ok((upper, middle, lower))
}

/// Chandelier exit: `(long_stop, short_stop)`, the highest high less and the
/// lowest low plus `multiplier` ATRs over `period` bars.
pub fn chandelier_exit(
    high: &[f64],
    low: &[f64],
    close: &[f64],
    period: usize,
    multiplier: f64,
) -> IndicatorResult<(Vec<f64>, Vec<f64>)> {
    let n = check_same(&[high, low, close], period)?;
    let atr_values = atr(high, low, close, period)?;
    let mut long_stop = vec![f64::NAN; n];
    let mut short_stop = vec![f64::NAN; n];
    for i in period - 1..n {
        if atr_values[i].is_nan() {
            continue;
        }
        long_stop[i] = numeric::max(&high[i + 1 - period..=i]) - multiplier * atr_values[i];
        short_stop[i] = numeric::min(&low[i + 1 - period..=i]) + multiplier * atr_values[i];
    }
    Ok((long_stop, short_stop))
}

/// Historical volatility: the population standard deviation of `period` log
/// returns, annualised by `sqrt(annualization)` and in percent. Every close
/// must be above zero.
pub fn historical_volatility(
    close: &[f64],
    period: usize,
    annualization: u32,
) -> IndicatorResult<Vec<f64>> {
    check_len(close.len(), period + 1)?;
    check_period(period, 1)?;
    check_positive(close)?;
    let n = close.len();
    let mut log_ret = vec![f64::NAN; n];
    for i in 1..n {
        log_ret[i] = (close[i] / close[i - 1]).ln();
    }
    let ann_factor = f64::from(annualization).sqrt();
    let mut out = vec![f64::NAN; n];
    for i in period..n {
        out[i] = numeric::pop_std(&log_ret[i + 1 - period..=i]) * ann_factor * 100.0;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_true_range_is_the_bar_range() {
        let tr = true_range(&[10.0, 12.0], &[8.0, 11.0], &[9.0, 11.5]).unwrap();
        assert_eq!(tr, vec![2.0, 3.0]);
    }

    #[test]
    fn atr_is_wilder_seeded_with_the_mean() {
        let h = [10.0, 11.0, 12.0, 13.0];
        let l = [9.0, 10.0, 11.0, 12.0];
        let c = [9.5, 10.5, 11.5, 12.5];
        let out = atr(&h, &l, &c, 2).unwrap();
        assert!(out[0].is_nan());
        assert_eq!(out[1], 1.25); // mean(1.0, 1.5)
        assert_eq!(out[2], (1.25 + 1.5) / 2.0);
    }

    #[test]
    fn atr_needs_two_bars() {
        assert!(atr(&[1.0], &[1.0], &[1.0], 1).is_err());
    }

    #[test]
    fn flat_bollinger_bands_collapse_on_the_middle() {
        let (u, m, l) = bollinger_bands(&[5.0; 4], 3, 2.0).unwrap();
        assert_eq!((u[3], m[3], l[3]), (5.0, 5.0, 5.0));
    }
}
