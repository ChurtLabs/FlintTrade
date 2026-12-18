//! The historical-data maths: what `flinttrade_historical` decides about
//! history once a broker or a store has handed it over.
//!
//! - [`intervals`]: the interval choices a broker's declared capability
//!   gives, and those several brokers share.
//! - [`chunks`]: a download's plan (its canonical interval and date chunks)
//!   and the combining of chunk results.
//! - [`expiry`]: reading expiry text, the nearest, weekly and monthly
//!   expiries, futures symbols and the continuous-futures roll plan.
//! - [`normalise`]: the bar normaliser, over any host's values.
//! - [`aggregate`]: grouping bars into a larger interval and merging each
//!   group.
//! - [`manifest`]: the history publication's merge of several sources.
//! - [`watchlist`]: the download watchlist's keys, its routes' reading of a
//!   request and the download plan.
//! - [`jobs`]: download job ids, progress, the time-remaining estimate and
//!   the disk-space checks.
//! - [`tracker`]: the expiry tracker's spellings of an expiry and its
//!   snapshot rate limiter.
//! - [`contracts`]: the master contracts' checksum and staleness.
//! - [`cache`]: the OHLCV cache's TTL, freshness and incremental start.
//!
//! Like the rest of the crate this does no input or output: the broker
//! calls, the stores and the clock stay with the caller, and dates arrive as
//! arguments. Results answer as today's Python did, faults included, so
//! dates follow Python's `date` (years 1 to 9999) and its overflow errors.
//! Faults are codes; their wording stays with the caller.

pub mod aggregate;
pub mod cache;
pub mod chunks;
pub mod contracts;
pub mod expiry;
pub mod intervals;
pub mod jobs;
pub mod manifest;
pub mod normalise;
pub mod pynum;
pub mod tracker;
pub mod watchlist;

use time::{Date, Duration, Month};

/// A date sum that leaves Python's `date` range, or a day count past
/// `timedelta`'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateFault {
    /// `OverflowError: date value out of range`.
    OutOfRange,
    /// `OverflowError` building `timedelta(days=n)` with `|n|` over
    /// 999 999 999; the day count.
    TooManyDays(i64),
}

/// The largest day count Python's `timedelta` holds.
pub const MAX_TIMEDELTA_DAYS: i64 = 999_999_999;

/// `date.min`, 0001-01-01.
#[must_use]
pub fn date_min() -> Date {
    Date::from_calendar_date(1, Month::January, 1).unwrap_or(Date::MIN)
}

/// `date.max`, 9999-12-31.
#[must_use]
pub fn date_max() -> Date {
    Date::from_calendar_date(9999, Month::December, 31).unwrap_or(Date::MAX)
}

/// `day + timedelta(days=days)` as Python computes it.
///
/// # Errors
///
/// [`DateFault::TooManyDays`] when `timedelta` cannot hold `days`,
/// [`DateFault::OutOfRange`] when the sum leaves years 1 to 9999.
pub fn add_days(day: Date, days: i64) -> Result<Date, DateFault> {
    if days.unsigned_abs() > MAX_TIMEDELTA_DAYS.unsigned_abs() {
        return Err(DateFault::TooManyDays(days));
    }
    day.checked_add(Duration::days(days))
        .filter(|sum| (date_min()..=date_max()).contains(sum))
        .ok_or(DateFault::OutOfRange)
}

/// Whether `day` is one Python's `date` can hold.
#[must_use]
pub fn in_python_range(day: Date) -> bool {
    (date_min()..=date_max()).contains(&day)
}
