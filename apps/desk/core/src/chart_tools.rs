//! What a chart draws over its candles besides the indicators' lines:
//! pivot levels, opening gaps, candle patterns, the same instrument read
//! over several candle lengths, and a second instrument to compare with.
//! Plain sums over the chart's [`Series`]; the words are the chart screen's.

use flinttrade_core::indicators::{
    self, FoundPattern, FrameReading, Ohlc, PivotMethod, pivot_levels, read_frame,
};
use flinttrade_core::ist::IstDateTime;
use std::rc::Rc;
use time::Date;

use crate::candles::{Candle, Series};
use crate::chart_view::DAY;

/// The pivot levels one stretch of candles is drawn against: a day's on
/// candles within the day, a month's on daily ones.
#[derive(Clone, Debug, PartialEq)]
pub struct Pivots {
    /// Its first candle's place in the series.
    pub from: usize,
    /// One past its last.
    pub to: usize,
    /// Each level's short name and price, the pivot first.
    pub levels: Vec<(&'static str, f64)>,
}

/// What a stretch of candles belongs to: the day on candles within it, the
/// month on daily ones.
fn stretch(daily: bool, day: Date) -> (i32, u16) {
    if daily {
        (day.year(), u16::from(u8::from(day.month())))
    } else {
        (day.year(), day.ordinal())
    }
}

/// The runs of `candles` in one stretch: which, its first place and one past
/// its last.
fn runs<K: PartialEq>(candles: &[Candle], of: impl Fn(&Candle) -> K) -> Vec<(K, usize, usize)> {
    let mut out: Vec<(K, usize, usize)> = Vec::new();
    for (k, c) in candles.iter().enumerate() {
        let key = of(c);
        match out.last_mut() {
            Some((last, _, to)) if *last == key => *to = k + 1,
            _ => out.push((key, k, k + 1)),
        }
    }
    out
}

/// Each stretch of `days` as one candle, oldest first.
fn stretches(days: &Series, monthly: bool) -> Vec<((i32, u16), Candle)> {
    let candles = days.candles.as_slice();
    runs(candles, |c| stretch(monthly, c.time.date()))
        .into_iter()
        .map(|(key, from, to)| {
            let run = &candles[from..to];
            let whole = run[1..].iter().fold(run[0], |whole, c| Candle {
                high: whole.high.max(c.high),
                low: whole.low.min(c.low),
                close: c.close,
                volume: whole.volume + c.volume,
                ..whole
            });
            (key, whole)
        })
        .collect()
}

/// The pivot levels of each day in `series`, from the day before it in
/// `days`; on daily candles, of each month from the month before. The first
/// stretch, with nothing before it, has none.
#[must_use]
pub fn pivots(series: &Series, days: &Series, method: PivotMethod) -> Vec<Pivots> {
    let daily = series.is_daily();
    let of = |c: &Candle| stretch(daily, c.time.date());
    let sources = stretches(days, daily);
    let mut out = Vec::new();
    for (key, from, to) in runs(&series.candles, of) {
        let before = sources.partition_point(|(k, _)| *k < key);
        let Some((_, source)) = before.checked_sub(1).map(|k| &sources[k]) else {
            continue;
        };
        let (high, low, close) = (source.high, source.low, source.close);
        let Ok(found) = pivot_levels(high, low, close, Some(source.open), method) else {
            continue;
        };
        let mut levels = vec![("P", found.pivot)];
        levels.extend(["R1", "R2", "R3"].into_iter().zip(found.r));
        levels.extend(found.r4.map(|r4| ("R4", r4)));
        levels.extend(["S1", "S2", "S3"].into_iter().zip(found.s));
        levels.extend(found.s4.map(|s4| ("S4", s4)));
        out.push(Pivots { from, to, levels });
    }
    out
}

/// A day that opened away from the close before it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gap {
    /// The day's first candle, by its place in the series.
    pub from: usize,
    /// The candle that first traded back to the close, or the newest one
    /// while none has.
    pub to: usize,
    /// The close before it.
    pub close: f64,
    /// Where it opened.
    pub open: f64,
    /// When the candle that closed the gap opened.
    pub filled: Option<IstDateTime>,
}

impl Gap {
    /// How far it opened from the close, in per cent of it.
    #[must_use]
    pub fn percent(&self) -> f64 {
        (self.open - self.close) / self.close * 100.0
    }
}

