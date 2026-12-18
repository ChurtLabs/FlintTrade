//! The signal model's features, labels and walk-forward split, ported from
//! `flinttrade_ai.signals` (`engineer_features`, `generate_labels` and
//! `walk_forward_split_bounds`) so the app builds the exact rows the Python
//! trainer builds.
//!
//! Every value is computed in the same order and with the same operations as
//! the Python, including how Python's `sum` adds floats (Neumaier's
//! compensated sum since Python 3.12), so the rows match bit for bit. The
//! golden vectors in `tests/vectors/features.json` check that.
//!
//! Features are model inputs, never money.

use thiserror::Error;

/// The 18 canonical feature names, in the order the signal model reads them.
pub const FEATURE_NAMES: [&str; 18] = [
    "return_1",
    "return_5",
    "return_10",
    "high_low_range",
    "close_vs_high",
    "close_vs_low",
    "volume_ratio_5",
    "volume_ratio_20",
    "rsi_14",
    "macd",
    "macd_signal",
    "macd_hist",
    "bb_pct",
    "body_pct",
    "ema_cross",
    "pcr",
    "max_pain_dist",
    "iv_percentile",
];

/// How many bars the indicators warm up on: the first feature row is for the
/// bar at this index, and so is the first label.
pub const WARM_UP: usize = 20;

/// The fewest bars that give any feature rows.
pub const MIN_BARS: usize = 30;

/// One bar of history, as the trainer reads it: prices and volume as floats.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    /// The open.
    pub open: f64,
    /// The high.
    pub high: f64,
    /// The low.
    pub low: f64,
    /// The close.
    pub close: f64,
    /// The traded volume; zero when the source has none.
    pub volume: f64,
}

/// Optional market data, one value per bar, as `engineer_features` takes it.
/// A missing or empty series, or a bar past its end, reads as zero.
#[derive(Debug, Clone, Copy, Default)]
pub struct MarketData<'a> {
    /// Put-call ratio for each bar.
    pub pcr: Option<&'a [f64]>,
    /// Distance from max pain for each bar.
    pub max_pain: Option<&'a [f64]>,
    /// IV percentile for each bar.
    pub iv_percentile: Option<&'a [f64]>,
}

/// Why features or labels could not be made.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum FeatureError {
    /// A close of zero where Python divides by it and raises.
    #[error("the close of bar {index} is zero")]
    ZeroClose {
        /// The bar's index.
        index: usize,
    },
    /// A label threshold that is not finite or has the wrong sign.
    #[error("{name} must be {rule}")]
    Threshold {
        /// The argument's Python name.
        name: &'static str,
        /// What it must be.
        rule: &'static str,
    },
    /// A walk-forward split that cannot be made.
    #[error("{0}")]
    Split(&'static str),
}

/// Python's `sum(values)` with the default start of 0, for floats: the first
/// value is taken as it is, then each one is added with Neumaier's
/// compensation, and the compensation is added once at the end when it is
/// non-zero and finite. An empty sum is 0.
#[must_use]
pub fn py_sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let mut values = values.into_iter();
    let Some(first) = values.next() else {
        return 0.0;
    };
    // Python adds the float to the integer start 0, which is exact.
    let mut total = 0.0 + first;
    let mut compensation = 0.0_f64;
    for value in values {
        let next = total + value;
        if total.abs() >= value.abs() {
            compensation += (total - next) + value;
        } else {
            compensation += (value - next) + total;
        }
        total = next;
    }
    if compensation != 0.0 && compensation.is_finite() {
        total += compensation;
    }
    total
}

/// `_safe_div`: `a / b`, or 0 when `b` is zero.
fn safe_div(a: f64, b: f64) -> f64 {
    if b == 0.0 { 0.0 } else { a / b }
}

/// Python's `max(0, value)`: `value` only when it is greater than zero.
fn above_zero(value: f64) -> Option<f64> {
    (value > 0.0).then_some(value)
}

/// Python's `sum` over `max(0, value)` items: zeros are Python integers, so
/// they are added without changing the float sum; an all-zero sum is 0.
fn sum_positive(values: impl IntoIterator<Item = Option<f64>>) -> f64 {
    py_sum(values.into_iter().flatten())
}

