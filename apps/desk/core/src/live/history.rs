//! The past candles behind a live chart: which to ask the engine for, when
//! to ask again, and the answer as the chart's candles.
//!
//! A chart opens with the last fortnight's one-minute candles and two years
//! of daily ones (`GET /api/v1/prices/history`), and the streamed trades
//! carry on from them. The minute under way when the desk joined, and any
//! missed while the stream was away, are read once more a little later.

use std::collections::BTreeMap;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_feed::model::InstrumentId;
use flinttrade_view::engine::{PastCandle, PriceHistory};
use rust_decimal::prelude::ToPrimitive as _;
use time::Date;

use crate::candles::Candle;

/// The days of one-minute candles read, about ten sessions.
const MINUTE_DAYS: i64 = 14;
/// The days of daily candles read.
const DAY_DAYS: i64 = 730;
/// How long after a first answer the day's minutes are read again, for the
/// minute that was under way.
const AGAIN_AFTER: Duration = Duration::from_secs(90);
/// The wait after an ask that failed, doubled each time.
const RETRY_AFTER: Duration = Duration::from_secs(20);
/// The most asks in a row that fail before one is given up until the
/// stream starts afresh.
const MOST_TRIES: u32 = 5;

/// How long each candle is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Length {
    /// One minute.
    Minute,
    /// One day.
    Day,
}

impl Length {
    /// Both, the one a chart opens with first.
    pub const ALL: [Self; 2] = [Self::Minute, Self::Day];

    /// As the engine names it.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Minute => "1m",
            Self::Day => "1d",
        }
    }
}

/// One ask of the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// The instrument, by FlintTrade's id.
    pub id: InstrumentId,
    /// How long each candle is.
    pub length: Length,
    /// The first day.
    pub from: Date,
    /// The last day.
    pub to: Date,
}

/// What became of an ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answered {
    /// The candles came.
    Read,
    /// Not now: the source is busy or did not answer.
    Later,
    /// There are none to be had: the instrument is not known, or the
    /// source wants a sign-in.
    Never,
}

#[derive(Debug, Clone, Copy)]
struct State {
    /// When to ask next; `None` when there is no need to.
    next: Option<IstDateTime>,
    tries: u32,
    /// Whether the candles have been read since the stream last started.
    read: bool,
    /// The day the last answer was for.
    day: Option<Date>,
}

/// What has been asked for, by instrument and length.
#[derive(Debug, Default)]
pub struct Asks {
    kept: BTreeMap<(InstrumentId, Length), State>,
}

fn after(now: IstDateTime, wait: Duration) -> IstDateTime {
    IstDateTime::from_offset(now.as_offset() + wait)
}

impl Asks {
    /// The next ask due at `now` among the instruments `shown`, the
    /// minutes of every chart before the days of any.
    #[must_use]
    pub fn due(&self, shown: &[InstrumentId], now: IstDateTime) -> Option<Ask> {
        let today = now.date();
        let wanted = |id: &InstrumentId, length| {
            self.kept.get(&(id.clone(), length)).is_none_or(|state| {
                state.next.is_some_and(|next| next <= now)
                    || state.day.is_some_and(|day| day < today)
            })
        };
        Length::ALL.into_iter().find_map(|length| {
            let id = shown.iter().find(|id| wanted(id, length))?;
            let first = !self
                .kept
                .get(&(id.clone(), length))
                .is_some_and(|state| state.day == Some(today));
            let back = match length {
                Length::Minute if first => MINUTE_DAYS,
                Length::Minute => 0,
                Length::Day => DAY_DAYS,
            };
            Some(Ask {
                id: id.clone(),
                length,
                from: today
                    .checked_sub(time::Duration::days(back))
                    .unwrap_or(today),
                to: today,
            })
        })
    }

    /// Notes what became of `ask` at `now`.
    pub fn answered(&mut self, ask: &Ask, answered: Answered, now: IstDateTime) {
        let state = self
            .kept
            .entry((ask.id.clone(), ask.length))
            .or_insert(State {
                next: None,
                tries: 0,
                read: false,
                day: None,
            });
        match answered {
            Answered::Read => {
                let again = ask.length == Length::Minute && !state.read;
                *state = State {
                    next: again.then(|| after(now, AGAIN_AFTER)),
                    tries: 0,
                    read: true,
                    day: Some(ask.to),
                };
            }
            Answered::Later => {
                state.tries += 1;
                let wait = RETRY_AFTER * 2_u32.pow(state.tries.min(MOST_TRIES) - 1);
                state.next = (state.tries < MOST_TRIES).then(|| after(now, wait));
                // One given up is not asked for again because the day turned.
                if state.next.is_none() {
                    state.day = None;
                }
            }
            Answered::Never => {
                state.next = None;
                state.day = None;
            }
        }
    }

    /// The stream started, or came back: the minutes it missed are read,
    /// once now and once after the minute under way has ended.
    pub fn stream_started(&mut self, now: IstDateTime) {
        for ((_, length), state) in &mut self.kept {
            if *length == Length::Minute || !state.read {
                state.next = Some(now);
                state.tries = 0;
                state.read = false;
            }
        }
    }
}

fn float(value: Decimal) -> f64 {
    value.to_f64().unwrap_or_default()
}

