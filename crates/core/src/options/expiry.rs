//! Time to expiry, from a valuation moment and the contract's expiry cut-off.
//!
//! Both moments are arguments: nothing here reads the clock. The cut-off is
//! the contract's own (an index option's last trading time, an MCX option's
//! end of session), which the caller knows from the instrument and session
//! tables. At or after the cut-off the time is zero and the option maths
//! gives settled values.

use crate::ist::IstDateTime;

/// Calendar days in the year the option maths uses, as today's Python does.
pub const DAYS_PER_YEAR: f64 = 365.0;

const SECONDS_PER_YEAR: f64 = DAYS_PER_YEAR * 86_400.0;

/// Years from `valuation` to `cutoff`, counting calendar time, or 0 at or
/// after the cut-off.
#[must_use]
pub fn years_to_expiry(valuation: IstDateTime, cutoff: IstDateTime) -> f64 {
    let seconds = (cutoff.as_offset() - valuation.as_offset()).as_seconds_f64();
    (seconds / SECONDS_PER_YEAR).max(0.0)
}

/// Years for a number of calendar days, as today's callers pass days to
/// expiry. Zero or negative days give 0.
#[must_use]
pub fn years_from_days(days: f64) -> f64 {
    if days.is_finite() && days > 0.0 {
        days / DAYS_PER_YEAR
    } else {
        0.0
    }
}

/// Whether an option with this much time left is settled.
#[must_use]
pub fn is_settled(years: f64) -> bool {
    // NaN also counts as settled rather than live.
    years.is_nan() || years <= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, time};

    #[test]
    fn counts_calendar_time_to_the_cut_off() {
        let now = IstDateTime::new(date!(2026 - 12 - 24), time!(15:30));
        let cutoff = IstDateTime::new(date!(2026 - 12 - 31), time!(15:30));
        assert!((years_to_expiry(now, cutoff) - 7.0 / 365.0).abs() < 1e-15);
        let late = IstDateTime::new(date!(2026 - 12 - 31), time!(15:30:01));
        assert_eq!(years_to_expiry(late, cutoff), 0.0);
        assert!(is_settled(years_to_expiry(late, cutoff)));
        assert!(is_settled(years_to_expiry(cutoff, cutoff)));
    }

    #[test]
    fn the_last_hour_before_an_index_cut_off() {
        let now = IstDateTime::new(date!(2026 - 12 - 29), time!(14:30));
        let cutoff = IstDateTime::new(date!(2026 - 12 - 29), time!(15:30));
        let years = years_to_expiry(now, cutoff);
        assert!((years - 1.0 / (24.0 * 365.0)).abs() < 1e-15);
        assert!(!is_settled(years));
    }

    #[test]
    fn days() {
        assert_eq!(years_from_days(73.0), 0.2);
        assert_eq!(years_from_days(0.0), 0.0);
        assert_eq!(years_from_days(-3.0), 0.0);
        assert!(is_settled(f64::NAN));
    }
}