/// `compute_rsi`: the 14-period RSI, 50 until it has warmed up.
#[must_use]
pub fn rsi(closes: &[f64], period: usize) -> Vec<f64> {
    if closes.len() < period + 1 {
        return vec![50.0; closes.len()];
    }
    let deltas: Vec<f64> = closes.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let gains: Vec<Option<f64>> = deltas.iter().map(|delta| above_zero(*delta)).collect();
    let losses: Vec<Option<f64>> = deltas.iter().map(|delta| above_zero(-delta)).collect();
    let period_f = period as f64;
    let mut avg_gain = sum_positive(gains[..period].iter().copied()) / period_f;
    let mut avg_loss = sum_positive(losses[..period].iter().copied()) / period_f;
    let mut result = vec![50.0; period + 1];
    for index in period..deltas.len() {
        avg_gain = (avg_gain * (period_f - 1.0) + gains[index].unwrap_or(0.0)) / period_f;
        avg_loss = (avg_loss * (period_f - 1.0) + losses[index].unwrap_or(0.0)) / period_f;
        let rs = safe_div(avg_gain, avg_loss);
        result.push(if avg_loss > 0.0 {
            100.0 - 100.0 / (1.0 + rs)
        } else {
            100.0
        });
    }
    result
}

/// `compute_ema`: the exponential moving average, seeded with the first value.
#[must_use]
pub fn ema(values: &[f64], period: usize) -> Vec<f64> {
    let Some((&first, rest)) = values.split_first() else {
        return Vec::new();
    };
    let k = 2.0 / (period as f64 + 1.0);
    let mut result = Vec::with_capacity(values.len());
    result.push(first);
    let mut previous = first;
    for &value in rest {
        previous = value * k + previous * (1.0 - k);
        result.push(previous);
    }
    result
}

/// `compute_macd` with 12, 26 and 9: the MACD line and its signal line.
#[must_use]
pub fn macd(closes: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let fast = ema(closes, 12);
    let slow = ema(closes, 26);
    let line: Vec<f64> = fast.iter().zip(&slow).map(|(f, s)| f - s).collect();
    let signal = ema(&line, 9);
    (line, signal)
}

/// `compute_bollinger_pct`: where each close sits in the 20-bar bands of the
/// bars before it (0 the lower band, 1 the upper), 0.5 until it has warmed up.
#[must_use]
pub fn bollinger_pct(closes: &[f64], period: usize) -> Vec<f64> {
    let mut result = vec![0.5; period.min(closes.len())];
    let period_f = period as f64;
    for index in period..closes.len() {
        let window = &closes[index - period..index];
        let mean = py_sum(window.iter().copied()) / period_f;
        let variance =
            py_sum(window.iter().map(|value| (value - mean) * (value - mean))) / period_f;
        // Python's `** 0.5` is the C library's pow, so use the same.
        let std = variance.powf(0.5);
        if std > 0.0 {
            result.push((closes[index] - (mean - 2.0 * std)) / (4.0 * std));
        } else {
            result.push(0.5);
        }
    }
    result
}

