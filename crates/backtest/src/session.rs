//! Indian market session tracker.
//!
//! Tracks intraday session boundaries, pre-market, post-market and squareoff
//! windows over caller-given minutes, using nanosecond-precision Unix
//! timestamps with a fixed IST offset (UTC+5:30), taken from
//! `flinttrade_core::ist::IST`. The venue presets take their order-entry
//! hours from `flinttrade_core::session`, and the NSE cash phase is
//! `flinttrade_core::session::nse_cash_phase`; the engine keeps no session
//! clock of its own.
//!
//! # Example
//! ```
//! use flinttrade_backtest::session::{SessionConfig, SessionTracker};
//!
//! let mut tracker = SessionTracker::new(SessionConfig::nse_equity());
//!
//! // 2024-01-15 09:15:00 IST = 2024-01-15 03:45:00 UTC = 1705290300 seconds since epoch
//! let ts_ns: i64 = 1705290300_i64 * 1_000_000_000;
//! let state = tracker.update(0, ts_ns, 100.0, 101.0, 99.0, 100.5, None, None);
//! assert!(state.is_market_hours);
//! ```

use flinttrade_core::session::{CashPhase, Venue, standard_hours};
use time::{Date, Month, Time};

// ---------------------------------------------------------------------------
// IST offset: UTC+5:30 = 19800 seconds
// ---------------------------------------------------------------------------
const IST_OFFSET_SECS: i64 = flinttrade_core::ist::IST.whole_seconds() as i64;

/// 1 January 1970 as a Julian day.
const UNIX_EPOCH_JULIAN: i32 = 2_440_588;

/// Minutes past midnight of a clock time.
fn minutes_of(time: Time) -> u32 {
    u32::from(time.hour()) * 60 + u32::from(time.minute())
}

/// A venue's order-entry hours (open, close) from `flinttrade_core`, in
/// minutes past IST midnight.
fn gate_minutes(venue: Venue) -> (u32, u32) {
    let (open, close) = venue
        .gate_hours()
        .expect("NSE, MCX and CDS have order-entry hours");
    (minutes_of(open), minutes_of(close))
}

// ---------------------------------------------------------------------------
// SessionConfig
// ---------------------------------------------------------------------------

/// Market session configuration.
///
/// Defaults to NSE equity hours. Continuous ends 15:15 on CAS names
/// (as of Aug 2026); `market_close_minutes` remains 15:30 for the CAS
/// book / non-CAS CTS close. Squareoff defaults to 15:25.
#[derive(Clone, Debug)]
pub struct SessionConfig {
    /// Market open in minutes from midnight (IST). NSE = 9*60+15 = 555.
    pub market_open_minutes: u32,
    /// Market close in minutes from midnight (IST). NSE cash book / non-CAS
    /// CTS = 15:30; green "open" UI must use [`nse_cash_phase_on`], not this flat close.
    pub market_close_minutes: u32,
    /// Pre-market start in minutes from midnight. NSE = 9*60 = 540.
    pub pre_market_start_minutes: u32,
    /// Post-market end in minutes from midnight. NSE post-close ends 16:00.
    pub post_market_end_minutes: u32,
    /// Minutes before close at which squareoff is triggered. Default = 5.
    pub squareoff_buffer_minutes: u32,
    /// The venue whose close depends on the date, for a preset that follows
    /// it.
    dated: Option<Venue>,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self::nse_equity()
    }
}

impl SessionConfig {
    pub fn new(
        market_open_minutes: u32,
        market_close_minutes: u32,
        pre_market_start_minutes: u32,
        post_market_end_minutes: u32,
        squareoff_buffer_minutes: u32,
    ) -> Self {
        Self {
            market_open_minutes,
            market_close_minutes,
            pre_market_start_minutes,
            post_market_end_minutes,
            squareoff_buffer_minutes,
            dated: None,
        }
    }

