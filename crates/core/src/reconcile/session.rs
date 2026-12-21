//! When a broker session ends: the gateway's daily expiry rules.
//!
//! FlintTrade runs no logout job of its own. Each broker ends its trading
//! session daily and the gateway records when, so a stale session is treated
//! as gone rather than tried:
//!
//! - Groww and INDmoney sessions end at the next 06:00 IST reset of the
//!   broker's dashboard ([`next_daily_reset`]).
//! - An Upstox daily token is booked for 24 hours from login
//!   ([`UPSTOX_SESSION_SECONDS`]); Upstox itself ends it about 03:30 IST the
//!   next day, and a fresh login is then needed (no refresh token).
//! - A session is renewed once it is within its broker's leeway of the end
//!   ([`is_expiring_soon`]; 60 seconds unless the broker says otherwise).
//! - The registry calls a session connected until its end, expired after it,
//!   and disconnected when its end is not a finite number ([`status`]).
//!
//! Times are Unix seconds as the gateway stores them, and the caller passes
//! the clock.

use time::{Duration, OffsetDateTime, Time};

use crate::ist::IST;

/// How long an Upstox daily token is booked for after login, in seconds.
pub const UPSTOX_SESSION_SECONDS: u32 = 24 * 3600;

/// The leeway before the end at which a session is renewed, in seconds,
/// unless the broker's capabilities give another.
pub const DEFAULT_RENEWAL_LEEWAY_SECONDS: u32 = 60;

/// The wall-clock time in IST at which the daily-reset brokers end sessions.
pub const DAILY_RESET: Time = match Time::from_hms(6, 0, 0) {
    Ok(time) => time,
    Err(_) => panic!("06:00 is a valid time"),
};

/// The next 06:00 IST strictly after `now` (`next_6am_ist_timestamp`), in IST.
#[must_use]
pub fn next_daily_reset(now: OffsetDateTime) -> OffsetDateTime {
    let current = now.to_offset(IST);
    let reset = current.replace_time(DAILY_RESET);
    if reset <= current {
        reset + Duration::days(1)
    } else {
        reset
    }
}

/// Whether a session ending at `expires_at` is within `leeway_seconds` of
/// its end at `now` (or past it).
#[must_use]
pub fn is_expiring_soon(expires_at: f64, now: f64, leeway_seconds: i64) -> bool {
    expires_at <= now + leeway_seconds as f64
}

/// Whether a session may only read: always for a lifetime restriction,
/// else until `read_only_until`.
#[must_use]
pub fn is_read_only(lifetime: bool, read_only_until: Option<f64>, now: f64) -> bool {
    lifetime || read_only_until.is_some_and(|until| now < until)
}

crate::codes::codes! {
    /// Where a registered broker session stands.
    SessionStatus, "session status" {
        /// Before its end.
        Connected => "connected",
        /// At or past its end: a fresh login is needed.
        Expired => "expired",
        /// Its end is unknown, so it is not used.
        Disconnected => "disconnected",
    }
}

/// The registry's status for a session ending at `expires_at` (`None` when
/// the stored end is not a number).
#[must_use]
pub fn status(expires_at: Option<f64>, now: f64) -> SessionStatus {
    match expires_at {
        Some(end) if end.is_finite() => {
            if end > now {
                SessionStatus::Connected
            } else {
                SessionStatus::Expired
            }
        }
        _ => SessionStatus::Disconnected,
    }
}
