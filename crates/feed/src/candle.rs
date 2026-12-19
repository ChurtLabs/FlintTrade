//! One-minute candles from the feed's quotes.
//!
//! [`CandleBuilder`] turns live quotes into one-minute OHLCV candles per
//! instrument, in IST. A quote counts only inside its venue's session
//! on its trade date, as [`flinttrade_core::session::market_hours`] gives
//! it (a special session's hours on its day, the venue's ordinary hours
//! otherwise): from the open, up to but not including the close. The
//! minute a quote falls in is the minute of its last trade time.
//!
//! Prices are exact decimals, as decoded. Volume is worked from the
//! broker's cumulative volume traded today: each quote adds what the total grew by
//! since the one before it on the same day. The first total seen on a day
//! (from a snapshot, given to [`CandleBuilder::baseline`], or from the first
//! live quote) is only a starting point, since the minute it built up in is
//! not known. A total that falls, or a new day, starts again from the
//! total sent. Quotes at [`Detail::Last`](crate::model::Detail::Last)
//! carry no total, so their candles have no volume.
//!
//! A candle closes when a quote of a later minute arrives for its instrument, or
//! when [`CandleBuilder::close_through`] is given a moment at or after its
//! minute's end. A minute with no trade has no candle; none is made up.
//! A quote older than the candle being built is late: its price is not
//! used, and its volume, which has happened by now, joins the candle being
//! built.

use std::collections::BTreeMap;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{SpecialSession, Venue, builtin_special_sessions, market_hours};
use time::{Date, Duration, Time};

use crate::model::{InstrumentId, Quote};

/// One minute's candle for one instrument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candle {
    /// The instrument.
    pub instrument: InstrumentId,
    /// The start of the minute, IST.
    pub start: IstDateTime,
    /// The first trade's price in the minute.
    pub open: Decimal,
    /// The highest.
    pub high: Decimal,
    /// The lowest.
    pub low: Decimal,
    /// The last.
    pub close: Decimal,
    /// What traded in the minute, from the cumulative volume.
    pub volume: u64,
}

#[derive(Debug, Clone, Copy)]
struct Mark {
    day: Date,
    total: u64,
}

/// Builds one-minute candles from quotes, for every instrument at once.
#[derive(Debug, Clone)]
pub struct CandleBuilder {
    specials: Vec<SpecialSession>,
    building: BTreeMap<InstrumentId, Candle>,
    marks: BTreeMap<InstrumentId, Mark>,
}

impl Default for CandleBuilder {
    fn default() -> Self {
        Self::new(builtin_special_sessions())
    }
}

impl CandleBuilder {
    /// A builder that knows these special sessions (Muhurat and the like),
    /// besides each venue's ordinary hours.
    #[must_use]
    pub fn new(specials: Vec<SpecialSession>) -> Self {
        Self {
            specials,
            building: BTreeMap::new(),
            marks: BTreeMap::new(),
        }
    }

    /// The candle being built for `instrument`, if any.
    #[must_use]
    pub fn building(&self, instrument: &InstrumentId) -> Option<&Candle> {
        self.building.get(instrument)
    }

    /// Takes a snapshot's quote as the starting point for its instrument's
    /// volume.
    /// Its price and time are not used: a snapshot repeats a trade that may
    /// be minutes or a day old.
    pub fn baseline(&mut self, quote: &Quote) {
        if let (Some(total), Some(at)) = (quote.volume, quote.last_traded_at) {
            self.marks.insert(
                quote.instrument.clone(),
                Mark {
                    day: at.date(),
                    total,
                },
            );
        }
    }

    /// Adds a live quote. Returns the candle it closed, if any.
    pub fn push(&mut self, quote: &Quote) -> Option<Candle> {
        let at = quote.last_traded_at?;
        let added = self.volume_added(quote, at.date());
        let Some(price) = quote.last_price else {
            if let Some(candle) = self.building.get_mut(&quote.instrument) {
                candle.volume = candle.volume.saturating_add(added);
            }
            return None;
        };
        if !self.in_session(quote, at) {
            return None;
        }
        let start = minute_of(at);
        let fresh = |volume| Candle {
            instrument: quote.instrument.clone(),
            start,
            open: price,
            high: price,
            low: price,
            close: price,
            volume,
        };
        match self.building.get_mut(&quote.instrument) {
            None => {
                self.building.insert(quote.instrument.clone(), fresh(added));
                None
            }
            Some(candle) if start == candle.start => {
                candle.high = candle.high.max(price);
                candle.low = candle.low.min(price);
                candle.close = price;
                candle.volume = candle.volume.saturating_add(added);
                None
            }
            Some(candle) if start < candle.start => {
                candle.volume = candle.volume.saturating_add(added);
                None
            }
            Some(candle) => Some(std::mem::replace(candle, fresh(added))),
        }
    }

    /// Closes every candle whose minute has ended by `now`, in instrument
    /// order.
    pub fn close_through(&mut self, now: IstDateTime) -> Vec<Candle> {
        let ended: Vec<InstrumentId> = self
            .building
            .iter()
            .filter(|(_, candle)| minute_end(candle.start) <= now)
            .map(|(key, _)| key.clone())
            .collect();
        ended
            .iter()
            .filter_map(|key| self.building.remove(key))
            .collect()
    }

    /// What the quote's cumulative volume grew by since the last one on
    /// `day`, and the new mark.
    fn volume_added(&mut self, quote: &Quote, day: Date) -> u64 {
        let Some(total) = quote.volume else {
            return 0;
        };
        let before = self
            .marks
            .insert(quote.instrument.clone(), Mark { day, total });
        match before {
            Some(mark) if mark.day == day && total >= mark.total => total - mark.total,
            _ => 0,
        }
    }

    fn in_session(&self, quote: &Quote, at: IstDateTime) -> bool {
        let Ok(venue) = Venue::from_code(quote.exchange().code()) else {
            return false;
        };
        let Some((open, close)) = market_hours(&self.specials, venue, at.date()) else {
            return false;
        };
        let time = at.time();
        open <= time && time < close
    }
}

fn minute_of(at: IstDateTime) -> IstDateTime {
    let time = at.time();
    let start = Time::from_hms(time.hour(), time.minute(), 0).unwrap_or(time);
    IstDateTime::new(at.date(), start)
}

fn minute_end(start: IstDateTime) -> IstDateTime {
    IstDateTime::from_offset(start.as_offset() + Duration::MINUTE)
}