/// The smallest gap shown, in per cent of the close before it.
pub const LEAST_GAP: f64 = 0.2;

/// Minutes past midnight by which a day's first candle has opened when
/// nothing is missing before it: no exchange here opens after 09:15, and the
/// first trade may come a minute later.
const OPENED_BY: u16 = 9 * 60 + 16;

/// The days of `series` that opened at least [`LEAST_GAP`] away from the
/// close before them in `days`. A day whose `minutes` begin later than the
/// opening is left out: its first price is not where it opened.
#[must_use]
pub fn gaps(series: &Series, minutes: &Series, days: &Series) -> Vec<Gap> {
    let candles = series.candles.as_slice();
    let mut out = Vec::new();
    for (day, from, _) in runs(candles, |c| c.time.date()) {
        let before = days.candles.partition_point(|c| c.time.date() < day);
        let Some(close) = before.checked_sub(1).map(|k| days.candles[k].close) else {
            continue;
        };
        let first = minutes.candles.partition_point(|c| c.time.date() < day);
        let late = |c: &Candle| {
            let at = c.time.time();
            c.time.date() == day && u16::from(at.hour()) * 60 + u16::from(at.minute()) > OPENED_BY
        };
        if minutes.candles.get(first).is_some_and(late) {
            continue;
        }
        let open = candles[from].open;
        let mut gap = Gap {
            from,
            to: candles.len() - 1,
            close,
            open,
            filled: None,
        };
        // Also refuses a close of nothing, and one that is not a number.
        if !(gap.percent().abs() >= LEAST_GAP && gap.percent().is_finite()) {
            continue;
        }
        let back = candles[from..].iter().position(|c| {
            if open > close {
                c.low <= close
            } else {
                c.high >= close
            }
        });
        if let Some(back) = back {
            gap.to = from + back;
            gap.filled = Some(candles[gap.to].time);
        }
        out.push(gap);
    }
    out
}

/// Of `gaps` but the newest day's, how many were closed on their own day,
/// and how many there were.
#[must_use]
pub fn closed_same_day(series: &Series, gaps: &[Gap]) -> (usize, usize) {
    let candles = series.candles.as_slice();
    let day = |gap: &Gap| candles.get(gap.from).map(|c| c.time.date());
    let newest = candles.last().map(|c| c.time.date());
    let past: Vec<&Gap> = gaps.iter().filter(|gap| day(gap) != newest).collect();
    let closed = past
        .iter()
        .filter(|gap| gap.filled.is_some_and(|at| Some(at.date()) == day(gap)))
        .count();
    (closed, past.len())
}

/// The patterns on the closed candles of `series`: every one but the
/// newest, which the live price still moves.
#[must_use]
pub fn patterns(series: &Series) -> Vec<FoundPattern> {
    let closed = series.candles.len().saturating_sub(1);
    let prices: Vec<Ohlc> = series.candles[..closed]
        .iter()
        .map(|c| Ohlc {
            open: c.open,
            high: c.high,
            low: c.low,
            close: c.close,
        })
        .collect();
    indicators::candle_patterns(&prices)
}

/// The candle lengths an instrument is read over, in minutes.
pub const FRAMES: [u32; 4] = [5, 15, 60, DAY];

/// What each of [`FRAMES`] says, from the closed one-minute candles of
/// `minutes` and the `days`; none where there are too few candles.
#[must_use]
pub fn frames(minutes: &Series, days: &Series) -> [Option<FrameReading>; 4] {
    let mut closed = minutes.clone();
    Rc::make_mut(&mut closed.candles).pop();
    FRAMES.map(|length| {
        let grouped = if length == DAY {
            days.clone()
        } else {
            closed.grouped(length)
        };
        let close: Vec<f64> = grouped.candles.iter().map(|c| c.close).collect();
        read_frame(&close)
    })
}