    /// NSE equity: open and close are NSE's order-entry hours in
    /// `flinttrade_core` (09:15–15:30), with pre-market from 09:00,
    /// post-close to 16:00 and squareoff 5 minutes before the close (15:25).
    /// The close is flat on every date; the dated closes and the scheduler's
    /// square-off are in `flinttrade_core::session`.
    pub fn nse_equity() -> Self {
        let (open, close) = gate_minutes(Venue::Nse);
        Self {
            market_open_minutes: open,
            market_close_minutes: close,
            pre_market_start_minutes: 9 * 60,
            post_market_end_minutes: 16 * 60,
            squareoff_buffer_minutes: 5,
            dated: None,
        }
    }

    /// MCX commodity: MCX's order-entry hours in `flinttrade_core`
    /// (09:00–23:30), squareoff at 23:25. On the winter dates when MCX closes
    /// at 23:55, [`SessionTracker`] moves the close, the squareoff and the
    /// post-market end with it.
    pub fn mcx_commodity() -> Self {
        let (open, close) = gate_minutes(Venue::Mcx);
        Self {
            market_open_minutes: open,
            market_close_minutes: close,
            pre_market_start_minutes: 8 * 60 + 45,
            post_market_end_minutes: 23 * 60 + 45,
            squareoff_buffer_minutes: 5,
            dated: Some(Venue::Mcx),
        }
    }

    /// CDS currency derivatives: CDS's order-entry hours in
    /// `flinttrade_core` (09:00–17:00).
    pub fn cds_currency() -> Self {
        let (open, close) = gate_minutes(Venue::Cds);
        Self {
            market_open_minutes: open,
            market_close_minutes: close,
            pre_market_start_minutes: 8 * 60 + 45,
            post_market_end_minutes: 17 * 60 + 15,
            squareoff_buffer_minutes: 5,
            dated: None,
        }
    }

    /// These hours as they stand on an IST day, counted from 1 January 1970.
    fn on_day(&self, day: i64) -> Self {
        let mut hours = self.clone();
        let close = self.dated.and_then(|venue| {
            let day = i32::try_from(day).ok()?.checked_add(UNIX_EPOCH_JULIAN)?;
            standard_hours(venue, Date::from_julian_day(day).ok()?)
        });
        if let Some((_, close)) = close {
            let later = minutes_of(close).saturating_sub(hours.market_close_minutes);
            hours.market_close_minutes += later;
            hours.post_market_end_minutes += later;
        }
        hours
    }

    /// Squareoff time in minutes from midnight.
    #[inline]
    pub fn squareoff_minutes(&self) -> u32 {
        self.market_close_minutes
            .saturating_sub(self.squareoff_buffer_minutes)
    }
}

// ---------------------------------------------------------------------------
// SessionState — snapshot returned per update
// ---------------------------------------------------------------------------

/// Per-bar session state snapshot.
#[derive(Clone, Debug, Default)]
pub struct SessionState {
    /// True on the first bar of a new session.
    pub session_open: bool,
    /// True when market closes (last bar of a session).
    pub session_close: bool,
    /// True while within regular market hours.
    pub is_market_hours: bool,
    /// True during pre-market window.
    pub is_pre_market: bool,
    /// True during post-market window.
    pub is_post_market: bool,
    /// True on the first bar that crosses the squareoff threshold.
    pub squareoff_triggered: bool,
    /// Intraday high tracked since session open.
    pub session_high: f64,
    /// Intraday low tracked since session open.
    pub session_low: f64,
    /// First price of the session.
    pub session_open_price: f64,
}

// ---------------------------------------------------------------------------
// SessionTracker
// ---------------------------------------------------------------------------

