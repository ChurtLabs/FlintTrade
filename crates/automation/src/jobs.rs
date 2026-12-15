//! The cron manager's job table and run ledger.
//!
//! When each built-in job runs is `flinttrade_core::schedule::BUILTIN_JOBS`;
//! this module adds what each job is for, the trigger arguments the cron
//! manager registers it with, which trigger arguments the IST cron trigger
//! takes, whether a job may run, and what one run does to the job's counters
//! and history. The clock, the timer loop and the handlers stay with the
//! caller: a run's duration is an argument.

use flinttrade_core::journal::money::py_round;
use flinttrade_core::schedule::{BUILTIN_JOBS, JobTrigger};
use serde::Serialize;

/// The zone every built-in cron job runs in.
pub const IST_ZONE: &str = "Asia/Kolkata";

/// The trigger fields the IST cron trigger takes (APScheduler's
/// `CronTrigger` fields).
pub const CRON_FIELDS: [&str; 8] = [
    "year",
    "month",
    "day",
    "week",
    "day_of_week",
    "hour",
    "minute",
    "second",
];

/// How many runs a job keeps in its history unless told otherwise.
pub const MAX_HISTORY: i64 = 50;

/// A job's state in the registry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum JobStatus {
    /// Runs when its trigger fires.
    Active,
    /// Held until resumed.
    Paused,
    /// Switched off.
    Disabled,
}

impl JobStatus {
    /// The status code the registry stores.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Active => "ACTIVE",
            Self::Paused => "PAUSED",
            Self::Disabled => "DISABLED",
        }
    }
}

/// What each built-in job is for, in the order of
/// `flinttrade_core::schedule::BUILTIN_JOBS`.
const DESCRIPTIONS: &[(&str, &str)] = &[
    ("health_check_job", "Verify broker session at 9:10 AM IST"),
    (
        "square_off_warning_job",
        "Square-off warning at 3:20 PM IST",
    ),
    (
        "eod_logout_job",
        "SEBI end-of-day session logout at 11:45 PM IST",
    ),
    (
        "health_check",
        "Check broker/WebSocket health every 5 minutes during market hours",
    ),
    (
        "backup",
        "Daily backup of DuckDB, configs, audit logs at midnight",
    ),
    (
        "post_market_analysis",
        "Post-market analysis at 3:45 PM IST after equity close",
    ),
    (
        "mcx_close_check",
        "MCX close position check at 11:55 PM IST",
    ),
    (
        "db_optimise_job",
        "Nightly DuckDB CHECKPOINT + ANALYZE at 12:30 AM IST",
    ),
    (
        "tick_retention_job",
        "Prune ticks older than the retention window at 12:45 AM IST",
    ),
    (
        "overnight_optimise_job",
        "Overnight strategy optimisation at 2:00 AM IST (after EOD)",
    ),
    (
        "eod_sync_job",
        "EOD historical-data delta sync at 6:30 PM IST (after close)",
    ),
    (
        "webhook_nonce_gc_job",
        "Prune expired webhook replay nonces at 3:00 AM IST",
    ),
];

/// One trigger argument's value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ArgValue {
    /// A whole number (hour, minute, minutes).
    Int(u32),
    /// Text (the weekday range, the zone).
    Text(&'static str),
}

/// A built-in job as the cron manager registers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DefaultJob {
    /// The job's name.
    pub name: &'static str,
    /// What it is for.
    pub description: &'static str,
    /// `cron` or `interval`.
    pub trigger_type: &'static str,
    /// The trigger arguments, in the order the cron manager writes them.
    pub trigger_args: Vec<(&'static str, ArgValue)>,
}

/// The built-in jobs, in the order of `BUILTIN_JOBS`: a cron job runs at
/// `hour` and `minute` in IST (`day_of_week="mon-fri"` when weekdays only),
/// an interval job every so many minutes.
///
/// # Panics
///
/// Never: every built-in job has a description (a unit test checks it).
#[must_use]
pub fn default_jobs() -> Vec<DefaultJob> {
    BUILTIN_JOBS
        .iter()
        .map(|(name, trigger)| {
            let description = DESCRIPTIONS
                .iter()
                .find(|(job, _)| job == name)
                .map(|(_, text)| *text)
                .expect("every built-in job has a description");
            let (trigger_type, trigger_args) = match *trigger {
                JobTrigger::Interval { minutes } => {
                    ("interval", vec![("minutes", ArgValue::Int(minutes))])
                }
                JobTrigger::Cron {
                    hour,
                    minute,
                    weekdays_only,
                } => {
                    let mut args = vec![
                        ("hour", ArgValue::Int(u32::from(hour))),
                        ("minute", ArgValue::Int(u32::from(minute))),
                    ];
                    if weekdays_only {
                        args.push(("day_of_week", ArgValue::Text("mon-fri")));
                    }
                    args.push(("timezone", ArgValue::Text(IST_ZONE)));
                    ("cron", args)
                }
            };
            DefaultJob {
                name,
                description,
                trigger_type,
                trigger_args,
            }
        })
        .collect()
}

