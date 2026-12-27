//! The exchange calendar: holidays, calendar sessions, and the runner's
//! session windows built on them.

use std::collections::{BTreeMap, BTreeSet};

use time::{Date, Duration, Time};

use super::decision::{is_weekend as weekend, session_decision};
use super::hours::{Contract, Instrument, commodity_close};
use super::special::{SpecialSession, builtin_special_sessions, special_session};
use super::venue::{Venue, hm};
use super::{CAS_REVISION, at_clock, shift};
use crate::ist::IstDateTime;

/// A calendar session cannot run past midnight for longer than this.
const MAX_CROSS_MIDNIGHT: Duration = Duration::hours(12);

/// CDS pairs that trade until 19:30.
const CDS_CROSS_CURRENCIES: &[&str] = &["EURUSD", "GBPUSD", "USDJPY"];

/// A session a calendar row opens on one date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarSession {
    /// The venue, as the calendar files it ([`Venue::calendar_venue`]).
    pub venue: Venue,
    /// Opening time, IST.
    pub start: Time,
    /// Closing time, IST; earlier than `start` means the next morning.
    pub end: Time,
    /// Symbol prefixes it is limited to, upper case; empty means all.
    pub symbols: Vec<String>,
}

impl CalendarSession {
    fn matches(&self, symbol: Option<&str>) -> bool {
        if self.symbols.is_empty() {
            return true;
        }
        let candidate = symbol.unwrap_or_default().trim().to_uppercase();
        !candidate.is_empty()
            && self
                .symbols
                .iter()
                .any(|prefix| candidate.starts_with(prefix.as_str()))
    }
}

/// What a calendar says about one date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalendarDay {
    /// Every venue is closed, apart from the sessions listed.
    pub closed_all: bool,
    /// Venues closed that day.
    pub closed: BTreeSet<Venue>,
    /// Sessions open that day.
    pub sessions: Vec<CalendarSession>,
}

/// The special sessions and the exchange calendar the session rules consult.
///
/// [`Calendar::default`] has FlintTrade's built-in special sessions and no
/// holidays. A loader fills in the exchange's holiday rows with
/// [`Calendar::close`], [`Calendar::close_all`], [`Calendar::open_session`]
/// and [`Calendar::add_holiday`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Calendar {
    specials: Vec<SpecialSession>,
    days: BTreeMap<Date, CalendarDay>,
    holidays: BTreeSet<Date>,
}

impl Default for Calendar {
    fn default() -> Self {
        Self::with_specials(builtin_special_sessions())
    }
}

impl Calendar {
    /// A calendar with these special sessions and no holidays.
    #[must_use]
    pub fn with_specials(specials: Vec<SpecialSession>) -> Self {
        Self {
            specials,
            days: BTreeMap::new(),
            holidays: BTreeSet::new(),
        }
    }

    /// The special sessions, in the order they are consulted.
    #[must_use]
    pub fn specials(&self) -> &[SpecialSession] {
        &self.specials
    }

    /// Registers another special session, consulted after the others.
    pub fn add_special(&mut self, session: SpecialSession) {
        self.specials.push(session);
    }

    /// Closes every venue on `on`, apart from sessions a row opens.
    pub fn close_all(&mut self, on: Date) {
        self.days.entry(on).or_default().closed_all = true;
    }

    /// Closes `venue` on `on`.
    pub fn close(&mut self, on: Date, venue: Venue) {
        self.days
            .entry(on)
            .or_default()
            .closed
            .insert(venue.calendar_venue());
    }

    /// Records that a calendar row exists for `on` (for example a
    /// settlement holiday), which stops the plain holiday list applying.
    pub fn note_day(&mut self, on: Date) {
        self.days.entry(on).or_default();
    }

    /// Opens a session for `venue` on `on`.
    ///
    /// A session that ends when it starts, or runs past midnight for longer
    /// than 12 hours, is not a session: the venue is closed that day instead.
    pub fn open_session(
        &mut self,
        on: Date,
        venue: Venue,
        start: Time,
        end: Time,
        symbols: &[&str],
    ) {
        let venue = venue.calendar_venue();
        let overnight = end < start && Duration::DAY - (start - end) > MAX_CROSS_MIDNIGHT;
        let day = self.days.entry(on).or_default();
        if end == start || overnight {
            day.closed.insert(venue);
            return;
        }
        let mut symbols: Vec<String> = symbols
            .iter()
            .map(|symbol| symbol.trim().to_uppercase())
            .filter(|symbol| !symbol.is_empty())
            .collect();
        symbols.sort();
        symbols.dedup();
        let session = CalendarSession {
            venue,
            start,
            end,
            symbols,
        };
        if !day.sessions.contains(&session) {
            day.sessions.push(session);
        }
    }

