//! How one scan condition reads the bars, and how a set of conditions
//! combines into a match and a score.

use super::condition::{Condition, Indicator, Operator, Threshold};
use super::figures::{self, Macd};
use super::{Raise, len_i, py_slice};
use crate::indicators::numeric;

/// A symbol's bars as columns, oldest first. The columns have one value per
/// bar, as Python's `float()` read it.
#[derive(Debug, Clone, Copy)]
pub struct Bars<'a> {
    /// Opens.
    pub open: &'a [f64],
    /// Highs.
    pub high: &'a [f64],
    /// Lows.
    pub low: &'a [f64],
    /// Closes.
    pub close: &'a [f64],
    /// Volumes (0 where a bar had none).
    pub volume: &'a [f64],
}

/// A condition's extra parameters, read one at a time in the order Python
/// read them (`int(params.get(key, default))` or `float(...)`), so the caller
/// can read each the way Python did.
pub trait Params {
    /// What the caller answers when a parameter does not read.
    type Error;

    /// A whole-number parameter.
    ///
    /// # Errors
    ///
    /// The caller's error when the value does not read as a whole number that
    /// fits 64 bits.
    fn int(&mut self, key: &'static str, default: i64) -> Result<i64, Self::Error>;

    /// A number parameter.
    ///
    /// # Errors
    ///
    /// The caller's error when the value does not read as a number.
    fn float(&mut self, key: &'static str, default: f64) -> Result<f64, Self::Error>;
}

/// Why a condition could not be evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop<E> {
    /// What Python raised in the figures or the comparison.
    Raise(Raise),
    /// What the caller raised reading a parameter.
    Param(E),
}

impl<E> From<Raise> for Stop<E> {
    fn from(raise: Raise) -> Self {
        Self::Raise(raise)
    }
}

impl Threshold {
    /// `float(value)`: one number.
    fn one(self) -> Result<f64, Raise> {
        match self {
            Self::One(v) => Ok(v),
            Self::Pair(..) => Err(Raise::Type),
        }
    }

    /// `lo, hi = value`: a pair.
    fn pair(self) -> Result<(f64, f64), Raise> {
        match self {
            Self::Pair(lo, hi) => Ok((lo, hi)),
            Self::One(_) => Err(Raise::Type),
        }
    }
}

/// `above`, `below` and `between` against one figure.
fn compare(operator: Operator, figure: f64, threshold: Threshold) -> Result<bool, Raise> {
    Ok(match operator {
        Operator::Above => figure > threshold.one()?,
        Operator::Below => figure < threshold.one()?,
        Operator::Between => {
            let (lo, hi) = threshold.pair()?;
            lo <= figure && figure <= hi
        }
        Operator::CrossesAbove | Operator::CrossesBelow => false,
    })
}

/// `above` and `between` (a gap is never `below`).
fn compare_gap(operator: Operator, gap: f64, threshold: Threshold) -> Result<bool, Raise> {
    match operator {
        Operator::Above | Operator::Between => compare(operator, gap, threshold),
        _ => Ok(false),
    }
}

/// Whether `condition` holds on the last bar, as `_evaluate_single` answered.
/// No bars never match.
///
/// # Errors
///
/// [`Stop::Raise`] where Python raised in a figure or a comparison, and
/// [`Stop::Param`] where a parameter did not read.
#[allow(clippy::too_many_lines)]
pub fn evaluate<P: Params>(
    condition: &Condition,
    bars: &Bars<'_>,
    params: &mut P,
) -> Result<bool, Stop<P::Error>> {
    let closes = bars.close;
    let Some(&last_close) = closes.last() else {
        return Ok(false);
    };
    let n = len_i(closes.len());
    let op = condition.operator;
    let value = condition.threshold;
    let int = |params: &mut P, key: &'static str, default: i64| {
        params
            .int(key, default)
            .map(i128::from)
            .map_err(Stop::Param)
    };

