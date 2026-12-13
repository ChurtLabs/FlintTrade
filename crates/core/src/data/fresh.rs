//! Staleness: one rule for ticks, quotes and bars.
//!
//! An observation's age is a reference moment minus the time the exchange
//! stamped on it. It is **stale** when that age is more than the limit, and
//! **from the future** when the exchange time is more than
//! [`MAX_CLOCK_SKEW`] after the reference, because the exchange's clock and
//! this computer's can differ by a few seconds around an NTP correction.
//! Both ends are inclusive: an age exactly at the limit, or exactly the skew
//! ahead, still passes.
//!
//! The reference is always an argument: when a tick is recorded it is the
//! moment the tick was received, and when data is shown as live it is
//! "now". Nothing here reads the clock.
//!
//! Bars are labelled by their open, a grid time rather than a clock reading,
//! so [`check_bar_ready`] measures their age from the open and allows no
//! skew: a bar that opens after "now" is from the future, and one that has
//! not reached its end is incomplete.

use time::Duration;

use super::fault_enum;
use super::time::BarInterval;
use crate::ist::IstDateTime;

fault_enum! {
    /// Why an observation is not fresh enough to use.
    AgeFault, "age_fault" {
        /// No exchange time came with it. The receive time is never used in
        /// its place.
        NoExchangeTime => "no_exchange_time",
        /// Its exchange time is ahead of the reference by more than the
        /// allowed clock skew (for a bar, its open is after "now").
        Future => "future",
        /// A bar that has not reached its end.
        Incomplete => "incomplete",
        /// Older than the limit allows.
        Stale => "stale",
    }
}

/// How far an exchange's clock may run ahead of the local clock.
pub const MAX_CLOCK_SKEW: Duration = Duration::seconds(5);

/// The oldest a tick may be, measured from when it was received, and still
/// be recorded.
pub const TICK_MAX_AGE: Duration = Duration::minutes(5);

/// The oldest the newest tick may be, measured from "now", for an
/// instrument's data to count as live.
pub const LIVE_MAX_AGE: Duration = Duration::minutes(2);

/// The one staleness rule: `event` is the exchange time, `reference` the
/// moment it is judged at.
///
/// # Errors
///
/// [`AgeFault::Future`] when `event` is more than [`MAX_CLOCK_SKEW`] after
/// `reference`; [`AgeFault::Stale`] when `reference - event` exceeds
/// `max_age`.
pub fn check_age(
    event: IstDateTime,
    reference: IstDateTime,
    max_age: Duration,
) -> Result<(), AgeFault> {
    let age = reference.as_offset() - event.as_offset();
    if age < -MAX_CLOCK_SKEW {
        Err(AgeFault::Future)
    } else if age > max_age {
        Err(AgeFault::Stale)
    } else {
        Ok(())
    }
}

/// A tick's two times.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TickTime {
    /// The time the exchange stamped on it, if the feed sent one.
    pub exchange: Option<IstDateTime>,
    /// When this computer received it.
    pub received: IstDateTime,
}

impl TickTime {
    /// Whether the tick may be recorded: [`check_tick`].
    ///
    /// # Errors
    ///
    /// As [`check_tick`].
    pub fn check(self) -> Result<(), AgeFault> {
        check_tick(self.exchange, self.received)
    }
}

/// Whether a tick may be recorded: it has an exchange time, no more than the
/// clock skew ahead of when it was received and no more than
/// [`TICK_MAX_AGE`] behind it.
///
/// # Errors
///
/// [`AgeFault::NoExchangeTime`], or as [`check_age`].
pub fn check_tick(exchange: Option<IstDateTime>, received: IstDateTime) -> Result<(), AgeFault> {
    let exchange = exchange.ok_or(AgeFault::NoExchangeTime)?;
    check_age(exchange, received, TICK_MAX_AGE)
}

/// Whether an instrument's data counts as live at `now`, given the exchange
/// time of its newest tick: within [`LIVE_MAX_AGE`].
///
/// # Errors
///
/// [`AgeFault::NoExchangeTime`] when no tick has arrived, or as
/// [`check_age`].
pub fn check_live(newest: Option<IstDateTime>, now: IstDateTime) -> Result<(), AgeFault> {
    let newest = newest.ok_or(AgeFault::NoExchangeTime)?;
    check_age(newest, now, LIVE_MAX_AGE)
}

/// The oldest a bar may be, measured from its open: two intervals and a
/// minute for intraday bars, so the newest complete bar stays usable for one
/// interval after it ends; four days and a minute for daily bars, so
/// Friday's bar still counts over a weekend.
#[must_use]
pub fn bar_max_age(interval: BarInterval) -> Duration {
    let intervals = if interval.is_daily() { 4 } else { 2 };
    interval.duration() * intervals + Duration::minutes(1)
}

/// Whether the bar that opened at `open` and ends at `end` (see
/// [`super::time::bar_end`]) can be used at `now`.
///
/// # Errors
///
/// [`AgeFault::Future`] when it opens after `now`;
/// [`AgeFault::Incomplete`] before `end`; [`AgeFault::Stale`] when
/// `now - open` exceeds [`bar_max_age`].
pub fn check_bar_ready(
    open: IstDateTime,
    end: IstDateTime,
    interval: BarInterval,
    now: IstDateTime,
) -> Result<(), AgeFault> {
    if open > now {
        return Err(AgeFault::Future);
    }
    if end > now {
        return Err(AgeFault::Incomplete);
    }
    if now.as_offset() - open.as_offset() > bar_max_age(interval) {
        return Err(AgeFault::Stale);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, time};

    #[test]
    fn limits_are_inclusive() {
        let now = IstDateTime::new(date!(2026 - 12 - 07), time!(11:00));
        let at =
            |seconds: i64| IstDateTime::from_offset(now.as_offset() - Duration::seconds(seconds));
        assert_eq!(check_live(Some(at(120)), now), Ok(()));
        assert_eq!(check_live(Some(at(121)), now), Err(AgeFault::Stale));
        assert_eq!(check_live(Some(at(-5)), now), Ok(()));
        assert_eq!(check_live(Some(at(-6)), now), Err(AgeFault::Future));
        assert_eq!(check_live(None, now), Err(AgeFault::NoExchangeTime));
        assert_eq!(check_tick(Some(at(300)), now), Ok(()));
        assert_eq!(check_tick(Some(at(301)), now), Err(AgeFault::Stale));
    }

    #[test]
    fn bar_ages() {
        assert_eq!(
            bar_max_age(BarInterval::from_code("5m").unwrap()),
            Duration::minutes(11)
        );
        assert_eq!(
            bar_max_age(BarInterval::DAY),
            Duration::days(4) + Duration::minutes(1)
        );
    }
}