/// Which of a cron job's trigger arguments go to the IST cron trigger:
/// `None` leaves the job to APScheduler's own trigger.
///
/// `keys` are the argument names in order (`None` for a key that is not
/// text) and `timezone_is_ist` whether the `timezone` argument is
/// `Asia/Kolkata`. Every other argument must be a cron field, so a start or
/// end date, jitter or another zone keeps APScheduler's trigger.
#[must_use]
pub fn ist_cron_fields<'a>(
    keys: &[Option<&'a str>],
    timezone_is_ist: bool,
) -> Option<Vec<&'a str>> {
    if !timezone_is_ist {
        return None;
    }
    let mut fields = Vec::with_capacity(keys.len());
    for key in keys {
        match key {
            Some("timezone") => {}
            Some(field) if CRON_FIELDS.contains(field) => fields.push(*field),
            _ => return None,
        }
    }
    Some(fields)
}

/// Whether a registered job with a handler runs when its trigger fires: only
/// an `ACTIVE` job does.
#[must_use]
pub fn may_run(status: &str) -> bool {
    status == JobStatus::Active.code()
}

/// What one run leaves on a job.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct RunLedger {
    /// Runs so far, this one included.
    pub run_count: i64,
    /// Failed runs so far, this one included.
    pub error_count: i64,
    /// The first entry kept of the history with this run's entry added at
    /// the end (0 keeps them all; the history's new length keeps none).
    pub keep_from: usize,
    /// The run's duration in seconds, rounded to three places as Python's
    /// `round` does.
    pub duration_seconds: f64,
}

/// The counters overflowed a 64-bit count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountOverflow;

/// One run of a job with `run_count` and `error_count` so far, a history of
/// `history_len` entries kept to `max_history`, that `succeeded` or not in
/// `duration` seconds.
///
/// The new entry goes at the end of the history, which then keeps its last
/// `max_history` entries as Python's `history[-max_history:]` did: a
/// `max_history` of 0 keeps them all, and a negative one drops that many from
/// the front (the new entry too, when the history is that short).
///
/// # Errors
///
/// [`CountOverflow`] when a count passes 64 bits.
pub fn record_run(
    run_count: i64,
    error_count: i64,
    history_len: usize,
    max_history: i64,
    succeeded: bool,
    duration: f64,
) -> Result<RunLedger, CountOverflow> {
    let run_count = run_count.checked_add(1).ok_or(CountOverflow)?;
    let error_count = if succeeded {
        error_count
    } else {
        error_count.checked_add(1).ok_or(CountOverflow)?
    };
    Ok(RunLedger {
        run_count,
        error_count,
        keep_from: history_keep_from(history_len.saturating_add(1), max_history),
        duration_seconds: py_round(duration, 3),
    })
}

/// The first entry `history[-max_history:]` keeps of `len` entries, when
/// `len > max_history`; otherwise 0.
#[must_use]
pub fn history_keep_from(len: usize, max_history: i64) -> usize {
    let len_i = i128::try_from(len).unwrap_or(i128::MAX);
    if len_i <= i128::from(max_history) {
        return 0;
    }
    let start = -i128::from(max_history);
    let index = if start < 0 { len_i + start } else { start };
    usize::try_from(index.clamp(0, len_i)).unwrap_or(len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_job_is_described() {
        assert_eq!(default_jobs().len(), BUILTIN_JOBS.len());
        assert_eq!(DESCRIPTIONS.len(), BUILTIN_JOBS.len());
    }

    #[test]
    fn history_slices_as_python() {
        assert_eq!(history_keep_from(51, 50), 1);
        assert_eq!(history_keep_from(50, 50), 0);
        assert_eq!(history_keep_from(5, 0), 0);
        assert_eq!(history_keep_from(5, -2), 2);
        assert_eq!(history_keep_from(3, -5), 3);
        assert_eq!(history_keep_from(6, 3), 3);
    }

    #[test]
    fn only_active_runs() {
        assert!(may_run("ACTIVE"));
        assert!(!may_run("active"));
        assert!(!may_run("PAUSED"));
    }
}
