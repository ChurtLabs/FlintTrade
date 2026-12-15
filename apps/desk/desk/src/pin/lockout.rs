//! The lockout after too many wrong tries, exactly as
//! `AuthService.is_locked` decides it.
//!
//! Python counts the rows of `login_attempts` with `success = 0` and
//! `timestamp > now - 900`; five or more lock the account. Wrong passwords
//! and wrong PINs share the table, so the desk and the Python app lock and
//! unlock together. A right PIN or password adds a row with `success = 1`
//! but does not clear the count.

/// `_MAX_LOGIN_ATTEMPTS`.
pub const MAX_FAILURES: usize = 5;

/// `_LOCKOUT_DURATION_SECONDS`.
pub const WINDOW_SECONDS: f64 = 900.0;

/// Whether a try is allowed now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lockout {
    /// Tries are allowed.
    Open,
    /// No try is allowed before this moment, in Unix seconds.
    Until(f64),
}

/// The cutoff Python counts failures after: `time.time() - 900`.
#[must_use]
pub fn cutoff(now: f64) -> f64 {
    now - WINDOW_SECONDS
}

/// Decides the lockout at `now` (Unix seconds) from the timestamps of the
/// failed tries. Only those after [`cutoff`] count, as in Python.
///
/// While locked, the lockout lifts once fewer than five failures are newer
/// than the cutoff: when the fifth-newest of them is 900 seconds old.
#[must_use]
pub fn lockout(failures: &[f64], now: f64) -> Lockout {
    let after = cutoff(now);
    let mut recent: Vec<f64> = failures.iter().copied().filter(|&t| t > after).collect();
    if recent.len() < MAX_FAILURES {
        return Lockout::Open;
    }
    recent.sort_by(|a, b| b.total_cmp(a));
    Lockout::Until(recent[MAX_FAILURES - 1] + WINDOW_SECONDS)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_800_000_000.5;

    #[test]
    fn four_failures_leave_it_open() {
        let failures = [NOW - 10.0, NOW - 20.0, NOW - 30.0, NOW - 40.0];
        assert_eq!(lockout(&failures, NOW), Lockout::Open);
        assert_eq!(lockout(&[], NOW), Lockout::Open);
    }

    #[test]
    fn the_fifth_failure_locks_until_it_is_fifteen_minutes_old() {
        let failures = [NOW - 1.0, NOW - 2.0, NOW - 3.0, NOW - 4.0, NOW - 100.0];
        // The oldest of the five is 100 seconds old: 800 seconds to go.
        assert_eq!(lockout(&failures, NOW), Lockout::Until(NOW + 800.0));
    }

    #[test]
    fn the_lock_lifts_when_the_fifth_newest_leaves_the_window() {
        let failures = [
            NOW - 1.0,
            NOW - 2.0,
            NOW - 3.0,
            NOW - 4.0,
            NOW - 5.0,
            NOW - 6.0,
        ];
        let Lockout::Until(until) = lockout(&failures, NOW) else {
            panic!("locked");
        };
        // Six failures: the lock lasts until the fifth-newest is 900 s old.
        assert_eq!(until, NOW - 5.0 + 900.0);
        // Python's test is `timestamp > cutoff`: at that very moment the
        // fifth-newest no longer counts.
        assert_eq!(lockout(&failures, until), Lockout::Open);
        assert!(matches!(
            lockout(&failures, until - 0.25),
            Lockout::Until(_)
        ));
    }

    #[test]
    fn failures_older_than_the_window_do_not_count() {
        let failures = [
            NOW - 1.0,
            NOW - 2.0,
            NOW - 3.0,
            NOW - 4.0,
            NOW - WINDOW_SECONDS,
            NOW - 5_000.0,
        ];
        assert_eq!(lockout(&failures, NOW), Lockout::Open);
    }

    #[test]
    fn order_of_the_rows_does_not_matter() {
        let a = [NOW - 50.0, NOW - 1.0, NOW - 30.0, NOW - 2.0, NOW - 3.0];
        let mut b = a;
        b.reverse();
        assert_eq!(lockout(&a, NOW), lockout(&b, NOW));
        assert_eq!(lockout(&a, NOW), Lockout::Until(NOW - 50.0 + 900.0));
    }
}