/// Stateful session tracker for Indian market hours.
///
/// Feed each bar's timestamp and OHLC through `update()`. The returned
/// `SessionState` reflects whether the bar falls within market hours,
/// pre-market, post-market, or triggers squareoff.
///
/// All timestamps are Unix epoch **nanoseconds**.
///
/// # Example
/// ```
/// use flinttrade_backtest::session::{SessionConfig, SessionTracker};
///
/// let mut tracker = SessionTracker::new(SessionConfig::nse_equity());
/// // 2024-01-15 09:15:00 IST = 2024-01-15 03:45:00 UTC = 1705290300 seconds since epoch
/// let ts_ns = 1705290300_i64 * 1_000_000_000;
/// let state = tracker.update(0, ts_ns, 19500.0, 19520.0, 19490.0, 19510.0, None, None);
/// assert!(state.is_market_hours);
/// assert!(state.session_open);
/// ```
#[derive(Debug)]
pub struct SessionTracker {
    config: SessionConfig,
    /// IST day index (local epoch-days) of the current session.
    current_day: i64,
    /// Session high (reset each day).
    session_high: f64,
    /// Session low (reset each day).
    session_low: f64,
    /// First price of the session.
    session_open_price: f64,
    /// Whether squareoff was already triggered today.
    squareoff_triggered_today: bool,
    /// Whether we are inside market hours for the current bar.
    in_session: bool,
}

impl SessionTracker {
    pub fn new(config: SessionConfig) -> Self {
        Self {
            config,
            current_day: -1,
            session_high: f64::NEG_INFINITY,
            session_low: f64::INFINITY,
            session_open_price: 0.0,
            squareoff_triggered_today: false,
            in_session: false,
        }
    }

