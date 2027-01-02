//! How one scan condition reads the bars, and what is shown of a symbol that
//! matched.

use super::condition::{Condition, Indicator, Operator, Threshold};
use super::figures::{self, Macd, last};
use crate::indicators::numeric;
use crate::options::chain::num::round_to;

/// A symbol's bars as columns, oldest first, one value per bar.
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

/// A condition's settings by name, such as its period.
pub trait Params {
    /// The setting `key`: `Some(None)` when it was not given, and `None` when
    /// what was given is not a number.
    fn given(&self, key: &str) -> Option<Option<f64>>;

    /// A number of bars, at least one; `None` when what was given is not one.
    fn bars(&self, key: &str, default: usize) -> Option<usize> {
        match self.given(key)? {
            None => Some(default),
            #[allow(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "whole and in range"
            )]
            Some(given) => ((1.0..=MOST_BARS).contains(&given) && given.fract() == 0.0)
                .then_some(given as usize),
        }
    }

    /// A number; `None` when what was given is not one.
    fn number(&self, key: &str, default: f64) -> Option<f64> {
        Some(self.given(key)?.unwrap_or(default))
    }
}

/// The most bars a setting may name; no scan reads near as many.
const MOST_BARS: f64 = 1_000_000.0;

impl Threshold {
    fn one(self) -> Option<f64> {
        match self {
            Self::One(value) => Some(value),
            Self::Pair(..) => None,
        }
    }

    fn holds(self, figure: f64) -> bool {
        matches!(self, Self::Pair(low, high) if low <= figure && figure <= high)
    }
}

/// `above`, `below` and `between` against one figure.
fn compare(operator: Operator, figure: f64, threshold: Threshold) -> bool {
    match operator {
        Operator::Above => threshold.one().is_some_and(|level| figure > level),
        Operator::Below => threshold.one().is_some_and(|level| figure < level),
        Operator::Between => threshold.holds(figure),
        Operator::CrossesAbove | Operator::CrossesBelow => false,
    }
}

/// One line against another, on the last bar and the one before.
fn cross(operator: Operator, [a_before, a]: [f64; 2], [b_before, b]: [f64; 2]) -> bool {
    match operator {
        Operator::CrossesAbove => a_before <= b_before && a > b,
        Operator::CrossesBelow => a_before >= b_before && a < b,
        Operator::Above => a > b,
        Operator::Below => a < b,
        Operator::Between => false,
    }
}

/// The last value and the `count` before it.
fn last_and_before(values: &[f64], count: usize) -> Option<(f64, &[f64])> {
    let (value, before) = values.split_last()?;
    Some((*value, last(before, count)?))
}

/// The figure of each run of bars that ends just before bar `from` to just
/// before the last, those above zero.
fn history(from: usize, bars: usize, figure: impl Fn(usize) -> f64) -> Option<Vec<f64>> {
    let history: Vec<f64> = (from..bars).map(figure).filter(|v| *v > 0.0).collect();
    (!history.is_empty()).then_some(history)
}