    Ok(match condition.indicator {
        Indicator::Rsi => {
            let period = params.int("period", 14).map_err(Stop::Param)?;
            compare(op, figures::rsi(closes, period)?, value)?
        }
        Indicator::MacdCrossover => {
            let fast = params.int("fast", 12).map_err(Stop::Param)?;
            let slow = params.int("slow", 26).map_err(Stop::Param)?;
            let signal = params.int("signal", 9).map_err(Stop::Param)?;
            let Macd {
                line,
                signal,
                line_before,
                signal_before,
            } = figures::macd(closes, fast, slow, signal)?;
            match op {
                Operator::CrossesAbove => line_before <= signal_before && line > signal,
                Operator::CrossesBelow => line_before >= signal_before && line < signal,
                Operator::Above => line > signal,
                Operator::Below => line < signal,
                Operator::Between => false,
            }
        }
        Indicator::VolumeSpike => {
            let avg_period = int(params, "avg_period", 20)?;
            let volumes = bars.volume;
            if len_i(volumes.len()) < avg_period + 1 {
                return Ok(false);
            }
            let window = py_slice(volumes.len(), Some(-(avg_period + 1)), Some(-1));
            let avg = numeric::mean(&volumes[window]);
            if avg == 0.0 {
                return Ok(false);
            }
            let multiple = volumes[volumes.len() - 1] / avg;
            compare(op, multiple, value)?
        }
        Indicator::EmaCross => {
            let fast = params.int("fast", 20).map_err(Stop::Param)?;
            let slow = params.int("slow", 50).map_err(Stop::Param)?;
            let fast_line = figures::ema(closes, fast)?;
            let slow_line = figures::ema(closes, slow)?;
            let at = closes.len() - 1;
            if fast_line[at].is_nan() || slow_line[at].is_nan() {
                return Ok(false);
            }
            if at < 1 || fast_line[at - 1].is_nan() || slow_line[at - 1].is_nan() {
                return Ok(false);
            }
            let (f, s, fb, sb) = (
                fast_line[at],
                slow_line[at],
                fast_line[at - 1],
                slow_line[at - 1],
            );
            match op {
                Operator::CrossesAbove => fb <= sb && f > s,
                Operator::CrossesBelow => fb >= sb && f < s,
                Operator::Above => f > s,
                Operator::Below => f < s,
                Operator::Between => false,
            }
        }
        Indicator::PriceBreakout => {
            let days = int(params, "days", 52)?;
            if n < days + 1 {
                return Ok(false);
            }
            let window = &closes[py_slice(closes.len(), Some(-(days + 1)), Some(-1))];
            match op {
                Operator::Above | Operator::Below if window.is_empty() => {
                    return Err(Raise::Value.into());
                }
                Operator::Above => last_close > numeric::max(window),
                Operator::Below => last_close < numeric::min(window),
                _ => false,
            }
        }
        Indicator::BbSqueeze => {
            let period = params.int("period", 20).map_err(Stop::Param)?;
            let squeeze_window = int(params, "squeeze_window", 120)?;
            let width = figures::bollinger_width(closes, period);
            if n < squeeze_window {
                return Ok(false);
            }
            let start = i128::from(period).max(n - squeeze_window);
            let mut history = Vec::new();
            let mut i = start;
            while i < n {
                let w = figures::bollinger_width(
                    &closes[py_slice(closes.len(), None, Some(i))],
                    period,
                );
                if w > 0.0 {
                    history.push(w);
                }
                i += 1;
            }
            if history.is_empty() {
                return Ok(false);
            }
            let threshold = match value {
                Threshold::One(v) => v,
                Threshold::Pair(..) => numeric::min(&history) * 1.05,
            };
            match op {
                Operator::Below | Operator::CrossesBelow => width <= threshold,
                Operator::Above | Operator::CrossesAbove => width >= threshold,
                Operator::Between => false,
            }
        }
        Indicator::GapUp | Indicator::GapDown => {
            if closes.len() < 2 {
                return Ok(false);
            }
            let before = closes[closes.len() - 2];
            let open = bars.open[bars.open.len() - 1];
            if before == 0.0 {
                return Ok(false);
            }
            let gap = if condition.indicator == Indicator::GapUp {
                ((open - before) / before) * 100.0
            } else {
                ((before - open) / before) * 100.0
            };
            compare_gap(op, gap, value)?
        }
        Indicator::AtrExpansion => {
            let period = params.int("period", 14).map_err(Stop::Param)?;
            let avg_period = int(params, "avg_period", 20)?;
            let p = i128::from(period);
            if n < p + avg_period + 1 {
                return Ok(false);
            }
            let current = figures::atr(bars.high, bars.low, closes, period)?;
            // A prefix ending at or before -len is empty, and its ATR (0 or
            // NaN) is dropped below, so the range starts no earlier than -len.
            let start = (p + 1).max(n - avg_period).max(-n);
            let mut history = Vec::new();
            let mut i = start;
            while i < n {
                let upto = |v: &[f64]| py_slice(v.len(), None, Some(i));
                let a = figures::atr(
                    &bars.high[upto(bars.high)],
                    &bars.low[upto(bars.low)],
                    &closes[upto(closes)],
                    period,
                )?;
                if a > 0.0 {
                    history.push(a);
                }
                i += 1;
            }
            if history.is_empty() {
                return Ok(false);
            }
            let avg = numeric::mean(&history);
            if avg == 0.0 {
                return Ok(false);
            }
            let ratio = current / avg;
            match op {
                Operator::Above => ratio > value.one()?,
                Operator::Below => ratio < value.one()?,
                _ => false,
            }
        }
        Indicator::NearSupport | Indicator::NearResistance => {
            let level = match value {
                Threshold::One(v) | Threshold::Pair(v, _) => v,
            };
            let pct = params.float("pct", 1.0).map_err(Stop::Param)?;
            if level == 0.0 {
                return Ok(false);
            }
            let distance = (last_close - level).abs() / level * 100.0;
            match op {
                Operator::Below | Operator::Above => distance <= pct,
                Operator::Between => {
                    let (lo, hi) = value.pair()?;
                    lo <= distance && distance <= hi
                }
                _ => false,
            }
        }
    })
}