    /// Process one bar and return the current `SessionState`.
    ///
    /// Args:
    ///     idx: Bar index (for bookkeeping; not used internally).
    ///     timestamp_ns: Unix nanosecond timestamp of the bar.
    ///     open/high/low/close: OHLC prices used for session high/low tracking.
    ///     prev_timestamp_ns: Preceding bar's timestamp (optional).
    ///     next_timestamp_ns: Following bar's timestamp (optional, used to
    ///                        detect session end on the last intraday bar).
    #[allow(
        clippy::too_many_arguments,
        reason = "preserve the established Rust and Python bar-update API"
    )]
    pub fn update(
        &mut self,
        idx: usize,
        timestamp_ns: i64,
        open: f64,
        high: f64,
        low: f64,
        close: f64,
        prev_timestamp_ns: Option<i64>,
        next_timestamp_ns: Option<i64>,
    ) -> SessionState {
        let _ = (idx, close); // idx and close accepted for API compatibility

        let (day, minutes_from_midnight) = Self::to_ist_components(timestamp_ns);
        let hours = self.config.on_day(day);

        let is_market = minutes_from_midnight >= hours.market_open_minutes
            && minutes_from_midnight < hours.market_close_minutes;

        let is_pre = minutes_from_midnight >= hours.pre_market_start_minutes
            && minutes_from_midnight < hours.market_open_minutes;

        // Post-market: from market close until post_market_end
        let is_post = minutes_from_midnight >= hours.market_close_minutes
            && minutes_from_midnight < hours.post_market_end_minutes;

        // Detect new session: different calendar day OR same day but crossed open threshold
        let session_open = if day != self.current_day {
            // New date — session starts if we are in market hours
            if is_market {
                self.reset_session(day, open);
                true
            } else {
                // Out of market hours on a new day — reset tracking but don't open session
                if !self.in_session {
                    self.current_day = day;
                }
                false
            }
        } else if let Some(prev_ts) = prev_timestamp_ns {
            let (_, prev_min) = Self::to_ist_components(prev_ts);
            let was_pre_or_before = prev_min < hours.market_open_minutes;
            if was_pre_or_before && is_market && !self.in_session {
                self.reset_session(day, open);
                true
            } else {
                false
            }
        } else if is_market && !self.in_session {
            // Very first bar
            self.reset_session(day, open);
            true
        } else {
            false
        };

        // Track intraday high/low only while in session
        if self.in_session {
            if high > self.session_high {
                self.session_high = high;
            }
            if low < self.session_low {
                self.session_low = low;
            }
        }

        // Squareoff check
        let squareoff_triggered = if is_market && minutes_from_midnight >= hours.squareoff_minutes()
        {
            if !self.squareoff_triggered_today {
                self.squareoff_triggered_today = true;
                true
            } else {
                false
            }
        } else {
            false
        };

        // Detect session close:
        // - Current bar is past market close, OR
        // - Next bar exists and is on a different day or outside market hours.
        // NOTE: When next_timestamp_ns is None we cannot determine if this is
        //       the last bar, so we do NOT close the session eagerly. Callers
        //       that need end-of-data close should pass a synthetic out-of-hours
        //       next timestamp or use force-close logic in their own loop.
        let session_close = if self.in_session && !is_market {
            // Bar itself is already past market close
            self.in_session = false;
            true
        } else if self.in_session && is_market {
            // Close only if the next bar is provably outside this session
            let next_outside_session = match next_timestamp_ns {
                None => false, // unknown — don't close
                Some(nts) => {
                    let (nday, nmin) = Self::to_ist_components(nts);
                    let next_in_session = nday == day
                        && nmin >= hours.market_open_minutes
                        && nmin < hours.market_close_minutes;
                    !next_in_session
                }
            };
            if next_outside_session {
                self.in_session = false;
                true
            } else {
                false
            }
        } else {
            false
        };

        // Snapshot with safe fallbacks for non-session bars
        let (sh, sl, sop) = if self.session_high == f64::NEG_INFINITY {
            (0.0, 0.0, 0.0)
        } else {
            (self.session_high, self.session_low, self.session_open_price)
        };

        SessionState {
            session_open,
            session_close,
            is_market_hours: is_market,
            is_pre_market: is_pre,
            is_post_market: is_post,
            squareoff_triggered,
            session_high: sh,
            session_low: sl,
            session_open_price: sop,
        }
    }

    /// Whether currently inside a session.
    pub fn in_session(&self) -> bool {
        self.in_session
    }

    /// Current session high (0.0 if no session started).
    pub fn session_high(&self) -> f64 {
        if self.session_high == f64::NEG_INFINITY {
            0.0
        } else {
            self.session_high
        }
    }

    /// Current session low (0.0 if no session started).
    pub fn session_low(&self) -> f64 {
        if self.session_low == f64::INFINITY {
            0.0
        } else {
            self.session_low
        }
    }

    /// First price of the current session.
    pub fn session_open_price(&self) -> f64 {
        self.session_open_price
    }

    /// Convert nanosecond timestamp to (IST day index, minutes from midnight).
    fn to_ist_components(timestamp_ns: i64) -> (i64, u32) {
        let ts_secs = timestamp_ns / 1_000_000_000;
        let local_secs = ts_secs + IST_OFFSET_SECS;
        let day = local_secs.div_euclid(86400);
        let time_in_day = local_secs.rem_euclid(86400) as u32;
        let minutes = time_in_day / 60;
        (day, minutes)
    }

    fn reset_session(&mut self, day: i64, open_price: f64) {
        self.current_day = day;
        self.session_high = open_price;
        self.session_low = open_price;
        self.session_open_price = open_price;
        self.in_session = true;
        self.squareoff_triggered_today = false;
    }
}

/// FROZEN NSE cash phase for 3 Aug 2026, before the 7 Dec 2026 revision.
///
/// This is not the live session clock. It always answers as 3 Aug 2026:
/// Continuous 09:15–15:15, CAS 15:15–15:35, Matching 15:35–15:50,
/// Post-close 15:50–16:00. Never treat 15:20 as Closed or as green Continuous.
/// Production code must call [`nse_cash_phase_on`] with the session date.
/// No production path imports this function.
pub fn nse_cash_phase(minutes_from_midnight: u32) -> &'static str {
    nse_cash_phase_on(minutes_from_midnight, 2026, 8, 3)
}

