//! The candles a chart draws and a price as a decimal for its labels: plain
//! data, read by the chart widget and made by the market model.

use std::rc::Rc;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::en_in;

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

/// How many of the newest candles say what decimals the prices have.
const LOOKED_AT: usize = 20;
/// The most decimals a price is written with.
const FINEST: u32 = 10;

impl Series {
    /// The decimals its prices are written with: two, or four where the
    /// newest have them, as a currency's do, and as many as a coin worth
    /// a fraction of a cent is quoted with.
    #[must_use]
    pub fn price_places(&self) -> u32 {
        let newest = self.candles.iter().rev().take(LOOKED_AT);
        newest
            .flat_map(|c| [c.open, c.high, c.low, c.close])
            .chain([self.last])
            .map(|price| {
                let (four, whole) = (decimal_at(price, 4), decimal_at(price, FINEST));
                if price.abs() < 0.1 && four != whole {
                    // Four figures after the noughts.
                    let noughts = -price.abs().log10().floor();
                    whole.normalize().scale().min(noughts as u32 + 3)
                } else {
                    en_in::price_places(four)
                }
            })
            .max()
            .unwrap_or(PRICE_PLACES)
    }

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

/// The minutes from midnight a session's candles are counted from: longer
/// candles start on the cash market's opening bell, and MCX's fall on the
/// same quarter hours.
const OPENING_MINUTE: i64 = 9 * 60 + 15;

impl Series {
    /// The same prices in candles of `minutes`, each starting a whole number
    /// of `minutes` from the opening bell of its day. One minute, or a
    /// series that is not one-minute candles, comes back as it is.
    #[must_use]
    #[allow(clippy::cast_sign_loss)]
    pub fn grouped(&self, minutes: u32) -> Self {
        let step = i64::from(minutes.max(1));
        self.grouped_by(minutes, |c| {
            let at = i64::from(c.time.time().hour()) * 60 + i64::from(c.time.time().minute());
            (
                i64::from(c.time.date().to_julian_day()),
                (at - OPENING_MINUTE).div_euclid(step),
            )
        })
    }

    /// As [`Self::grouped`], for a market that never closes: each candle
    /// starts a whole number of `minutes` from midnight UTC, as crypto
    /// exchanges' own do.
    #[must_use]
    pub fn grouped_all_day(&self, minutes: u32) -> Self {
        let step = i64::from(minutes.max(1)) * 60;
        self.grouped_by(minutes, |c| (0, c.seconds().div_euclid(step)))
    }

    fn grouped_by(&self, minutes: u32, slot: impl Fn(&Candle) -> (i64, i64)) -> Self {
        if minutes <= 1 || self.bar_seconds != 60 {
            return self.clone();
        }
        let mut out: Vec<Candle> = Vec::with_capacity(self.candles.len() / minutes as usize + 2);
        let mut last = None;
        for c in self.candles.iter() {
            let now = slot(c);
            if last == Some(now)
                && let Some(open) = out.last_mut()
            {
                open.high = open.high.max(c.high);
                open.low = open.low.min(c.low);
                open.close = c.close;
                open.volume += c.volume;
            } else {
                out.push(*c);
                last = Some(now);
            }
        }
        Self {
            candles: Rc::new(out),
            first_index: self.first_index / u64::from(minutes),
            last: self.last,
            bar_seconds: i64::from(minutes) * 60,
        }
    }
}

/// Seconds in a daily candle.
pub const DAY_SECONDS: i64 = 86_400;

impl Series {
    /// Whether its candles are a day long.
    #[must_use]
    pub const fn is_daily(&self) -> bool {
        self.bar_seconds == DAY_SECONDS
    }

