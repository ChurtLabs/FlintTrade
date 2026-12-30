//! The engine's own clock and the market calendar the Practice routes read.
//!
//! [`SystemClock`] is the computer's clock in IST, with a monotonic clock
//! for the request budgets.
//!
//! [`LoadedMarket`] is the exchange calendar from `flinttrade_core`'s
//! session rules (hours, the built-in special sessions, the NFO and BFO
//! closes) with each exchange's holidays for the year loaded into it. It
//! answers only what it can answer for sure, and reads as closed otherwise:
//!
//! - Only the NSE venues (NSE, NFO, the NSE indices), the BSE venues (BSE,
//!   BFO, the BSE indices), MCX and NSE's currency contracts (CDS) are
//!   answered, each from its own holiday list. MCX and CDS also need the
//!   sessions the list announces: on most NSE holidays MCX trades from 17:00
//!   only. Every other venue reads as closed and as no trading day, so an
//!   option market order there is refused and the MIS square-off waits. The
//!   crypto exchange (CRYPTO) has no list and never closes.
//! - A venue whose exchange has no holiday list for the year asked about
//!   reads the same way, as the Python's scheduler does before its calendar
//!   loads and after the year turns.
//! - An empty holiday list is never taken as the year's: every year has
//!   holidays, and an empty one is what a failed fetch looks like.

use std::collections::BTreeSet;
use std::sync::{PoisonError, RwLock};
use std::time::Instant;

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::session::{Calendar, Contract, Instrument, SpecialSession, Venue};
use time::Date;

use crate::live::venue_code;
use crate::{Clock, Market};

/// The computer's clock: IST wall time, and seconds since the clock was
/// made for the budgets.
#[derive(Debug, Clone, Copy)]
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    /// A clock whose monotonic seconds start now.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now(&self) -> IstDateTime {
        IstDateTime::from_offset(time::OffsetDateTime::now_utc())
    }

    fn monotonic(&self) -> Decimal {
        let micros = i64::try_from(self.origin.elapsed().as_micros()).unwrap_or(i64::MAX);
        Decimal::new(micros, 6)
    }
}

/// The exchanges whose holidays the calendar holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Exchange {
    /// NSE: NSE cash, NFO and the NSE indices.
    Nse,
    /// BSE: BSE cash, BFO and the BSE indices.
    Bse,
    /// MCX: commodities.
    Mcx,
    /// NSE's currency contracts: their holidays are the banks' too.
    Cds,
}

impl Exchange {
    /// All of them, in the order they are loaded.
    pub const ALL: [Self; 4] = [Self::Nse, Self::Bse, Self::Mcx, Self::Cds];
    /// The ones with a contract file of their own: NSE's has the currency
    /// contracts too.
    pub const FILES: [Self; 3] = [Self::Nse, Self::Bse, Self::Mcx];
    /// The two that list shares.
    pub const SHARES: [Self; 2] = [Self::Nse, Self::Bse];

    /// The code the holiday list is asked for with.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Nse => "NSE",
            Self::Bse => "BSE",
            Self::Mcx => "MCX",
            Self::Cds => "CDS",
        }
    }

    /// The exchange whose holidays `venue` keeps, if it is one this
    /// calendar answers for.
    #[must_use]
    pub const fn of(venue: Venue) -> Option<Self> {
        match venue {
            Venue::Nse | Venue::Nfo | Venue::NseIndex => Some(Self::Nse),
            Venue::Bse | Venue::Bfo | Venue::BseIndex => Some(Self::Bse),
            Venue::Mcx | Venue::McxIndex => Some(Self::Mcx),
            Venue::Cds => Some(Self::Cds),
            _ => None,
        }
    }
}

/// Why a holiday list was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadRefusal {
    /// The list was empty.
    Empty,
    /// A date in it falls outside the year it was given for.
    OutsideYear,
}

#[derive(Debug, Default)]
struct Held {
    nse: Option<(i32, Calendar)>,
    bse: Option<(i32, Calendar)>,
    mcx: Option<(i32, Calendar)>,
    cds: Option<(i32, Calendar)>,
}

impl Held {
    const fn slot(&mut self, exchange: Exchange) -> &mut Option<(i32, Calendar)> {
        match exchange {
            Exchange::Nse => &mut self.nse,
            Exchange::Bse => &mut self.bse,
            Exchange::Mcx => &mut self.mcx,
            Exchange::Cds => &mut self.cds,
        }
    }

    const fn get(&self, exchange: Exchange) -> Option<&(i32, Calendar)> {
        match exchange {
            Exchange::Nse => self.nse.as_ref(),
            Exchange::Bse => self.bse.as_ref(),
            Exchange::Mcx => self.mcx.as_ref(),
            Exchange::Cds => self.cds.as_ref(),
        }
    }
}

/// The calendar with each exchange's holidays for one year; see the module
/// docs.
#[derive(Debug, Default)]
pub struct LoadedMarket {
    held: RwLock<Held>,
}

