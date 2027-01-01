//! One instrument read over several candle lengths: which way each points,
//! and how far they agree.
//!
//! The rules are those of FlintTrade's screener
//! (`flinttrade_screener.multi_timeframe`): a length points the way its
//! 20-candle average stands against its 50-candle one. What too few candles
//! can't say stays unsaid (`None`) rather than reading as a middle value, as
//! the screener's web answer did.

use super::{ema, macd, rsi};

/// The fewest candles a length is read from.
pub const FEWEST: usize = 30;

/// Which way a length points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// The short average is over the long one.
    Rising,
    /// It is under it.
    Falling,
    /// They are equal.
    Flat,
}

/// What one candle length says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameReading {
    /// Which way its 20-candle average stands against its 50-candle one;
    /// none under 50 candles.
    pub trend: Option<Direction>,
    /// The 14-candle RSI.
    pub rsi: Option<f64>,
    /// The MACD (12, 26, 9) histogram; none under 35 candles or so.
    pub macd: Option<f64>,
    /// Whether the last close is at or over the 20-candle average.
    pub over_average: Option<bool>,
}

/// Reads the closes of one candle length; none from under [`FEWEST`].
#[must_use]
pub fn read_frame(close: &[f64]) -> Option<FrameReading> {
    if close.len() < FEWEST {
        return None;
    }
    let last = |line: Vec<f64>| line.last().copied().filter(|v| v.is_finite());
    let short = ema(close, 20).ok().and_then(last);
    let long = ema(close, 50).ok().and_then(last);
    let newest = *close.last()?;
    Some(FrameReading {
        trend: short.zip(long).map(|(short, long)| {
            if short > long {
                Direction::Rising
            } else if short < long {
                Direction::Falling
            } else {
                Direction::Flat
            }
        }),
        rsi: rsi(close, 14).ok().and_then(last),
        macd: macd(close, 12, 26, 9).ok().and_then(|(_, _, h)| last(h)),
        over_average: short.map(|short| newest >= short),
    })
}

/// How far `readings` agree: the way most of those that point one way do,
/// how many do, and how many point at all. None when none points, and
/// [`Direction::Flat`] on a tie.
#[must_use]
pub fn agreement(readings: &[FrameReading]) -> Option<(Direction, usize, usize)> {
    let count = |way| readings.iter().filter(|r| r.trend == Some(way)).count();
    let (rising, falling) = (count(Direction::Rising), count(Direction::Falling));
    let all = rising + falling;
    (all > 0).then(|| match rising.cmp(&falling) {
        std::cmp::Ordering::Greater => (Direction::Rising, rising, all),
        std::cmp::Ordering::Less => (Direction::Falling, falling, all),
        std::cmp::Ordering::Equal => (Direction::Flat, rising, all),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(count: u32, step: f64) -> Vec<f64> {
        (0..count)
            .map(|k| 100.0 + f64::from(k) * step + (f64::from(k) * 0.7).sin() * 0.3)
            .collect()
    }

    #[test]
    fn a_climb_rises_and_a_slide_falls() {
        let up = read_frame(&walk(120, 0.2)).expect("read");
        assert_eq!(up.trend, Some(Direction::Rising));
        assert_eq!(up.over_average, Some(true));
        assert!(up.rsi.expect("rsi") > 50.0);
        let down = read_frame(&walk(120, -0.2)).expect("read");
        assert_eq!(down.trend, Some(Direction::Falling));
        assert!(down.rsi.expect("rsi") < 50.0);
    }

    #[test]
    fn too_few_candles_say_nothing_rather_than_a_middle() {
        assert_eq!(read_frame(&walk(29, 0.2)), None);
        // Enough for an RSI, not for the 50-candle average or the MACD.
        let some = read_frame(&walk(32, 0.2)).expect("read");
        assert_eq!((some.trend, some.macd), (None, None));
        assert!(some.rsi.is_some() && some.over_average.is_some());
    }

    #[test]
    fn they_agree_as_far_as_most_point_one_way() {
        let of = |trend| FrameReading {
            trend,
            rsi: None,
            macd: None,
            over_average: None,
        };
        let (up, down) = (Some(Direction::Rising), Some(Direction::Falling));
        assert_eq!(agreement(&[of(None)]), None);
        assert_eq!(
            agreement(&[of(up), of(up), of(down), of(None)]),
            Some((Direction::Rising, 2, 3))
        );
        assert_eq!(
            agreement(&[of(up), of(down)]),
            Some((Direction::Flat, 1, 2))
        );
    }
}
