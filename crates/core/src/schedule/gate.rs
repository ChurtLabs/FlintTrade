//! The market-hours gate a strategy's cron fire passes before it runs.
//!
//! A fire runs while the runner's session for the exchange (exits and
//! square-off included) is running, as [`Calendar::session_active`] reads
//! it for a new risk-increasing order on the job's symbol. Otherwise it is
//! skipped, with the reason the scheduler logs: an exchange it has no hours
//! for, a weekend, a holiday, or a time outside the day's session.

use time::{Date, Time, Weekday};

use super::cron::CronTrigger;
use crate::ist::IstDateTime;
use crate::session::{Calendar, Contract, Instrument, Venue};

/// Why a cron fire was skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateSkip {
    /// The exchange code is not one with hours (it must be exact).
    UnknownExchange,
    /// No session on a Saturday or Sunday.
    Weekend {
        /// The IST date.
        date: Date,
    },
    /// No session on a weekday.
    Holiday {
        /// The IST date.
        date: Date,
    },
    /// The day has a session, but not at this time.
    OutsideHours {
        /// The session's open, IST.
        open: Time,
        /// The session's close, IST (earlier than `open` past midnight).
        close: Time,
    },
}

impl GateSkip {
    /// A stable code for the reason.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::UnknownExchange => "unknown_exchange",
            Self::Weekend { .. } => "weekend",
            Self::Holiday { .. } => "holiday",
            Self::OutsideHours { .. } => "outside_hours",
        }
    }
}

/// Whether a cron fire at `at` for `exchange` (and `symbol`, if the job has
/// one) runs.
///
/// The session check reads the exchange trimmed and upper-cased, as the
/// session rules do; the skip reason calls any code that is not exactly an
/// exchange's unknown.
///
/// # Errors
///
/// The [`GateSkip`] reason when the fire is skipped.
pub fn gate(
    calendar: &Calendar,
    exchange: &str,
    symbol: Option<&str>,
    at: IstDateTime,
) -> Result<(), GateSkip> {
    let symbol = symbol.filter(|symbol| !symbol.is_empty());
    let instrument = Instrument {
        symbol,
        contract: Contract::from_canonical_symbol(symbol),
        expiry_calendar: None,
        risk_increasing: true,
        pre_open: false,
    };
    let venue = Venue::parse(exchange);
    if venue.is_some_and(|venue| calendar.session_active(venue, at, &instrument)) {
        return Ok(());
    }
    let today = at.date();
    let session = venue.and_then(|venue| calendar.market_session(venue, today, &instrument));
    if Venue::from_code(exchange).is_err() {
        return Err(GateSkip::UnknownExchange);
    }
    match session {
        None if matches!(today.weekday(), Weekday::Saturday | Weekday::Sunday) => {
            Err(GateSkip::Weekend { date: today })
        }
        None => Err(GateSkip::Holiday { date: today }),
        Some((open, close)) => Err(GateSkip::OutsideHours { open, close }),
    }
}

/// The first fire of `trigger` after `now` that the gate lets through,
/// looking at no more than `limit` fires.
#[must_use]
pub fn next_gated_fire(
    trigger: &CronTrigger,
    calendar: &Calendar,
    exchange: &str,
    symbol: Option<&str>,
    now: IstDateTime,
    limit: usize,
) -> Option<IstDateTime> {
    let mut previous = None;
    for _ in 0..limit {
        let fire = trigger.next_fire(previous, previous.unwrap_or(now))?;
        if gate(calendar, exchange, symbol, fire).is_ok() {
            return Some(fire);
        }
        previous = Some(fire);
    }
    None
}
