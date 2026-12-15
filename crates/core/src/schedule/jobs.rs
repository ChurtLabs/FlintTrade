//! The maintenance cron manager's schedules and its market-day check.
//!
//! The jobs themselves (health checks, backups, syncs) stay with the
//! automation service; this is when they run and which days count as closed.

use time::{Date, Duration, Month, Weekday};

/// When a built-in maintenance job runs, in IST.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobTrigger {
    /// A cron trigger at `hour:minute`, on weekdays only when `weekdays_only`
    /// (APScheduler's `day_of_week="mon-fri"`), else every day.
    Cron {
        /// Hour, 0–23.
        hour: u8,
        /// Minute, 0–59.
        minute: u8,
        /// Monday to Friday only.
        weekdays_only: bool,
    },
    /// Every `minutes` minutes.
    Interval {
        /// The interval.
        minutes: u32,
    },
}

const fn cron(hour: u8, minute: u8, weekdays_only: bool) -> JobTrigger {
    JobTrigger::Cron {
        hour,
        minute,
        weekdays_only,
    }
}

/// The cron manager's built-in jobs and their triggers, in its order.
pub const BUILTIN_JOBS: &[(&str, JobTrigger)] = &[
    ("health_check_job", cron(9, 10, true)),
    ("square_off_warning_job", cron(15, 20, true)),
    ("eod_logout_job", cron(23, 45, true)),
    ("health_check", JobTrigger::Interval { minutes: 5 }),
    ("backup", cron(0, 0, false)),
    ("post_market_analysis", cron(15, 45, false)),
    ("mcx_close_check", cron(23, 55, false)),
    ("db_optimise_job", cron(0, 30, false)),
    ("tick_retention_job", cron(0, 45, false)),
    ("overnight_optimise_job", cron(2, 0, true)),
    ("eod_sync_job", cron(18, 30, true)),
    ("webhook_nonce_gc_job", cron(3, 0, false)),
];

/// Whether the maintenance jobs that skip closed days skip `on`: a Saturday
/// or Sunday, or a date (`YYYY-MM-DD`) in `holidays`.
pub fn market_closed<'a>(on: Date, holidays: impl IntoIterator<Item = &'a str>) -> bool {
    if matches!(on.weekday(), Weekday::Saturday | Weekday::Sunday) {
        return true;
    }
    let iso = on.to_string();
    holidays.into_iter().any(|holiday| holiday == iso)
}

/// The calendar years the cron manager can fail closed for.
pub const FAIL_CLOSED_YEARS: std::ops::RangeInclusive<i32> = 2020..=2050;

/// Every date of `year`, for a cron manager that has no calendar for it and
/// treats the whole year as closed. `None` outside [`FAIL_CLOSED_YEARS`].
#[must_use]
pub fn fail_closed_year(year: i32) -> Option<Vec<Date>> {
    if !FAIL_CLOSED_YEARS.contains(&year) {
        return None;
    }
    let mut day = Date::from_calendar_date(year, Month::January, 1).ok()?;
    let mut days = Vec::new();
    while day.year() == year {
        days.push(day);
        day = day.checked_add(Duration::DAY)?;
    }
    Some(days)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn weekends_and_listed_days_are_closed() {
        assert!(market_closed(date!(2026 - 03 - 14), []));
        assert!(!market_closed(date!(2026 - 03 - 13), ["2026-3-13"]));
        assert!(market_closed(date!(2026 - 03 - 13), ["2026-03-13"]));
    }

    #[test]
    fn leap_years_have_366_days() {
        assert_eq!(fail_closed_year(2024).map(|days| days.len()), Some(366));
        assert_eq!(fail_closed_year(2051), None);
    }
}
