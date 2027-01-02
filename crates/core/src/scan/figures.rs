//! The scan's indicator figures on a series, oldest value first. A period is
//! at least one; a period of none has no figure.

use crate::indicators::numeric;

/// The larger of two numbers, NaN when either is.
fn larger(a: f64, b: f64) -> f64 {
    if a >= b || a.is_nan() { a } else { b }
}

/// The sample standard deviation, NaN for fewer than two values.
#[allow(clippy::cast_precision_loss)]
fn sample_deviation(values: &[f64]) -> f64 {
    let centre = numeric::mean(values);
    let squares: Vec<f64> = values.iter().map(|v| (v - centre) * (v - centre)).collect();
    let count = (values.len() as f64 - 1.0).max(0.0);
    (numeric::sum(&squares) / count).sqrt()
}

/// The last `count` values, or `None` when there are fewer, or none asked.
pub(super) fn last(values: &[f64], count: usize) -> Option<&[f64]> {
    let start = values.len().checked_sub(count)?;
    (count > 0).then(|| &values[start..])
}

/// The RSI of the last bar: the simple averages of the gains and the losses
/// over the last `period` changes. 50 when there are too few closes, 100 when
/// nothing fell; a change that is not a number counts as neither.
#[must_use]
pub fn rsi(closes: &[f64], period: usize) -> f64 {
    let Some(window) = last(closes, period.saturating_add(1)).filter(|_| period > 0) else {
        return 50.0;
    };
    let moves = |sign: f64| {
        let moves: Vec<f64> = window
            .windows(2)
            .map(|pair| ((pair[1] - pair[0]) * sign).max(0.0))
            .collect();
        numeric::mean(&moves)
    };
    let (gain, loss) = (moves(1.0), moves(-1.0));
    if loss == 0.0 {
        return 100.0;
    }
    100.0 - 100.0 / (1.0 + gain / loss)
}

/// The EMA, `k = 2 / (period + 1)`, seeded at bar `period - 1` with the mean
/// of the first `period` values and NaN before it. All NaN when there are
/// fewer values than the period.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn ema(values: &[f64], period: usize) -> Vec<f64> {
    let mut line = vec![f64::NAN; values.len()];
    let Some(first) = values.get(..period).filter(|_| period > 0) else {
        return line;
    };
    let k = 2.0 / (period as f64 + 1.0);
    line[period - 1] = numeric::mean(first);
    for i in period..values.len() {
        line[i] = values[i] * k + line[i - 1] * (1.0 - k);
    }
    line
}

/// The MACD on the last two bars.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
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

/// The MACD: the fast EMA less the slow one, and as signal line an EMA of
/// the values that are numbers. All zero when there are too few closes.
#[must_use]
pub fn macd(closes: &[f64], fast: usize, slow: usize, signal: usize) -> Macd {
    if closes.len() < slow.saturating_add(signal) {
        return Macd::default();
    }
    let valid: Vec<f64> = ema(closes, fast)
        .iter()
        .zip(ema(closes, slow))
        .map(|(fast, slow)| fast - slow)
        .filter(|value| !value.is_nan())
        .collect();
    let signals = ema(&valid, signal);
    match (valid.as_slice(), signals.as_slice()) {
        (&[.., line_before, line], &[.., signal_before, signal]) if !signal.is_nan() => Macd {
            line,
            signal,
            line_before,
            signal_before,
        },
        _ => Macd::default(),
    }
}

/// The ATR of the last bar: the simple mean of the last `period` true
/// ranges. 0 when there are too few bars, or the columns differ in length.
#[must_use]
pub fn atr(highs: &[f64], lows: &[f64], closes: &[f64], period: usize) -> f64 {
    if highs.len() != closes.len() || lows.len() != closes.len() {
        return 0.0;
    }
    let ranges: Vec<f64> = (1..closes.len())
        .map(|i| {
            let (high, low, before) = (highs[i], lows[i], closes[i - 1]);
            larger(
                high - low,
                larger((high - before).abs(), (low - before).abs()),
            )
        })
        .collect();
    last(&ranges, period).map_or(0.0, numeric::mean)
}

/// The Bollinger width: four sample standard deviations of the last `period`
/// closes over their mean. 0 when there are too few closes or the mean is
/// zero.
#[must_use]
pub fn bollinger_width(closes: &[f64], period: usize) -> f64 {
    let Some(window) = last(closes, period) else {
        return 0.0;
    };
    let middle = numeric::mean(window);
    if middle == 0.0 {
        return 0.0;
    }
    4.0 * sample_deviation(window) / middle
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rsi_of_a_flat_series_is_100() {
        assert_eq!(rsi(&[5.0; 20], 14), 100.0);
        assert_eq!(rsi(&[1.0, 2.0], 14), 50.0);
        assert_eq!(rsi(&[2.0, 1.0], 0), 50.0);
    }

    #[test]
    fn an_ema_starts_at_its_period() {
        let flat = ema(&[3.0; 5], 2);
        assert!(flat[0].is_nan());
        assert_eq!(&flat[1..], &[3.0; 4]);
        assert!(ema(&[3.0; 5], 6).iter().all(|value| value.is_nan()));
        assert!(ema(&[3.0; 5], 0).iter().all(|value| value.is_nan()));
    }

    #[test]
    fn a_deviation_needs_two_values() {
        assert!(sample_deviation(&[1.0]).is_nan());
        assert_eq!(sample_deviation(&[1.0, 3.0]), 2.0_f64.sqrt());
    }
}