impl LoadedMarket {
    /// A calendar with no holiday list: every venue reads as closed.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes `holidays` as `exchange`'s for `year`, replacing what was held.
    ///
    /// # Errors
    ///
    /// [`LoadRefusal`] for an empty list or a date in another year; what
    /// was held for the exchange is then dropped, so a failed refresh
    /// never leaves an older list standing.
    pub fn load(
        &self,
        exchange: Exchange,
        year: i32,
        holidays: &BTreeSet<Date>,
    ) -> Result<(), LoadRefusal> {
        self.load_with(exchange, year, holidays, &[])
    }

    /// [`Self::load`], with the sessions the exchange announced for its own
    /// venues.
    ///
    /// # Errors
    ///
    /// As [`Self::load`].
    pub fn load_with(
        &self,
        exchange: Exchange,
        year: i32,
        holidays: &BTreeSet<Date>,
        announced: &[SpecialSession],
    ) -> Result<(), LoadRefusal> {
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        let refusal = if holidays.is_empty() {
            Some(LoadRefusal::Empty)
        } else if holidays.iter().any(|day| day.year() != year) {
            Some(LoadRefusal::OutsideYear)
        } else {
            None
        };
        if let Some(refusal) = refusal {
            *held.slot(exchange) = None;
            return Err(refusal);
        }
        let mut calendar = Calendar::default();
        for day in holidays {
            calendar.add_holiday(*day);
        }
        for session in announced {
            calendar.add_special(session.clone());
        }
        *held.slot(exchange) = Some((year, calendar));
        Ok(())
    }

    /// Drops `exchange`'s list: its venues read as closed until the next
    /// load.
    pub fn forget(&self, exchange: Exchange) {
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        *held.slot(exchange) = None;
    }

    /// The year `exchange`'s list is held for.
    #[must_use]
    pub fn year(&self, exchange: Exchange) -> Option<i32> {
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        held.get(exchange).map(|(year, _)| *year)
    }

    /// The calendar of the venue `code` for the day `on`; `None` while its
    /// holidays for that year are not held. Delta Exchange has none to hold:
    /// it never closes.
    #[must_use]
    pub fn calendar(&self, code: &str, on: Date) -> Option<Calendar> {
        if Venue::parse(venue_code(code.trim())) == Some(Venue::Delta) {
            return Some(Calendar::default());
        }
        self.with(code, on, |calendar, _| calendar.clone())
    }

    fn with<T>(&self, code: &str, on: Date, ask: impl FnOnce(&Calendar, Venue) -> T) -> Option<T> {
        let venue = Venue::parse(venue_code(code.trim()))?;
        if venue == Venue::Delta {
            return Some(ask(&Calendar::default(), venue));
        }
        let exchange = Exchange::of(venue)?;
        let held = self.held.read().unwrap_or_else(PoisonError::into_inner);
        let (year, calendar) = held.get(exchange)?;
        (*year == on.year()).then(|| ask(calendar, venue))
    }
}

impl Market for LoadedMarket {
    fn session_open(&self, exchange: &str, symbol: &str, at: IstDateTime) -> bool {
        let symbol = symbol.trim();
        let instrument = Instrument {
            symbol: (!symbol.is_empty()).then_some(symbol),
            contract: Contract::from_canonical_symbol((!symbol.is_empty()).then_some(symbol)),
            expiry_calendar: None,
            risk_increasing: true,
            pre_open: false,
        };
        self.with(exchange, at.date(), |calendar, venue| {
            calendar.session_active(venue, at, &instrument)
        })
        .unwrap_or(false)
    }

    fn trading_day(&self, exchange: &str, on: Date) -> Option<bool> {
        self.with(exchange, on, |calendar, venue| {
            calendar.is_trading_day(venue, on, &Instrument::SEGMENT)
        })
    }
}

#[cfg(test)]
mod tests {
    use time::macros::{date, datetime};

    use super::*;

    fn at(moment: time::PrimitiveDateTime) -> IstDateTime {
        IstDateTime::from_offset(moment.assume_offset(time::macros::offset!(+5:30)))
    }

    fn loaded() -> LoadedMarket {
        let market = LoadedMarket::new();
        let nse = BTreeSet::from([date!(2026 - 12 - 25), date!(2026 - 10 - 20)]);
        market.load(Exchange::Nse, 2026, &nse).expect("nse");
        market
    }

    #[test]
    fn nothing_loaded_reads_as_closed_and_unknown() {
        let market = LoadedMarket::new();
        let noon = at(datetime!(2026-12-22 12:00));
        assert!(!market.session_open("NFO", "NIFTY29DEC2625950CE", noon));
        assert_eq!(market.trading_day("NSE", date!(2026 - 12 - 22)), None);
    }