    /// Adds a date to the plain holiday list, which closes every venue on a
    /// date that has no calendar row.
    pub fn add_holiday(&mut self, on: Date) {
        self.holidays.insert(on);
    }

    /// A venue's (open, close) on `on` after holidays, calendar sessions and
    /// special sessions, or `None` when it does not trade that day.
    ///
    /// - A calendar session for the venue that matches the symbol wins
    ///   (the earliest, when several match).
    /// - A date closed for every venue or for this one, or with only
    ///   sessions for other symbols, is closed. With no calendar row, a date
    ///   on the plain holiday list is closed.
    /// - A weekend opens only for a special session with a published
    ///   pre-open.
    /// - A weekday special session for the venue gives its own open and
    ///   close, as order admission does.
    /// - CDS cross-currency pairs close at 19:30.
    /// - An MCX contract and an NCO non-agri one close at the date's own
    ///   close for the class ([`commodity_close`]).
    /// - NFO and BFO close as [`session_decision`] does at noon that day,
    ///   and do not trade when it has no close.
    ///
    /// Otherwise the open and close are the runner's.
    #[must_use]
    pub fn market_session(
        &self,
        venue: Venue,
        on: Date,
        instrument: &Instrument<'_>,
    ) -> Option<(Time, Time)> {
        let schedule = venue.runner_schedule();
        if schedule.always_open {
            return Some((schedule.open, schedule.close));
        }
        let key = venue.calendar_venue();
        if let Some(day) = self.days.get(&on) {
            let mut sessions = day.sessions.iter().filter(|s| s.venue == key).peekable();
            let any_for_venue = sessions.peek().is_some();
            if let Some(session) = sessions
                .filter(|s| s.matches(instrument.symbol))
                .min_by_key(|s| s.start)
            {
                return Some((session.start, session.end));
            }
            if day.closed_all || day.closed.contains(&key) || any_for_venue {
                return None;
            }
        } else if self.holidays.contains(&on) {
            return None;
        }

        if weekend(on) {
            let special = special_session(&self.specials, on, Some(key))?;
            special.pre_open?;
            return Some((special.open, special.close));
        }
        let special = special_session(&self.specials, on, Some(venue));
        let open = special.map_or(schedule.open, |special| special.open);
        let mut close = schedule.close;
        if let Some(special) = special {
            close = special.close;
        } else if venue == Venue::Cds && is_cross_currency(instrument.symbol) {
            close = hm(19, 30);
        } else if let Some(class_close) = commodity_close(venue, on, instrument.contract) {
            close = class_close;
        }
        if venue.is_equity_derivatives() {
            let noon = at_clock(on, hm(12, 0));
            close = session_decision(self, venue, noon, instrument, true)
                .order_close?
                .time();
        }
        Some((open, close))
    }

    /// Whether `venue` has a session on `on` for this instrument.
    #[must_use]
    pub fn is_trading_day(&self, venue: Venue, on: Date, instrument: &Instrument<'_>) -> bool {
        self.market_session(venue, on, instrument).is_some()
    }

    /// The session on `on` as instants, a close before the open falling on
    /// the next day.
    fn session_instants(
        &self,
        venue: Venue,
        on: Date,
        instrument: &Instrument<'_>,
    ) -> Option<(IstDateTime, IstDateTime)> {
        let (open, close) = self.market_session(venue, on, instrument)?;
        let opens = at_clock(on, open);
        let mut closes = at_clock(on, close);
        if close < open {
            closes = shift(closes, Duration::days(1));
        }
        Some((opens, closes))
    }

