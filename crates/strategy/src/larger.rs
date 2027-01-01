//! Larger candles, built from the strategy's own.

use flinttrade_core::codes::Exchange;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Instrument, Venue};
use time::{Date, Duration, Month, Time, Weekday};

use crate::file::CandleSize;
use crate::orders::Candle;

/// The larger candle a moment belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: IstDateTime,
    /// When it is over, where that is certain. Otherwise it is over when the
    /// next one begins.
    end: Option<IstDateTime>,
}

/// The finished candles of `size` that `candles` make up on `exchange`,
/// counted from the day's opening as [`Runner`](crate::Runner) counts its
/// larger ones.
///
/// Anything after the close is left out, and so is a last candle that may
/// not be finished. `candles` are in order, and shorter than `size`, or as
/// long.
#[must_use]
pub fn candles_of(size: CandleSize, exchange: Exchange, candles: &[Candle]) -> Vec<Candle> {
    let mut builder = Builder::new(size, exchange);
    candles
        .iter()
        .flat_map(|candle| builder.add(candle).into_iter().flatten())
        .collect()
}

/// Builds candles of one size.
#[derive(Debug, Clone)]
pub struct Builder {
    size: CandleSize,
    venue: Venue,
    calendar: Calendar,
    /// The last day asked about, and its session.
    session: Option<(Date, Time, Option<Time>)>,
    building: Option<(Span, Candle)>,
    /// Whether the candle being built is finished already.
    finished: bool,
}

impl Builder {
    pub fn new(size: CandleSize, exchange: Exchange) -> Self {
        Self {
            size,
            // Every exchange is a venue of the same name.
            venue: Venue::from_code(exchange.code()).unwrap_or(Venue::GlobalIndex),
            calendar: Calendar::default(),
            session: None,
            building: None,
            finished: false,
        }
    }

    /// Whether the candle the strategy is in is finished: its value is then
    /// the last one, not the one before.
    pub const fn is_finished(&self) -> bool {
        self.finished
    }

    /// Adds one of the strategy's candles, and gives back the larger ones it
    /// finished: one that should have ended before it, then its own.
    pub fn add(&mut self, candle: &Candle) -> [Option<Candle>; 2] {
        let span = self.span(candle.open_time);
        let mut done = [None, None];
        match &mut self.building {
            Some((known, larger)) if known.start == span.start => {
                if self.finished {
                    // It came after the close.
                    return done;
                }
                larger.high = larger.high.max(candle.high);
                larger.low = larger.low.min(candle.low);
                larger.close = candle.close;
                larger.close_time = candle.close_time;
                larger.volume += candle.volume;
            }
            building => {
                let before = building.replace((span, candle.clone()));
                done[0] = before.filter(|_| !self.finished).map(|(_, larger)| larger);
                self.finished = false;
            }
        }
        if span.end.is_some_and(|end| candle.close_time >= end) {
            self.finished = true;
            done[1] = self.building.as_ref().map(|(_, larger)| larger.clone());
        }
        done
    }

    fn span(&mut self, at: IstDateTime) -> Span {
        let date = at.date();
        let (open, close) = self.session(date);
        match self.size {
            CandleSize::Minutes(minutes) => {
                let open = IstDateTime::new(date, open);
                let size = i64::from(minutes) * 60_000;
                let count = (at.unix_millis() - open.unix_millis()).div_euclid(size);
                let moment = |count: i64| {
                    let millis = open.unix_millis() + count * size;
                    IstDateTime::from_unix_millis(millis)
                };
                let close = close.map(|close| IstDateTime::new(date, close));
                let end = moment(count + 1);
                Span {
                    start: moment(count).unwrap_or(at),
                    // The last one of a day is cut short by the close.
                    end: match (end, close) {
                        (Some(end), Some(close)) if close > at => Some(end.min(close)),
                        (end, _) => end,
                    },
                }
            }
            CandleSize::Day => Span {
                start: IstDateTime::new(date, Time::MIDNIGHT),
                end: close.map(|close| IstDateTime::new(date, close)),
            },
            CandleSize::Week => self.week(date),
            CandleSize::Months(months) => self.months(date, months),
        }
    }

    fn week(&mut self, date: Date) -> Span {
        let day = i64::from(date.weekday().number_days_from_monday());
        let always_open = self.venue.runner_schedule().always_open;
        let monday = if day > 4 && !always_open {
            date.checked_add(Duration::days(7 - day))
        } else {
            date.checked_sub(Duration::days(day))
        };
        let end = if date.weekday() == Weekday::Friday {
            let close = self.session(date).1;
            close.map(|close| IstDateTime::new(date, close))
        } else {
            None
        };
        Span {
            start: IstDateTime::new(monday.unwrap_or(date), Time::MIDNIGHT),
            end,
        }
    }

    fn months(&mut self, date: Date, months: u8) -> Span {
        let always_open = self.venue.runner_schedule().always_open;
        // The last weekday of the month `date` is in, or its last day.
        let last = |date: Date| {
            let last = date
                .replace_day(date.month().length(date.year()))
                .unwrap_or(date);
            let past_friday = last.weekday().number_days_from_monday().saturating_sub(4);
            if always_open {
                last
            } else {
                last - Duration::days(i64::from(past_friday))
            }
        };
        // As with a week, a session after the last weekday belongs to what
        // follows.
        let date_ = if date > last(date) {
            date + Duration::days(7)
        } else {
            date
        };
        let months = months.clamp(1, 12);
        let begins = (u8::from(date_.month()) - 1) / months * months + 1;
        let month = Month::try_from(begins).unwrap_or(Month::January);
        let start = Date::from_calendar_date(date_.year(), month, 1).unwrap_or(date_);
        let is_last = u8::from(date_.month()) == begins + months - 1 && date == last(date);
        let end = if is_last {
            let close = self.session(date).1;
            close.map(|close| IstDateTime::new(date, close))
        } else {
            None
        };
        Span {
            start: IstDateTime::new(start, Time::MIDNIGHT),
            end,
        }
    }

    /// When the market opens on a day, and when it closes if that is certain.
    ///
    /// Only the share and share-derivative markets close at one known time.
    /// MCX's evening close moves with the season, and currency and NSE's
    /// commodities close at different times by contract.
    fn session(&mut self, date: Date) -> (Time, Option<Time>) {
        if let Some((known, open, close)) = self.session
            && known == date
        {
            return (open, close);
        }
        let known = self
            .calendar
            .market_session(self.venue, date, &Instrument::SEGMENT);
        let certain = matches!(
            self.venue,
            Venue::Nse | Venue::Bse | Venue::Nfo | Venue::Bfo | Venue::NseIndex | Venue::BseIndex
        );
        let session = match known {
            Some((open, close)) => (open, certain.then_some(close)),
            None => (self.venue.runner_schedule().open, None),
        };
        self.session = Some((date, session.0, session.1));
        session
    }
}