    #[test]
    fn a_loaded_year_answers_sessions_holidays_and_weekends() {
        let market = loaded();
        let noon = at(datetime!(2026-12-22 12:00));
        assert!(market.session_open("NFO", "NIFTY29DEC2625950CE", noon));
        assert!(market.session_open("nse", "RELIANCE", noon));
        assert!(!market.session_open(
            "NFO",
            "NIFTY29DEC2625950CE",
            at(datetime!(2026-12-22 08:00))
        ));
        assert!(!market.session_open(
            "NFO",
            "NIFTY29DEC2625950CE",
            at(datetime!(2026-12-25 12:00))
        ));
        assert_eq!(market.trading_day("NFO", date!(2026 - 12 - 22)), Some(true));
        assert_eq!(
            market.trading_day("NFO", date!(2026 - 12 - 25)),
            Some(false)
        );
        assert_eq!(
            market.trading_day("NSE", date!(2026 - 12 - 26)),
            Some(false)
        );
    }

    #[test]
    fn delta_exchange_needs_no_holiday_list_for_a_live_check() {
        let market = LoadedMarket::new();
        let sunday = date!(2026 - 12 - 27);
        for code in ["CRYPTO", "crypto", "DELTA"] {
            let calendar = market.calendar(code, sunday);
            assert_eq!(calendar, Some(Calendar::default()), "{code}");
        }
        assert_eq!(market.calendar("NSE", sunday), None);
        assert!(market.session_open("CRYPTO", "BTCUSD", at(datetime!(2026-12-27 03:00))));
        assert_eq!(market.trading_day("CRYPTO", sunday), Some(true));
    }

    #[test]
    fn another_year_another_exchange_or_venue_reads_as_closed() {
        let market = loaded();
        assert!(!market.session_open(
            "NFO",
            "NIFTY26JAN2726000CE",
            at(datetime!(2027-01-05 12:00))
        ));
        assert_eq!(market.trading_day("NFO", date!(2027 - 01 - 05)), None);
        assert!(!market.session_open(
            "BFO",
            "SENSEX24DEC2680000CE",
            at(datetime!(2026-12-22 12:00))
        ));
        assert_eq!(market.trading_day("BSE", date!(2026 - 12 - 22)), None);
        for venue in ["BCD", "NCO", "NOPE", ""] {
            assert!(
                !market.session_open(venue, "X", at(datetime!(2026-12-22 12:00))),
                "{venue}"
            );
            assert_eq!(
                market.trading_day(venue, date!(2026 - 12 - 22)),
                None,
                "{venue}"
            );
        }
    }

    #[test]
    fn mcx_trades_into_the_night_and_only_the_evening_of_a_share_holiday() {
        let market = LoadedMarket::new();
        assert_eq!(market.trading_day("MCX", date!(2026 - 12 - 22)), None);
        let evening = SpecialSession {
            date: date!(2026 - 11 - 24),
            kind: flinttrade_core::session::SpecialKind::Announced,
            open: time::macros::time!(17:00),
            close: time::macros::time!(23:55),
            venues: vec![Venue::Mcx],
            pre_open: None,
        };
        let closed = BTreeSet::from([date!(2026 - 12 - 25)]);
        market
            .load_with(Exchange::Mcx, 2026, &closed, &[evening])
            .expect("mcx");
        let open = |moment| market.session_open("MCX", "CRUDEOIL18JAN27FUT", at(moment));
        assert!(open(datetime!(2026-12-22 23:50)));
        assert!(!open(datetime!(2026-12-22 08:59)));
        assert!(!open(datetime!(2026-12-25 18:00)));
        assert!(!open(datetime!(2026-11-24 12:00)));
        assert!(open(datetime!(2026-11-24 18:00)));
        assert_eq!(market.trading_day("MCX", date!(2026 - 11 - 24)), Some(true));
    }

    #[test]
    fn an_empty_or_misdated_list_is_refused_and_drops_the_old_one() {
        let market = loaded();
        assert_eq!(
            market.load(Exchange::Nse, 2026, &BTreeSet::new()),
            Err(LoadRefusal::Empty)
        );
        assert_eq!(market.year(Exchange::Nse), None);
        let market = loaded();
        assert_eq!(
            market.load(
                Exchange::Nse,
                2026,
                &BTreeSet::from([date!(2027 - 01 - 26)])
            ),
            Err(LoadRefusal::OutsideYear)
        );
        assert_eq!(market.trading_day("NSE", date!(2026 - 12 - 22)), None);
        let market = loaded();
        market.forget(Exchange::Nse);
        assert_eq!(market.year(Exchange::Nse), None);
    }

    #[test]
    fn the_system_clock_is_ist_and_monotonic() {
        let clock = SystemClock::new();
        let first = clock.monotonic();
        let second = clock.monotonic();
        assert!(second >= first);
        let now = clock.now();
        assert_eq!(now.as_offset().offset(), time::macros::offset!(+5:30));
    }
}
