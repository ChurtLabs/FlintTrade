//! The scanner's own indicator figures, as `market_scanner.py` computed them
//! with NumPy.
//!
//! Periods are Python ints: zero and negative periods slice and index the
//! series the way Python did, and where Python raised these answer
//! [`Raise`]. Sums and means are NumPy's pairwise ones
//! ([`crate::indicators`]' helpers), so the figures equal Python's bit for bit.

use super::{Raise, len_i, py_index, py_slice};
use crate::indicators::numeric;

/// `np.maximum(a, b)` on floats: NaN when either is NaN.
fn np_maximum(a: f64, b: f64) -> f64 {
    if a >= b || a.is_nan() { a } else { b }
}

/// `np.std(values, ddof=1)`: the sample standard deviation, NaN for fewer
/// than two values.
#[allow(clippy::cast_precision_loss)]
fn sample_std(values: &[f64]) -> f64 {
    let centre = numeric::sum(values) / values.len() as f64;
    let squares: Vec<f64> = values
        .iter()
        .map(|v| {
            let d = v - centre;
            d * d
        })
        .collect();
    let count = (values.len() as f64 - 1.0).max(0.0);
    (numeric::sum(&squares) / count).sqrt()
}

/// `np.diff`: each value minus the one before it.
fn diff(values: &[f64]) -> Vec<f64> {
    values.windows(2).map(|w| w[1] - w[0]).collect()
}

/// The scanner's RSI for the last bar: the simple averages of the gains and
/// losses over the last `period + 1` closes. 50 when there are too few closes,
/// 100 when nothing fell; a NaN or infinite change counts as neither.
///
/// # Errors
///
/// [`Raise::ZeroDivision`] where Python's `100 / (1 + rs)` would divide by zero.
pub fn rsi(closes: &[f64], period: i64) -> Result<f64, Raise> {
    let p = i128::from(period);
    if len_i(closes.len()) < p + 1 {
        return Ok(50.0);
    }
    let window = &closes[py_slice(closes.len(), Some(-(p + 1)), None)];
    let deltas = diff(window);
    let gains: Vec<f64> = deltas
        .iter()
        .map(|&d| if d > 0.0 { d } else { 0.0 })
        .collect();
    let losses: Vec<f64> = deltas
        .iter()
        .map(|&d| if d < 0.0 { -d } else { 0.0 })
        .collect();
    let avg_gain = numeric::mean(&gains);
    let avg_loss = numeric::mean(&losses);
    if avg_loss == 0.0 {
        return Ok(100.0);
    }
    let rs = avg_gain / avg_loss;
    let base = 1.0 + rs;
    if base == 0.0 {
        return Err(Raise::ZeroDivision);
    }
    Ok(100.0 - (100.0 / base))
}

/// The scanner's EMA: `k = 2 / (period + 1)`, seeded at bar `period - 1` with
/// the mean of the first `period` values, NaN before it. All NaN when there
/// are fewer values than the period.
///
/// # Errors
///
/// [`Raise::ZeroDivision`] for a period of -1, [`Raise::Index`] for a period
/// that indexes past the series (Python's `result[period - 1]`).
#[allow(clippy::cast_precision_loss)]
pub fn ema(values: &[f64], period: i64) -> Result<Vec<f64>, Raise> {
    let n = values.len();
    let mut result = vec![f64::NAN; n];
    let p = i128::from(period);
    if len_i(n) < p {
        return Ok(result);
    }
    let denominator = p + 1;
    if denominator == 0 {
        return Err(Raise::ZeroDivision);
    }
    let k = 2.0 / denominator as f64;
    let seed = numeric::mean(&values[py_slice(n, None, Some(p))]);
    let at = py_index(n, p - 1)?;
    result[at] = seed;
    let mut i = p;
    while i < len_i(n) {
        let here = py_index(n, i)?;
        let before = py_index(n, i - 1)?;
        result[here] = values[here] * k + result[before] * (1.0 - k);
        i += 1;
    }
    Ok(result)
}

/// The scanner's MACD on the last two bars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Macd {
    /// The MACD line on the last bar.
    pub line: f64,
    /// The signal line on the last bar.
    pub signal: f64,
    /// The MACD line on the bar before.
    pub line_before: f64,
    /// The signal line on the bar before.
    pub signal_before: f64,
}