/// The answer as the chart's candles, oldest first. A candle that does not
/// read, or is out of order, is left out. Prices become floats here, for
/// drawing only.
#[must_use]
pub fn candles_of(history: &PriceHistory) -> Vec<Candle> {
    let mut out: Vec<Candle> = Vec::with_capacity(history.candles.len());
    for candle in &history.candles {
        if candle.3 <= Decimal::ZERO || out.last().is_some_and(|last| last.time >= candle.0) {
            continue;
        }
        out.push(Candle::from(candle));
    }
    out
}

impl From<&PastCandle> for Candle {
    fn from(candle: &PastCandle) -> Self {
        let PastCandle(time, open, high, low, close, volume, _) = candle;
        Self {
            time: *time,
            open: float(*open),
            high: float(*high),
            low: float(*low),
            close: float(*close),
            volume: volume.to_u64().unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Month, Time};

    fn at(day: u8, h: u8, m: u8, s: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, day).expect("day"),
            Time::from_hms(h, m, s).expect("time"),
        )
    }

    fn id(text: &str) -> InstrumentId {
        text.parse().expect("id")
    }

    #[test]
    fn a_chart_asks_for_a_fortnight_of_minutes_and_two_years_of_days() {
        let mut asks = Asks::default();
        let shown = [id("NFO:49229"), id("NSE:INE154A01025")];
        let now = at(29, 10, 0, 30);
        let mut order = Vec::new();
        while let Some(ask) = asks.due(&shown, now) {
            order.push((ask.id.to_string(), ask.length, ask.from));
            asks.answered(&ask, Answered::Read, now);
        }
        let day = |y, m, d| Date::from_calendar_date(y, m, d).expect("day");
        let fortnight = day(2026, Month::December, 15);
        let years = day(2024, Month::December, 29);
        assert_eq!(
            order,
            [
                ("NFO:49229".to_owned(), Length::Minute, fortnight),
                ("NSE:INE154A01025".to_owned(), Length::Minute, fortnight),
                ("NFO:49229".to_owned(), Length::Day, years),
                ("NSE:INE154A01025".to_owned(), Length::Day, years),
            ]
        );
        // The minute that was under way, once, from today only.
        assert_eq!(asks.due(&shown, at(29, 10, 1, 59)), None);
        let again = asks.due(&shown, at(29, 10, 2, 0)).expect("again");
        assert_eq!((again.length, again.from), (Length::Minute, now.date()));
        asks.answered(&again, Answered::Read, at(29, 10, 2, 0));
        let other = asks.due(&shown[..1], at(29, 15, 0, 0));
        assert_eq!(other, None);
        // The next day, all of it.
        let next = asks.due(&shown, at(30, 9, 0, 0)).expect("next day");
        assert_eq!(next.from, day(2026, Month::December, 16));
    }

    #[test]
    fn a_failed_ask_waits_longer_each_time_and_is_then_given_up() {
        let mut asks = Asks::default();
        let shown = [id("NFO:49229")];
        let mut now = at(29, 10, 0, 0);
        let mut waits = Vec::new();
        for _ in 0..5 {
            let ask = asks.due(&shown, now).expect("due");
            assert_eq!(ask.length, Length::Minute);
            asks.answered(&ask, Answered::Later, now);
            let from = now;
            // The days are not held up by it.
            let days = |ask: &Ask| ask.length == Length::Day;
            assert!(asks.due(&shown, now).as_ref().is_some_and(days));
            for _ in 0..400 {
                now = after(now, Duration::from_secs(1));
                if !asks.due(&shown, now).as_ref().is_some_and(days) {
                    break;
                }
            }
            waits.push((now.as_offset() - from.as_offset()).whole_seconds());
        }
        assert_eq!(waits, [20, 40, 80, 160, 400]);
        // A stream that comes back starts over; so does nothing else.
        asks.stream_started(now);
        assert_eq!(
            asks.due(&shown, now).map(|ask| ask.length),
            Some(Length::Minute)
        );
    }

    #[test]
    fn an_instrument_with_no_past_is_asked_for_once() {
        let mut asks = Asks::default();
        let shown = [id("NFO:49229")];
        let now = at(29, 10, 0, 0);
        for _ in Length::ALL {
            let ask = asks.due(&shown, now).expect("due");
            asks.answered(&ask, Answered::Never, now);
        }
        assert_eq!(asks.due(&shown, at(30, 10, 0, 0)), None);
    }

    #[test]
    fn the_answer_reads_as_candles() {
        let text = r#"{"instrument":"NFO:49229","candles":[
            ["2026-12-24T10:05:00+05:30","7.4","7.5","7.35","7.43","20","0"],
            ["2026-12-24T10:05:00+05:30","1","1","1","1","1","0"],
            ["2026-12-24T10:06:00+05:30","7.43","7.43","0","7.4","5","0"],
            ["2026-12-24T10:07:00+05:30","7.4","7.6","7.4","7.6","65","130"]]}"#;
        let history: PriceHistory = serde_json::from_str(text).expect("history");
        let candles = candles_of(&history);
        assert_eq!(candles.len(), 2);
        assert_eq!(
            candles[0],
            Candle {
                time: at(24, 10, 5, 0),
                open: 7.4,
                high: 7.5,
                low: 7.35,
                close: 7.43,
                volume: 20,
            }
        );
        assert_eq!(candles[1].time, at(24, 10, 7, 0));
    }
}