/// NSE cash phase for a calendar date: `flinttrade_core::session::nse_cash_phase`
/// through a thin adapter that keeps this engine's answers where the core
/// differs and no signed-off register row says otherwise (docs/RUST.md):
///
/// - The core's reference-price minute (`cas-reference`, 15:30–15:31 from
///   7 Dec 2026) reads `cas`, as the engine's clock always has.
/// - The date is three numbers, as before. A triple that is not a date
///   (month 13, day 0, 30 February) is read as the nearest date in the same
///   order, so it falls on the same side of every dated change as the
///   numbers compare: a month past 12 is 31 December, day 0 the first of the
///   month, a day past the month's end its last day.
///
/// Dates before 7 Dec 2026 keep the August 2026 windows. From 7 Dec 2026
/// (NSE/CMTR/77355) continuous trading runs until 15:30, the closing
/// auction is 15:30–15:40, and order matching is 15:40–15:45. The
/// 15:45–15:50 interval is the transition, not matching. From 7 Sep 2026
/// 09:00–09:15 is the pre-open (`pre-open`, `pre-open-matching`,
/// `pre-open-buffer`), which the engine used to read as `closed` (register:
/// pre-open phases modelled from 7 Sep 2026, signed off 13 Dec 2026).
pub fn nse_cash_phase_on(
    minutes_from_midnight: u32,
    year: i32,
    month: u32,
    day: u32,
) -> &'static str {
    match flinttrade_core::session::nse_cash_phase(
        minutes_from_midnight,
        session_date(year, month, day),
    ) {
        CashPhase::CasReference => CashPhase::Cas.code(),
        phase => phase.code(),
    }
}