impl Macd {
    const ZERO: Self = Self {
        line: 0.0,
        signal: 0.0,
        line_before: 0.0,
        signal_before: 0.0,
    };
}

/// The scanner's MACD: fast EMA minus slow EMA, and the signal line an EMA of
/// the MACD values that are not NaN. All zero when there are too few closes.
///
/// # Errors
///
/// What [`ema`] raises for one of the periods, and [`Raise::Index`] when the
/// signal line is empty.
pub fn macd(closes: &[f64], fast: i64, slow: i64, signal: i64) -> Result<Macd, Raise> {
    if len_i(closes.len()) < i128::from(slow) + i128::from(signal) {
        return Ok(Macd::ZERO);
    }
    let fast_line = ema(closes, fast)?;
    let slow_line = ema(closes, slow)?;
    let valid: Vec<f64> = fast_line
        .iter()
        .zip(&slow_line)
        .map(|(f, s)| f - s)
        .filter(|v| !v.is_nan())
        .collect();
    if len_i(valid.len()) < i128::from(signal) {
        return Ok(Macd::ZERO);
    }
    let signal_line = ema(&valid, signal)?;
    let last = *signal_line.last().ok_or(Raise::Index)?;
    if last.is_nan() || signal_line.len() < 2 {
        return Ok(Macd::ZERO);
    }
    let n = valid.len();
    Ok(Macd {
        line: valid[n - 1],
        signal: last,
        line_before: valid[n - 2],
        signal_before: signal_line[n - 2],
    })
}

/// The scanner's ATR for the last bar: the simple mean of the last `period`
/// true ranges. 0 when there are too few closes.
///
/// # Errors
///
/// [`Raise::Value`] when the three series differ in length (NumPy's
/// broadcasting error).
pub fn atr(highs: &[f64], lows: &[f64], closes: &[f64], period: i64) -> Result<f64, Raise> {
    let p = i128::from(period);
    if len_i(closes.len()) < p + 1 {
        return Ok(0.0);
    }
    let shifted = |v: &[f64]| v.len().saturating_sub(1);
    let len = shifted(highs);
    if shifted(lows) != len || shifted(closes) != len {
        return Err(Raise::Value);
    }
    let ranges: Vec<f64> = (0..len)
        .map(|i| {
            let (high, low, before) = (highs[i + 1], lows[i + 1], closes[i]);
            np_maximum(
                high - low,
                np_maximum((high - before).abs(), (low - before).abs()),
            )
        })
        .collect();
    Ok(numeric::mean(&ranges[py_slice(len, Some(-p), None)]))
}

/// The scanner's Bollinger width: `2 * num_std` sample standard deviations of
/// the last `period` closes over their mean (the scanner uses `num_std` 2). 0
/// when there are too few closes or the mean is zero.
#[must_use]
pub fn bollinger_width(closes: &[f64], period: i64, num_std: f64) -> f64 {
    let p = i128::from(period);
    if len_i(closes.len()) < p {
        return 0.0;
    }
    let window = &closes[py_slice(closes.len(), Some(-p), None)];
    let mid = numeric::mean(window);
    if mid == 0.0 {
        return 0.0;
    }
    (2.0 * num_std * sample_std(window)) / mid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsi_of_a_flat_series_is_100() {
        assert_eq!(rsi(&[5.0; 20], 14), Ok(100.0));
        assert_eq!(rsi(&[1.0, 2.0], 14), Ok(50.0));
    }

    #[test]
    fn ema_periods_follow_python() {
        assert_eq!(ema(&[1.0, 2.0], -1), Err(Raise::ZeroDivision));
        assert_eq!(ema(&[1.0, 2.0], -5), Err(Raise::Index));
        let flat = ema(&[3.0; 5], 2).expect("ema");
        assert!(flat[0].is_nan());
        assert_eq!(&flat[1..], &[3.0; 4]);
    }

    #[test]
    fn std_needs_two_values() {
        assert!(sample_std(&[1.0]).is_nan());
        assert_eq!(sample_std(&[1.0, 3.0]), 2.0_f64.sqrt());
    }
}