/// `engineer_features`: one row of the 18 features for each bar from
/// [`WARM_UP`] on. Fewer than [`MIN_BARS`] bars give no rows.
///
/// # Errors
///
/// [`FeatureError::ZeroClose`] where a close of zero would make Python raise.
pub fn engineer_features(
    bars: &[Bar],
    market: MarketData<'_>,
) -> Result<Vec<[f64; 18]>, FeatureError> {
    if bars.len() < MIN_BARS {
        return Ok(Vec::new());
    }
    let closes: Vec<f64> = bars.iter().map(|bar| bar.close).collect();
    let highs: Vec<f64> = bars.iter().map(|bar| bar.high).collect();
    let lows: Vec<f64> = bars.iter().map(|bar| bar.low).collect();
    let volumes: Vec<f64> = bars.iter().map(|bar| bar.volume).collect();

    let rsi_14 = rsi(&closes, 14);
    let (macd_line, macd_signal) = macd(&closes);
    let bb_pct = bollinger_pct(&closes, 20);
    let ema_9 = ema(&closes, 9);
    let ema_21 = ema(&closes, 21);

    let at = |series: Option<&[f64]>, index: usize| -> f64 {
        series
            .filter(|values| !values.is_empty())
            .and_then(|values| values.get(index).copied())
            .unwrap_or(0.0)
    };

    let mut rows = Vec::with_capacity(bars.len() - WARM_UP);
    for i in WARM_UP..bars.len() {
        let ret_1 = safe_div(closes[i] - closes[i - 1], closes[i - 1]);
        let ret_5 = safe_div(closes[i] - closes[i - 5], closes[i - 5]);
        let ret_10 = safe_div(closes[i] - closes[i - 10], closes[i - 10]);
        let hl_range = safe_div(highs[i] - lows[i], closes[i]);
        let close_vs_h = if highs[i] == lows[i] {
            0.5
        } else {
            safe_div(closes[i] - lows[i], highs[i] - lows[i])
        };
        let close_vs_l = 1.0 - close_vs_h;

        let avg_vol_5 = py_sum(volumes[i - 5..i].iter().copied()) / 5.0;
        let vol_ratio = if avg_vol_5 > 0.0 {
            safe_div(volumes[i], avg_vol_5)
        } else {
            1.0
        };
        let avg_vol_20 = py_sum(volumes[i - 19..=i].iter().copied()) / 20.0;
        let vol_ratio_20 = if avg_vol_20 > 0.0 {
            safe_div(volumes[i], avg_vol_20)
        } else {
            1.0
        };

        if closes[i] == 0.0 {
            return Err(FeatureError::ZeroClose { index: i });
        }
        let rsi_val = rsi_14[i] / 100.0;
        let macd_h = (macd_line[i] - macd_signal[i]) / closes[i] * 100.0;
        let ema_c = safe_div(ema_9[i] - ema_21[i], closes[i]);
        let body_pct = safe_div((closes[i] - bars[i].open).abs(), highs[i] - lows[i]);

        rows.push([
            ret_1,
            ret_5,
            ret_10,
            hl_range,
            close_vs_h,
            close_vs_l,
            vol_ratio,
            vol_ratio_20,
            rsi_val,
            macd_line[i],
            macd_signal[i],
            macd_h,
            bb_pct[i],
            body_pct,
            ema_c,
            at(market.pcr, i),
            at(market.max_pain, i),
            at(market.iv_percentile, i),
        ]);
    }
    Ok(rows)
}

/// The label of one bar: what its forward return says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Label {
    /// The forward return fell below the SELL threshold (0).
    Sell = 0,
    /// The forward return stayed between the thresholds (1).
    Hold = 1,
    /// The forward return rose above the BUY threshold (2).
    Buy = 2,
}

impl Label {
    /// The class number the signal model uses: 0 SELL, 1 HOLD, 2 BUY.
    #[must_use]
    pub fn class(self) -> u8 {
        self as u8
    }
}

/// The thresholds `generate_labels` takes, in percent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LabelRule {
    /// Bars ahead the return is measured over.
    pub lookahead: usize,
    /// The symmetric threshold, in percent; positive.
    pub threshold_pct: f64,
    /// The BUY threshold, in percent, when it differs; positive.
    pub buy_threshold_pct: Option<f64>,
    /// The SELL threshold, in percent, when it differs; negative.
    pub sell_threshold_pct: Option<f64>,
}

impl Default for LabelRule {
    /// The trainer's defaults: 5 bars ahead, 0.5 % either way.
    fn default() -> Self {
        Self {
            lookahead: 5,
            threshold_pct: 0.5,
            buy_threshold_pct: None,
            sell_threshold_pct: None,
        }
    }
}

/// `generate_labels` with its default offset of [`WARM_UP`]: one label for
/// each bar from the offset until `lookahead` bars before the end.
///
/// # Errors
///
/// [`FeatureError::Threshold`] for a threshold Python refuses, checked in
/// Python's order, and [`FeatureError::ZeroClose`] where it would divide by
/// a zero close.
pub fn generate_labels(closes: &[f64], rule: LabelRule) -> Result<Vec<Label>, FeatureError> {
    let threshold = rule.threshold_pct;
    if !threshold.is_finite() {
        return Err(FeatureError::Threshold {
            name: "threshold_pct",
            rule: "finite",
        });
    }
    if threshold <= 0.0 {
        return Err(FeatureError::Threshold {
            name: "threshold_pct",
            rule: "positive",
        });
    }
    let buy = rule.buy_threshold_pct.unwrap_or(threshold);
    let sell = rule.sell_threshold_pct.unwrap_or(-threshold);
    if !buy.is_finite() {
        return Err(FeatureError::Threshold {
            name: "buy_threshold_pct",
            rule: "finite",
        });
    }
    if buy <= 0.0 {
        return Err(FeatureError::Threshold {
            name: "buy_threshold_pct",
            rule: "positive",
        });
    }
    if !sell.is_finite() {
        return Err(FeatureError::Threshold {
            name: "sell_threshold_pct",
            rule: "finite",
        });
    }
    if sell >= 0.0 {
        return Err(FeatureError::Threshold {
            name: "sell_threshold_pct",
            rule: "negative",
        });
    }
    let end = closes.len().saturating_sub(rule.lookahead);
    let mut labels = Vec::with_capacity(end.saturating_sub(WARM_UP));
    for i in WARM_UP..end {
        if closes[i] == 0.0 {
            return Err(FeatureError::ZeroClose { index: i });
        }
        let ret = (closes[i + rule.lookahead] - closes[i]) / closes[i] * 100.0;
        labels.push(if ret > buy {
            Label::Buy
        } else if ret < sell {
            Label::Sell
        } else {
            Label::Hold
        });
    }
    Ok(labels)
}