/// The date `year-month-day`, or for numbers that are not a date the
/// nearest date in the same lexicographic order (see [`nse_cash_phase_on`]).
fn session_date(year: i32, month: u32, day: u32) -> Date {
    let year = year.clamp(Date::MIN.year(), Date::MAX.year());
    let (month, day) = match month {
        0 => (Month::January, 1),
        1 => (Month::January, day),
        2 => (Month::February, day),
        3 => (Month::March, day),
        4 => (Month::April, day),
        5 => (Month::May, day),
        6 => (Month::June, day),
        7 => (Month::July, day),
        8 => (Month::August, day),
        9 => (Month::September, day),
        10 => (Month::October, day),
        11 => (Month::November, day),
        12 => (Month::December, day),
        _ => (Month::December, 31),
    };
    let day = u8::try_from(day)
        .unwrap_or(u8::MAX)
        .clamp(1, month.length(year));
    Date::from_calendar_date(year, month, day).expect("a day within the month")
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a nanosecond timestamp for a given UTC time, then apply IST offset
    /// so the local time equals the requested IST hour/minute.
    ///
    /// We use 2024-01-15 as a base date.
    fn make_ts_ns(ist_hour: u32, ist_minute: u32) -> i64 {
        // Seconds since 1970-01-01 at 00:00 UTC for 2024-01-15
        // 2024-01-15: days since epoch = 54 years approx, use a known value.
        // 2024-01-15 00:00:00 UTC = 1705276800
        let midnight_utc: i64 = 1_705_276_800;
        let ist_secs = ist_hour as i64 * 3600 + ist_minute as i64 * 60;
        // IST = UTC + 5:30 → UTC = IST - 5:30
        let utc_secs = midnight_utc + ist_secs - IST_OFFSET_SECS;
        utc_secs * 1_000_000_000
    }

    #[test]
    fn test_session_opens_at_market_open() {
        let mut tracker = SessionTracker::new(SessionConfig::nse_equity());
        let ts = make_ts_ns(9, 15);
        let state = tracker.update(0, ts, 100.0, 101.0, 99.0, 100.5, None, None);
        assert!(state.is_market_hours, "9:15 IST should be market hours");
        assert!(
            state.session_open,
            "First market bar should open the session"
        );
        assert!(!state.is_pre_market);
    }

    #[test]
    fn test_pre_market_detection() {
        let mut tracker = SessionTracker::new(SessionConfig::nse_equity());
        let ts = make_ts_ns(9, 5); // 09:05 IST
        let state = tracker.update(0, ts, 100.0, 100.5, 99.5, 100.0, None, None);
        assert!(state.is_pre_market, "09:05 should be pre-market");
        assert!(!state.is_market_hours);
    }

    #[test]
    fn test_squareoff_triggers_once() {
        let mut tracker = SessionTracker::new(SessionConfig::nse_equity());

        // Open the session first
        let ts_open = make_ts_ns(9, 15);
        tracker.update(0, ts_open, 100.0, 101.0, 99.0, 100.5, None, None);

        // 15:25 — squareoff threshold (930 - 5 = 925 minutes)
        let ts_sq = make_ts_ns(15, 25);
        let state1 = tracker.update(1, ts_sq, 100.0, 100.5, 99.5, 100.2, Some(ts_open), None);
        assert!(
            state1.squareoff_triggered,
            "First bar at squareoff time should trigger"
        );

        // Second bar at 15:26 — should NOT trigger again
        let ts_sq2 = make_ts_ns(15, 26);
        let state2 = tracker.update(2, ts_sq2, 100.2, 100.3, 99.8, 100.1, Some(ts_sq), None);
        assert!(
            !state2.squareoff_triggered,
            "Squareoff should only trigger once"
        );
    }

    #[test]
    fn test_session_high_low_tracking() {
        let mut tracker = SessionTracker::new(SessionConfig::nse_equity());

        let ts1 = make_ts_ns(9, 15);
        tracker.update(0, ts1, 100.0, 105.0, 95.0, 102.0, None, None);

        let ts2 = make_ts_ns(9, 30);
        tracker.update(1, ts2, 102.0, 110.0, 100.0, 108.0, Some(ts1), None);

        assert_eq!(tracker.session_high(), 110.0);
        assert_eq!(tracker.session_low(), 95.0);
    }

    #[test]
    fn test_mcx_session_config() {
        let cfg = SessionConfig::mcx_commodity();
        assert_eq!(cfg.market_open_minutes, 9 * 60);
        assert_eq!(cfg.market_close_minutes, 23 * 60 + 30);
        assert_eq!(cfg.squareoff_minutes(), 23 * 60 + 25);
    }

    #[test]
    fn test_after_hours_not_market() {
        let mut tracker = SessionTracker::new(SessionConfig::nse_equity());
        // 15:35 IST — Matching (CAS clock). Book close is 15:30 so this is
        // not continuous market hours; post-close window runs to 16:00.
        let ts = make_ts_ns(15, 35);
        let state = tracker.update(0, ts, 100.0, 100.5, 99.5, 100.2, None, None);
        assert!(
            !state.is_market_hours,
            "15:35 should not be continuous hours"
        );
        assert!(!state.is_pre_market, "15:35 should not be pre-market");
        assert!(state.is_post_market, "15:35 is after the 15:30 book close");
        assert_eq!(nse_cash_phase(15 * 60 + 35), "matching");

        // 16:00 IST — after post-close
        let ts2 = make_ts_ns(16, 0);
        let mut tracker2 = SessionTracker::new(SessionConfig::nse_equity());
        let state2 = tracker2.update(0, ts2, 100.0, 100.5, 99.5, 100.2, None, None);
        assert!(!state2.is_market_hours);
        assert!(!state2.is_pre_market);
        assert!(
            !state2.is_post_market,
            "16:00 should be after post-close window"
        );
        assert_eq!(nse_cash_phase(16 * 60), "closed");
    }

    #[test]
    fn test_nse_cash_phase_cas_honesty() {
        assert_eq!(nse_cash_phase(10 * 60), "continuous");
        assert_eq!(nse_cash_phase(15 * 60 + 14), "continuous");
        assert_eq!(nse_cash_phase(15 * 60 + 15), "cas");
        assert_eq!(nse_cash_phase(15 * 60 + 30), "cas");
        assert_eq!(nse_cash_phase(15 * 60 + 35), "matching");
        assert_eq!(nse_cash_phase(15 * 60 + 50), "post-close");
        assert_eq!(nse_cash_phase(16 * 60), "closed");
        assert_ne!(nse_cash_phase(15 * 60 + 20), "closed");
        assert_ne!(nse_cash_phase(15 * 60 + 20), "continuous");
    }

    #[test]
    fn test_nse_cash_phase_revision_boundary() {
        assert_eq!(nse_cash_phase_on(15 * 60 + 20, 2026, 12, 6), "cas");
        assert_eq!(nse_cash_phase_on(15 * 60 + 20, 2026, 12, 7), "continuous");
        assert_eq!(nse_cash_phase_on(15 * 60 + 30, 2026, 12, 7), "cas");
        assert_eq!(nse_cash_phase_on(15 * 60 + 40, 2026, 12, 7), "matching");
        assert_eq!(nse_cash_phase_on(15 * 60 + 44, 2026, 12, 7), "matching");
        assert_eq!(nse_cash_phase_on(15 * 60 + 45, 2026, 12, 7), "transition");
        assert_eq!(nse_cash_phase_on(15 * 60 + 50, 2026, 12, 7), "post-close");
    }

    #[test]
    fn test_nse_cash_phase_pre_open_from_sep_7() {
        assert_eq!(nse_cash_phase_on(9 * 60 + 5, 2026, 9, 6), "closed");
        assert_eq!(nse_cash_phase_on(9 * 60 + 5, 2026, 9, 7), "pre-open");
        assert_eq!(
            nse_cash_phase_on(9 * 60 + 10, 2026, 9, 7),
            "pre-open-matching"
        );
        assert_eq!(
            nse_cash_phase_on(9 * 60 + 12, 2026, 9, 7),
            "pre-open-buffer"
        );
        assert_eq!(nse_cash_phase(9 * 60 + 5), "closed");
    }

    #[test]
    fn test_numbers_that_are_not_dates_keep_their_order() {
        assert_eq!(nse_cash_phase_on(15 * 60 + 20, 2026, 13, 1), "continuous");
        assert_eq!(nse_cash_phase_on(15 * 60 + 20, 2026, 12, 40), "continuous");
        assert_eq!(nse_cash_phase_on(15 * 60 + 20, 2026, 12, 0), "cas");
        assert_eq!(nse_cash_phase_on(15 * 60 + 20, 2026, 0, 5), "cas");
        assert_eq!(
            session_date(2026, 2, 30),
            time::macros::date!(2026 - 02 - 28)
        );
        assert_eq!(
            session_date(2026, 13, 1),
            time::macros::date!(2026 - 12 - 31)
        );
        assert_eq!(
            session_date(2026, 0, 9),
            time::macros::date!(2026 - 01 - 01)
        );
    }

    /// One tracker over both sides of the winter change: MCX closes at 23:55
    /// from 2 November 2026.
    #[test]
    fn mcx_closes_later_in_winter() {
        let mut tracker = SessionTracker::new(SessionConfig::mcx_commodity());
        let mut at = |date: Date, hour: u8, minute: u8| {
            let time = Time::from_hms(hour, minute, 0).expect("time");
            let stamp = date
                .with_time(time)
                .assume_offset(flinttrade_core::ist::IST);
            let ns = i64::try_from(stamp.unix_timestamp_nanos()).expect("in range");
            tracker.update(0, ns, 100.0, 100.0, 100.0, 100.0, None, None)
        };
        let day = |month, day| Date::from_calendar_date(2026, month, day).expect("date");
        let october = day(Month::October, 30);
        assert!(at(october, 23, 25).squareoff_triggered);
        assert!(at(october, 23, 35).is_post_market);
        let november = day(Month::November, 2);
        let evening = at(november, 23, 35);
        assert!(evening.is_market_hours && !evening.squareoff_triggered);
        assert!(at(november, 23, 50).squareoff_triggered);
        assert!(at(november, 23, 55).is_post_market);
    }

    #[test]
    fn test_presets_read_core_order_entry_hours() {
        assert_eq!(gate_minutes(Venue::Nse), (9 * 60 + 15, 15 * 60 + 30));
        assert_eq!(gate_minutes(Venue::Mcx), (9 * 60, 23 * 60 + 30));
        assert_eq!(gate_minutes(Venue::Cds), (9 * 60, 17 * 60));
    }
}