/// How a set of conditions combined on one symbol.
#[derive(Debug, Clone, PartialEq)]
pub struct Combined {
    /// Whether every condition held (never with no conditions).
    pub matched: bool,
    /// The positions of the conditions that held, in order.
    pub held: Vec<usize>,
    /// The share of conditions that held, in `[0, 1]`.
    pub score: f64,
}

/// `evaluate_conditions`: every condition must hold (AND), and the score is
/// the share that held. A condition that could not be evaluated did not hold.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn combine(held: &[bool]) -> Combined {
    if held.is_empty() {
        return Combined {
            matched: false,
            held: Vec::new(),
            score: 0.0,
        };
    }
    let positions: Vec<usize> = held
        .iter()
        .enumerate()
        .filter_map(|(i, &h)| h.then_some(i))
        .collect();
    Combined {
        matched: positions.len() == held.len(),
        score: positions.len() as f64 / held.len() as f64,
        held: positions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Defaults;

    impl Params for Defaults {
        type Error = ();
        fn int(&mut self, _: &'static str, default: i64) -> Result<i64, ()> {
            Ok(default)
        }
        fn float(&mut self, _: &'static str, default: f64) -> Result<f64, ()> {
            Ok(default)
        }
    }

    #[test]
    fn no_bars_never_match() {
        let bars = Bars {
            open: &[],
            high: &[],
            low: &[],
            close: &[],
            volume: &[],
        };
        let cond = Condition {
            indicator: Indicator::Rsi,
            operator: Operator::Below,
            threshold: Threshold::One(101.0),
        };
        assert_eq!(evaluate(&cond, &bars, &mut Defaults), Ok(false));
    }

    #[test]
    fn combine_counts_shares() {
        assert_eq!(combine(&[]).score, 0.0);
        let c = combine(&[true, false, true]);
        assert!(!c.matched);
        assert_eq!(c.held, vec![0, 2]);
        assert_eq!(c.score, 2.0 / 3.0);
        assert!(combine(&[true, true]).matched);
    }
}