/// `walk_forward_split_bounds`: the purged end of training and the start of
/// validation among `sample_count` labelled rows. The last `lookahead`
/// training rows are dropped so no training label sees a validation bar.
///
/// # Errors
///
/// [`FeatureError::Split`] for a lookahead under 1, a ratio outside (0, 1),
/// or too few rows, with Python's messages.
pub fn walk_forward_split_bounds(
    sample_count: usize,
    test_ratio: f64,
    lookahead: usize,
) -> Result<(usize, usize), FeatureError> {
    if lookahead < 1 {
        return Err(FeatureError::Split("lookahead must be positive"));
    }
    if !(0.0 < test_ratio && test_ratio < 1.0) {
        return Err(FeatureError::Split("test_ratio must be between 0 and 1"));
    }
    // Python's int() of the float product truncates toward zero.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let validation_start = (sample_count as f64 * (1.0 - test_ratio)) as usize;
    if validation_start <= lookahead || validation_start >= sample_count {
        return Err(FeatureError::Split(
            "Not enough labelled rows for a purged walk-forward split",
        ));
    }
    Ok((validation_start - lookahead, validation_start))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn py_sum_matches_pythons_compensated_sum() {
        // sum([0.1] * 10) is exactly 1.0 in Python 3.12 and later.
        assert_eq!(py_sum(std::iter::repeat_n(0.1, 10)), 1.0);
        assert_eq!(py_sum([1e100, 1.0, -1e100]), 1.0);
        assert_eq!(py_sum(std::iter::empty()), 0.0);
    }

    #[test]
    fn labels_refuse_thresholds_in_pythons_order() {
        let closes = [1.0; 40];
        let rule = |threshold, buy, sell| LabelRule {
            lookahead: 5,
            threshold_pct: threshold,
            buy_threshold_pct: buy,
            sell_threshold_pct: sell,
        };
        let refused = |rule| generate_labels(&closes, rule).expect_err("refused");
        assert_eq!(
            refused(rule(f64::NAN, None, None)),
            FeatureError::Threshold {
                name: "threshold_pct",
                rule: "finite"
            }
        );
        assert_eq!(
            refused(rule(0.0, None, None)),
            FeatureError::Threshold {
                name: "threshold_pct",
                rule: "positive"
            }
        );
        assert_eq!(
            refused(rule(0.5, Some(-1.0), None)),
            FeatureError::Threshold {
                name: "buy_threshold_pct",
                rule: "positive"
            }
        );
        assert_eq!(
            refused(rule(0.5, None, Some(0.0))),
            FeatureError::Threshold {
                name: "sell_threshold_pct",
                rule: "negative"
            }
        );
    }

    #[test]
    fn split_bounds_purge_the_lookahead() {
        assert_eq!(walk_forward_split_bounds(100, 0.2, 5), Ok((75, 80)));
        assert!(walk_forward_split_bounds(10, 0.2, 8).is_err());
        assert!(walk_forward_split_bounds(10, 0.0, 1).is_err());
        assert!(walk_forward_split_bounds(10, 0.2, 0).is_err());
    }

    #[test]
    fn too_few_bars_give_no_rows() {
        let bar = Bar {
            open: 1.0,
            high: 1.0,
            low: 1.0,
            close: 1.0,
            volume: 0.0,
        };
        let rows = engineer_features(&[bar; 29], MarketData::default()).expect("rows");
        assert!(rows.is_empty());
    }
}