/// Whether `condition` holds on the last bar. `None` when it cannot be
/// worked out: too few bars, or a setting that is not a number.
#[must_use]
pub fn evaluate(condition: &Condition, bars: &Bars<'_>, params: &impl Params) -> Option<bool> {
    let closes = bars.close;
    let count = closes.len();
    let last_close = *closes.last()?;
    let operator = condition.operator;
    let level = condition.threshold;
    Some(match condition.indicator {
        Indicator::Rsi => {
            let period = params.bars("period", 14)?;
            compare(operator, figures::rsi(closes, period), level)
        }
        Indicator::MacdCrossover => {
            let fast = params.bars("fast", 12)?;
            let slow = params.bars("slow", 26)?;
            let signal = params.bars("signal", 9)?;
            let Macd {
                line,
                signal,
                line_before,
                signal_before,
            } = figures::macd(closes, fast, slow, signal);
            cross(operator, [line_before, line], [signal_before, signal])
        }
        Indicator::VolumeSpike => {
            let period = params.bars("avg_period", 20)?;
            let (volume, before) = last_and_before(bars.volume, period)?;
            let average = numeric::mean(before);
            average != 0.0 && compare(operator, volume / average, level)
        }
        Indicator::EmaCross => {
            let fast = figures::ema(closes, params.bars("fast", 20)?);
            let slow = figures::ema(closes, params.bars("slow", 50)?);
            let (&[.., fast_before, fast], &[.., slow_before, slow]) =
                (fast.as_slice(), slow.as_slice())
            else {
                return None;
            };
            !(fast_before.is_nan() || slow_before.is_nan())
                && cross(operator, [fast_before, fast], [slow_before, slow])
        }
        Indicator::PriceBreakout => {
            let (_, before) = last_and_before(closes, params.bars("days", 52)?)?;
            match operator {
                Operator::Above => last_close > numeric::max(before),
                Operator::Below => last_close < numeric::min(before),
                _ => false,
            }
        }
        Indicator::BbSqueeze => {
            let period = params.bars("period", 20)?;
            let window = params.bars("squeeze_window", 120)?;
            let from = period.max(count.checked_sub(window)?);
            let history = history(from, count, |i| {
                figures::bollinger_width(&closes[..i], period)
            })?;
            let width = figures::bollinger_width(closes, period);
            let level = level.one().unwrap_or(numeric::min(&history) * 1.05);
            match operator {
                Operator::Below | Operator::CrossesBelow => width <= level,
                Operator::Above | Operator::CrossesAbove => width >= level,
                Operator::Between => false,
            }
        }
        Indicator::GapUp | Indicator::GapDown => {
            let before = *closes.get(count.checked_sub(2)?)?;
            let open = *bars.open.last()?;
            let gap = (open - before) / before * 100.0;
            let gap = if condition.indicator == Indicator::GapUp {
                gap
            } else {
                -gap
            };
            before != 0.0 && operator != Operator::Below && compare(operator, gap, level)
        }
        Indicator::AtrExpansion => {
            let period = params.bars("period", 14)?;
            let window = params.bars("avg_period", 20)?;
            let needed = period.checked_add(window)?.checked_add(1)?;
            if count < needed || bars.high.len() != count || bars.low.len() != count {
                return None;
            }
            let atr = |end: usize| {
                figures::atr(&bars.high[..end], &bars.low[..end], &closes[..end], period)
            };
            let average = numeric::mean(&history(count - window, count, atr)?);
            operator != Operator::Between && compare(operator, atr(count) / average, level)
        }
        Indicator::NearSupport | Indicator::NearResistance => {
            let (Threshold::One(near) | Threshold::Pair(near, _)) = level;
            let most = params.number("pct", 1.0)?;
            let distance = (last_close - near).abs() / near * 100.0;
            near != 0.0
                && match operator {
                    Operator::Below | Operator::Above => distance <= most,
                    Operator::Between => level.holds(distance),
                    Operator::CrossesAbove | Operator::CrossesBelow => false,
                }
        }
    })
}

/// What is shown of a symbol that matched.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    /// The last close, rounded to two places.
    pub ltp: f64,
    /// The change from the close before, in percent, rounded to two places
    /// (0 when there is no bar before or its close is zero).
    pub change_pct: f64,
}

impl Row {
    /// From a symbol's closes, oldest first; `None` when it has none.
    #[must_use]
    pub fn of(closes: &[f64]) -> Option<Self> {
        let (&ltp, before) = closes.split_last()?;
        let change = match before.last() {
            Some(&before) if before != 0.0 => (ltp - before) / before * 100.0,
            _ => 0.0,
        };
        Some(Self {
            ltp: round_to(ltp, 2),
            change_pct: round_to(change, 2),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Defaults;

    impl Params for Defaults {
        fn given(&self, _: &str) -> Option<Option<f64>> {
            Some(None)
        }
    }

    struct Given(f64);

    impl Params for Given {
        fn given(&self, _: &str) -> Option<Option<f64>> {
            Some(Some(self.0))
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
        let condition = Condition {
            indicator: Indicator::Rsi,
            operator: Operator::Below,
            threshold: Threshold::One(101.0),
        };
        assert_eq!(evaluate(&condition, &bars, &Defaults), None);
    }

    #[test]
    fn a_number_of_bars_is_whole_and_above_zero() {
        assert_eq!(Defaults.bars("period", 14), Some(14));
        assert_eq!(Given(9.0).bars("period", 14), Some(9));
        for wrong in [0.0, -3.0, 2.5, f64::NAN, f64::INFINITY, 1e9] {
            assert_eq!(Given(wrong).bars("period", 14), None, "{wrong}");
        }
    }

    #[test]
    fn a_match_shows_its_last_close_and_change() {
        let row = Row::of(&[2.5, 2.675]).expect("closes");
        assert_eq!((row.ltp, row.change_pct), (2.67, 7.0));
        assert_eq!(Row::of(&[10.0]).expect("a close").change_pct, 0.0);
        assert_eq!(Row::of(&[0.0, 10.0]).expect("closes").change_pct, 0.0);
        assert_eq!(Row::of(&[]), None);
    }
}