/// `other`'s close for each candle of `series`: that of its last candle to
/// open on the same day before this one ended; not a number where it has
/// none. Both have candles of one length.
#[must_use]
pub fn beside(series: &Series, other: &Series) -> Vec<f64> {
    let others = other.candles.as_slice();
    let step = series.bar_seconds.max(1);
    let mut next = 0;
    series
        .candles
        .iter()
        .map(|c| {
            let end = c.seconds() + step;
            while others.get(next).is_some_and(|o| o.seconds() < end) {
                next += 1;
            }
            next.checked_sub(1)
                .map(|k| &others[k])
                .filter(|o| o.time.date() == c.time.date())
                .map_or(f64::NAN, |o| o.close)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Time;
    use time::macros::date;

    fn at(day: Date, minute: u16) -> IstDateTime {
        let of_day = 9 * 60 + 15 + minute;
        let (hour, minute) = (of_day / 60, of_day % 60);
        IstDateTime::new(
            day,
            Time::from_hms(
                u8::try_from(hour).expect("hour"),
                u8::try_from(minute).expect("minute"),
                0,
            )
            .expect("time"),
        )
    }

    fn candle(time: IstDateTime, open: f64, high: f64, low: f64, close: f64) -> Candle {
        Candle {
            time,
            open,
            high,
            low,
            close,
            volume: 10,
        }
    }

    fn series(candles: Vec<Candle>, bar_seconds: i64) -> Series {
        Series {
            last: candles.last().map_or(0.0, |c| c.close),
            candles: Rc::new(candles),
            first_index: 7,
            bar_seconds,
        }
    }

    const MON: Date = date!(2026 - 12 - 14);
    const TUE: Date = date!(2026 - 12 - 15);

    /// Two days: Monday ranges 90 to 110 and closes at 100; Tuesday opens
    /// at 101, a gap of 1%, and trades back to 100 in its third minute.
    fn two_days() -> Series {
        series(
            vec![
                candle(at(MON, 0), 95.0, 110.0, 95.0, 105.0),
                candle(at(MON, 1), 105.0, 106.0, 90.0, 100.0),
                candle(at(TUE, 0), 101.0, 102.0, 100.8, 101.5),
                candle(at(TUE, 1), 101.5, 101.6, 100.5, 101.0),
                candle(at(TUE, 2), 101.0, 101.0, 99.5, 100.2),
                candle(at(TUE, 3), 100.2, 100.4, 100.1, 100.3),
            ],
            60,
        )
    }

    #[test]
    fn a_days_pivots_come_from_the_day_before() {
        let minutes = two_days();
        let found = pivots(&minutes, &minutes.days(&[]), PivotMethod::Standard);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].from, found[0].to), (2, 6));
        let names: Vec<_> = found[0].levels.iter().map(|l| l.0).collect();
        assert_eq!(names, ["P", "R1", "R2", "R3", "S1", "S2", "S3"]);
        // (110 + 90 + 100) / 3, then twice it less the low.
        assert_eq!(found[0].levels[..2], [("P", 100.0), ("R1", 110.0)]);
        let camarilla = pivots(&minutes, &minutes.days(&[]), PivotMethod::Camarilla);
        assert_eq!(camarilla[0].levels.len(), 9);
    }

    #[test]
    fn a_days_pivots_read_the_exchanges_own_daily_candle() {
        let minutes = two_days();
        // The exchange's close is not the last minute's.
        let monday = candle(
            IstDateTime::new(MON, Time::MIDNIGHT),
            95.0,
            110.0,
            90.0,
            103.0,
        );
        let days = minutes.days(&[monday]);
        let found = pivots(&minutes, &days, PivotMethod::Standard);
        assert_eq!(found[0].levels[0], ("P", 101.0));
    }

    #[test]
    fn on_daily_candles_a_months_pivots_come_from_the_month_before() {
        let day = |day, high: f64, low: f64, close: f64| {
            candle(
                IstDateTime::new(day, Time::MIDNIGHT),
                close,
                high,
                low,
                close,
            )
        };
        let days = series(
            vec![
                day(date!(2026 - 11 - 27), 120.0, 100.0, 110.0),
                day(date!(2026 - 11 - 30), 115.0, 90.0, 105.0),
                day(date!(2026 - 12 - 01), 106.0, 104.0, 105.0),
                day(date!(2026 - 12 - 02), 107.0, 103.0, 104.0),
            ],
            crate::candles::DAY_SECONDS,
        );
        let found = pivots(&days, &days, PivotMethod::Standard);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].from, found[0].to), (2, 4));
        assert_eq!(found[0].levels[0], ("P", 105.0));
    }

    #[test]
    fn a_gap_runs_until_a_candle_trades_back_to_the_close() {
        let minutes = two_days();
        let found = gaps(&minutes, &minutes, &minutes.days(&[]));
        assert_eq!(found.len(), 1);
        let gap = found[0];
        assert_eq!((gap.from, gap.to), (2, 4));
        assert_eq!((gap.close, gap.open), (100.0, 101.0));
        assert_eq!(gap.filled, Some(at(TUE, 2)));
        assert!((gap.percent() - 1.0).abs() < 1e-9);
        // Until then it runs on to the newest candle.
        let mut early = two_days();
        Rc::make_mut(&mut early.candles).truncate(4);
        let gap = gaps(&early, &early, &early.days(&[]))[0];
        assert_eq!((gap.to, gap.filled), (3, None));
        // A smaller one is not shown.
        let mut close = two_days();
        Rc::make_mut(&mut close.candles)[2].open = 100.1;
        assert!(gaps(&close, &close, &close.days(&[])).is_empty());
    }

    #[test]
    fn a_day_whose_opening_is_missing_has_no_gap() {
        // Prices began at 11:40: the move since yesterday is no gap.
        let mut late = two_days();
        for (k, c) in Rc::make_mut(&mut late.candles)[2..].iter_mut().enumerate() {
            c.time = at(TUE, 145 + k as u16);
        }
        let days = late.days(&[]);
        assert!(gaps(&late, &late, &days).is_empty());
        assert!(gaps(&late.grouped(15), &late, &days).is_empty());
        assert!(gaps(&days, &late, &days).is_empty());
        // The exchange's own daily candle has the day's true opening.
        let mut today = late.clone();
        Rc::make_mut(&mut today.candles).truncate(2);
        assert_eq!(gaps(&days, &today, &days).len(), 1);
    }

    #[test]
    fn gaps_closed_on_their_own_day_are_counted_without_todays() {
        let wed = date!(2026 - 12 - 16);
        let mut minutes = two_days();
        Rc::make_mut(&mut minutes.candles).push(candle(at(wed, 0), 105.0, 105.0, 104.0, 104.5));
        let found = gaps(&minutes, &minutes, &minutes.days(&[]));
        assert_eq!(found.len(), 2);
        assert_eq!(closed_same_day(&minutes, &found), (1, 1));
        let today = two_days();
        assert_eq!(
            closed_same_day(&today, &gaps(&today, &today, &today.days(&[]))),
            (0, 0)
        );
    }

    #[test]
    fn a_pattern_is_not_named_on_the_candle_still_moving() {
        let doji = |minute| candle(at(MON, minute), 100.0, 101.0, 99.0, 100.0);
        let found = patterns(&series(vec![doji(0), doji(1)], 60));
        assert_eq!(found.iter().map(|p| p.at).collect::<Vec<_>>(), [0]);
        assert!(patterns(&Series::default()).is_empty());
    }

    #[test]
    fn each_length_reads_its_own_candles_and_says_nothing_from_too_few() {
        let mut candles = Vec::new();
        for day in 0..4_i64 {
            for minute in 0..375_u16 {
                let price = 100.0 + (day * 375 + i64::from(minute)) as f64 * 0.01;
                let when = at(MON + time::Duration::days(day), minute);
                candles.push(candle(when, price, price + 0.1, price - 0.1, price));
            }
        }
        let minutes = series(candles, 60);
        let read = frames(&minutes, &minutes.days(&[]));
        let rising = Some(indicators::Direction::Rising);
        assert_eq!(read[0].expect("5m").trend, rising);
        assert_eq!(read[1].expect("15m").trend, rising);
        // Four days are 28 candles of an hour and four of a day.
        assert_eq!((read[2], read[3]), (None, None));
    }

    #[test]
    fn another_instrument_is_set_beside_by_time_within_the_day() {
        let this = two_days();
        let other = series(
            vec![
                // Its first trade of the day came a minute late.
                candle(at(MON, 1), 50.0, 50.0, 50.0, 50.0),
                candle(at(TUE, 0), 51.0, 51.0, 51.0, 51.0),
                candle(at(TUE, 2), 52.0, 52.0, 52.0, 52.0),
            ],
            60,
        );
        let found = beside(&this, &other);
        assert!(found[0].is_nan());
        assert_eq!(found[1..], [50.0, 51.0, 51.0, 52.0, 52.0]);
    }
}