    /// The session (today's or yesterday's) that `at` falls inside.
    ///
    /// The close is inclusive, except for NFO and BFO from 7 Dec 2026 outside
    /// a special session, when the published close is the first instant
    /// orders are refused.
    fn active_window(
        &self,
        venue: Venue,
        at: IstDateTime,
        instrument: &Instrument<'_>,
    ) -> Option<(IstDateTime, IstDateTime)> {
        [0, -1].into_iter().find_map(|offset| {
            let on = at.date().checked_add(Duration::days(offset))?;
            let (opens, closes) = self.session_instants(venue, on, instrument)?;
            let exclusive = venue.is_equity_derivatives()
                && on >= CAS_REVISION
                && special_session(&self.specials, on, Some(venue)).is_none();
            let before_close = if exclusive { at < closes } else { at <= closes };
            (opens <= at && before_close).then_some((opens, closes))
        })
    }

    /// Whether the runner's session (exits and square-off included) is
    /// running at `at`. Always true for a venue open around the clock.
    #[must_use]
    pub fn session_active(
        &self,
        venue: Venue,
        at: IstDateTime,
        instrument: &Instrument<'_>,
    ) -> bool {
        venue.runner_schedule().always_open || self.active_window(venue, at, instrument).is_some()
    }

    /// Time left until the intraday square-off, zero once it has passed, or
    /// `None` outside a session and for venues open around the clock.
    ///
    /// The window is read for an exit with no expiry calendar.
    #[must_use]
    pub fn time_to_square_off(
        &self,
        venue: Venue,
        at: IstDateTime,
        symbol: Option<&str>,
        contract: Contract,
    ) -> Option<Duration> {
        let schedule = venue.runner_schedule();
        if schedule.always_open {
            return None;
        }
        let exit = Instrument {
            symbol,
            contract,
            expiry_calendar: None,
            risk_increasing: false,
            pre_open: false,
        };
        let (_, closes) = self.active_window(venue, at, &exit)?;
        let remaining = shift(closes, -schedule.square_off_lead()).as_offset() - at.as_offset();
        Some(remaining.max(Duration::ZERO))
    }

    /// Whether `at` is at or past the intraday square-off of the session it
    /// falls in. Read for an exit; false outside a session, for venues open
    /// around the clock, and when the decision has no square-off.
    #[must_use]
    pub fn should_square_off(
        &self,
        venue: Venue,
        at: IstDateTime,
        instrument: &Instrument<'_>,
    ) -> bool {
        let schedule = venue.runner_schedule();
        if schedule.always_open {
            return false;
        }
        let exit = Instrument {
            risk_increasing: false,
            ..*instrument
        };
        if session_decision(self, venue, at, &exit, true)
            .square_off
            .is_none()
        {
            return false;
        }
        self.active_window(venue, at, &exit)
            .is_some_and(|(_, closes)| at >= shift(closes, -schedule.square_off_lead()))
    }

    /// Sessions from the day before `at` to 30 days after, read for an exit.
    fn upcoming(
        &self,
        venue: Venue,
        at: IstDateTime,
        instrument: &Instrument<'_>,
    ) -> impl Iterator<Item = (IstDateTime, IstDateTime)> {
        let exit = Instrument {
            risk_increasing: false,
            ..*instrument
        };
        (-1..=30).filter_map(move |offset| {
            let on = at.date().checked_add(Duration::days(offset))?;
            self.session_instants(venue, on, &exit)
        })
    }

    /// The next session open strictly after `at`, looking 30 days ahead.
    /// `None` for venues open around the clock.
    #[must_use]
    pub fn next_open(
        &self,
        venue: Venue,
        at: IstDateTime,
        instrument: &Instrument<'_>,
    ) -> Option<IstDateTime> {
        if venue.runner_schedule().always_open {
            return None;
        }
        self.upcoming(venue, at, instrument)
            .map(|(opens, _)| opens)
            .find(|&opens| opens > at)
    }

    /// The next session close strictly after `at` (the current session's
    /// close while one is running), looking 30 days ahead. `None` for venues
    /// open around the clock.
    #[must_use]
    pub fn next_close(
        &self,
        venue: Venue,
        at: IstDateTime,
        instrument: &Instrument<'_>,
    ) -> Option<IstDateTime> {
        if venue.runner_schedule().always_open {
            return None;
        }
        self.upcoming(venue, at, instrument)
            .map(|(_, closes)| closes)
            .find(|&closes| closes > at)
    }
}

fn is_cross_currency(symbol: Option<&str>) -> bool {
    let value = symbol.unwrap_or_default().trim().to_uppercase();
    CDS_CROSS_CURRENCIES
        .iter()
        .any(|pair| value.starts_with(pair))
}
