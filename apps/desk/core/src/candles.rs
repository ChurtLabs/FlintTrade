//! The candles a chart draws and a price as a decimal for its labels: plain
//! data, read by the chart widget and made by the market model.

use std::rc::Rc;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;

/// Decimals on the price axis and the price tags.
pub const PRICE_PLACES: u32 = 2;

/// One candle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candle {
    /// When the candle opened.
    pub time: IstDateTime,
    /// Open price.
    pub open: f64,
    /// High price.
    pub high: f64,
    /// Low price.
    pub low: f64,
    /// Close price.
    pub close: f64,
    /// Volume in units.
    pub volume: u64,
}

impl Candle {
    /// When the candle opened, in Unix seconds.
    #[must_use]
    pub fn seconds(&self) -> i64 {
        self.time.unix_millis().div_euclid(1000)
    }
}

/// What the chart draws from: the candles in time order and the last price.
#[derive(Clone, Debug, Default)]
pub struct Series {
    /// The candles, oldest first, evenly spaced within a session.
    pub candles: Rc<Vec<Candle>>,
    /// The index of `candles[0]` counted from the first candle the source
    /// ever made, so the view stays put when old candles are dropped.
    pub first_index: u64,
    /// The last traded price.
    pub last: f64,
    /// Seconds in one candle.
    pub bar_seconds: i64,
}

impl Series {
    /// One past the newest candle's index.
    #[must_use]
    pub fn end(&self) -> f64 {
        self.first_index as f64 + self.candles.len() as f64
    }

    /// The anchor time for a (possibly fractional) candle index: the open of
    /// the nearest candle, or whole candles past either end.
    #[must_use]
    pub fn time_at(&self, index: f64) -> Option<i64> {
        let (first, last) = (self.candles.first()?, self.candles.last()?);
        let k = index.round() - self.first_index as f64;
        let last_k = (self.candles.len() - 1) as f64;
        let step = self.bar_seconds.max(1);
        Some(if k < 0.0 {
            first.seconds() + k as i64 * step
        } else if k > last_k {
            last.seconds() + (k - last_k) as i64 * step
        } else {
            self.candles[k as usize].seconds()
        })
    }

    /// The candle index for an anchor time, fractional between candles and
    /// counted in whole candles past either end.
    #[must_use]
    pub fn index_of(&self, seconds: i64) -> Option<f64> {
        let (first, last) = (self.candles.first()?, self.candles.last()?);
        let base = self.first_index as f64;
        let step = self.bar_seconds.max(1) as f64;
        if seconds <= first.seconds() {
            return Some(base - (first.seconds() - seconds) as f64 / step);
        }
        if seconds >= last.seconds() {
            let last_k = (self.candles.len() - 1) as f64;
            return Some(base + last_k + (seconds - last.seconds()) as f64 / step);
        }
        let after = self.candles.partition_point(|c| c.seconds() < seconds);
        let (a, b) = (&self.candles[after - 1], &self.candles[after]);
        let span = (b.seconds() - a.seconds()).max(1) as f64;
        let within = ((seconds - a.seconds()) as f64 / span).min(1.0);
        Some(base + (after - 1) as f64 + within)
    }
}

/// A float price as a decimal at two places, for drawings and labels.
#[must_use]
pub fn decimal(value: f64) -> Decimal {
    Decimal::try_from(value)
        .unwrap_or_default()
        .round_dp(PRICE_PLACES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, Time};

    fn at(day: u8, h: u8, m: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, day).expect("date"),
            Time::from_hms(h, m, 0).expect("time"),
        )
    }

    /// Two sessions of three one-minute candles, with a night between them.
    fn series() -> Series {
        let candle = |time| Candle {
            time,
            open: 100.0,
            high: 101.0,
            low: 99.0,
            close: 100.5,
            volume: 75,
        };
        Series {
            candles: Rc::new(vec![
                candle(at(14, 15, 27)),
                candle(at(14, 15, 28)),
                candle(at(14, 15, 29)),
                candle(at(15, 9, 15)),
                candle(at(15, 9, 16)),
                candle(at(15, 9, 17)),
            ]),
            first_index: 10,
            last: 100.5,
            bar_seconds: 60,
        }
    }

    #[test]
    fn anchors_map_between_candles_and_times() {
        let s = series();
        for index in 10..16 {
            let time = s.time_at(index as f64).expect("time");
            assert_eq!(s.index_of(time), Some(index as f64));
        }
        // Past the newest candle, whole candles run on at the bar length.
        let ahead = s.time_at(18.0).expect("time");
        assert_eq!(ahead - s.time_at(15.0).expect("time"), 180);
        assert_eq!(s.index_of(ahead), Some(18.0));
        // Before the oldest, the same backwards.
        assert_eq!(s.index_of(s.time_at(7.0).expect("time")), Some(7.0));
        // A time in the night gap falls between the session's candles.
        let night = at(15, 3, 0).unix_millis() / 1000;
        let index = s.index_of(night).expect("index");
        assert!(index > 12.0 && index < 13.0, "{index}");
        assert_eq!(Series::default().time_at(1.0), None);
    }
}