    /// Daily candles: `past`, then the later days of these one-minute
    /// candles, each made from its minutes.
    #[must_use]
    pub fn days(&self, past: &[Candle]) -> Self {
        let mut out = past.to_vec();
        let known = past.last().map(|c| c.time.date());
        let mut under_way = None;
        for c in self.candles.iter() {
            let day = c.time.date();
            if known.is_some_and(|known| day <= known) {
                continue;
            }
            if under_way == Some(day)
                && let Some(open) = out.last_mut()
            {
                open.high = open.high.max(c.high);
                open.low = open.low.min(c.low);
                open.close = c.close;
                open.volume += c.volume;
            } else {
                out.push(Candle {
                    time: IstDateTime::new(day, time::Time::MIDNIGHT),
                    ..*c
                });
                under_way = Some(day);
            }
        }
        Self {
            candles: Rc::new(out),
            first_index: 0,
            last: self.last,
            bar_seconds: DAY_SECONDS,
        }
    }
}

/// A float price as a decimal at `places` places.
#[must_use]
pub fn decimal_at(value: f64, places: u32) -> Decimal {
    Decimal::try_from(value)
        .unwrap_or_default()
        .round_dp(places)
}

/// A float price as a decimal at two places, for drawings and labels.
#[must_use]
pub fn decimal(value: f64) -> Decimal {
    decimal_at(value, PRICE_PLACES)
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
    fn longer_candles_start_from_the_opening_bell_and_never_cross_a_night() {
        let candle = |time, open: f64, close: f64| Candle {
            time,
            open,
            high: open.max(close) + 1.0,
            low: open.min(close) - 1.0,
            close,
            volume: 10,
        };
        let one = Series {
            candles: Rc::new(vec![
                candle(at(14, 15, 28), 1.0, 2.0),
                candle(at(14, 15, 29), 2.0, 3.0),
                candle(at(15, 9, 15), 9.0, 8.0),
                candle(at(15, 9, 19), 8.0, 12.0),
                candle(at(15, 9, 20), 12.0, 11.0),
            ]),
            first_index: 10,
            last: 11.0,
            bar_seconds: 60,
        };
        let five = one.grouped(5);
        assert_eq!(five.bar_seconds, 300);
        assert_eq!(five.last, 11.0);
        let shown: Vec<_> = five
            .candles
            .iter()
            .map(|c| (c.time, c.open, c.high, c.low, c.close, c.volume))
            .collect();
        assert_eq!(
            shown,
            vec![
                (at(14, 15, 28), 1.0, 4.0, 0.0, 3.0, 20),
                (at(15, 9, 15), 9.0, 13.0, 7.0, 12.0, 20),
                (at(15, 9, 20), 12.0, 13.0, 10.0, 11.0, 10),
            ]
        );
        assert_eq!(one.grouped(1).candles.len(), 5);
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

    #[test]
    fn a_market_that_never_closes_groups_from_midnight_utc() {
        // 05:28 to 05:31 in India is either side of midnight UTC.
        let candle = |m: u8, close: f64| Candle {
            time: at(14, 5, m),
            open: close,
            high: close,
            low: close,
            close,
            volume: 1,
        };
        let minutes = Series {
            candles: Rc::new(vec![
                candle(28, 1.0),
                candle(29, 2.0),
                candle(30, 3.0),
                candle(31, 4.0),
            ]),
            first_index: 0,
            last: 4.0,
            bar_seconds: 60,
        };
        let hours = minutes.grouped_all_day(60);
        assert_eq!(hours.candles.len(), 2);
        assert_eq!(hours.candles[1].time, at(14, 5, 30));
        assert_eq!((hours.candles[1].open, hours.candles[1].close), (3.0, 4.0));
        assert_eq!(hours.bar_seconds, 3_600);
        assert_eq!(minutes.grouped_all_day(1).candles.len(), 4);
    }

    #[test]
    fn a_currencys_candles_have_four_decimals_and_a_shares_two() {
        assert_eq!(series().price_places(), 2);
        let mut dollar = series();
        dollar.last = 93.8625;
        assert_eq!(dollar.price_places(), 4);
        // A float's own error is not a decimal.
        let mut share = series();
        share.last = 0.1 + 0.2;
        assert_eq!(share.price_places(), 2);
        // An option at its last paise stays at two.
        share.last = 0.05;
        assert_eq!(share.price_places(), 2);
        let mut coin = series();
        coin.last = 0.000_011_934_7;
        assert_eq!(coin.price_places(), 8);
    }
}
