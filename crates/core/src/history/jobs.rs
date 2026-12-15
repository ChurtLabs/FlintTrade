//! Background download jobs (`flinttrade_historical.historify_jobs`): job
//! ids, progress, the time-remaining estimate, the disk-space check and its
//! refusal and mid-run abort.
//!
//! The threads, the event loop and the clock stay with the caller; each
//! function here takes the clock reading or the free space it needs.

use super::pynum::{float_div, format_whole, int_div, round};

/// A job waiting for its worker.
pub const QUEUED: &str = "queued";
/// A job downloading.
pub const RUNNING: &str = "running";
/// A job that finished.
pub const DONE: &str = "done";
/// A job whose download failed.
pub const ERROR: &str = "error";
/// A job refused at the start: too little disk, or the owner shutting down.
pub const REFUSED: &str = "refused";
/// A job stopped mid-run because the disk filled.
pub const ABORTED: &str = "aborted";

/// Every state, in the order the diagnostic counts them.
pub const STATES: [&str; 6] = [QUEUED, RUNNING, DONE, ERROR, REFUSED, ABORTED];

/// The error of a job refused because the owner is shutting down.
pub const RETIRED_ERROR: &str = "historical_owner_retired";

/// Its message.
pub const RETIRED_MESSAGE: &str = "Historical download owner is shutting down";

/// The id of the job numbered `counter`: `job-<counter>`.
#[must_use]
pub fn job_id(counter: i64) -> String {
    format!("job-{counter}")
}

/// A job's progress in percent, to one place: 0 with no total, at most 100.
#[must_use]
pub fn progress_pct(completed: i64, total: i64) -> f64 {
    if total <= 0 {
        return 0.0;
    }
    let share = int_div(completed, total).unwrap_or(0.0) * 100.0;
    round(if share < 100.0 { share } else { 100.0 }, 1)
}

/// What a progress report changes on its job.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tick {
    /// The job's new total; `None` keeps it (a report with no total).
    pub total: Option<i64>,
    /// The time-remaining estimate.
    pub eta: Eta,
    /// Whether this report re-checks the disk.
    pub recheck: bool,
}

/// A progress report's time-remaining estimate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Eta {
    /// Keep the last estimate.
    Keep,
    /// The new estimate in seconds.
    Seconds(f64),
    /// Python raised `ZeroDivisionError` ("division by zero") working it out:
    /// the average rate is zero (an endless elapsed time). The job's total
    /// has changed already; the disk is not re-checked.
    ZeroRate,
}

/// A progress report of `completed` out of `total` at clock reading `now`,
/// for a job started at `started_at` (a start of `None` or zero counts as
/// `now`). The estimate is the remaining items over the average rate since
/// the start, to one place; zero once the total is reached. Every
/// `recheck_every` items (when positive) the disk is checked again.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn tick(
    started_at: Option<f64>,
    now: f64,
    completed: i64,
    total: i64,
    recheck_every: i64,
) -> Tick {
    let start = started_at.filter(|s| *s != 0.0).unwrap_or(now);
    let elapsed = now - start;
    let eta = if completed > 0 && elapsed > 0.0 && total > completed {
        let remaining = (i128::from(total) - i128::from(completed)) as f64;
        float_div(completed as f64, elapsed)
            .and_then(|rate| float_div(remaining, rate))
            .map_or(Eta::ZeroRate, |seconds| Eta::Seconds(round(seconds, 1)))
    } else if total > 0 && completed >= total {
        Eta::Seconds(0.0)
    } else {
        Eta::Keep
    };
    Tick {
        total: (total > 0).then_some(total),
        recheck: eta != Eta::ZeroRate
            && recheck_every > 0
            && completed > 0
            && completed % recheck_every == 0,
        eta,
    }
}

/// The disk check: free space in MB from free bytes, and whether it meets
/// `min_free_mb`.
#[must_use]
pub fn disk_check(free_bytes: i64, min_free_mb: f64) -> (bool, f64) {
    let free_mb = int_div(free_bytes, 1024 * 1024).unwrap_or(0.0);
    (free_mb >= min_free_mb, free_mb)
}

/// The free space a job records: `round(free_mb, 1)`.
#[must_use]
pub fn free_disk_mb(free_mb: f64) -> f64 {
    round(free_mb, 1)
}

/// The message of a job refused at the start for disk space.
#[must_use]
pub fn refusal_message(free_mb: f64, min_free_mb: f64) -> String {
    format!(
        "Refused: only {} MB free (need {} MB). Free up disk and retry.",
        format_whole(free_mb),
        format_whole(min_free_mb)
    )
}

/// The message of a job stopped mid-run for disk space.
#[must_use]
pub fn abort_message(free_mb: f64, min_free_mb: f64) -> String {
    format!(
        "Aborted mid-run: only {} MB free (need {} MB). Free up disk and retry.",
        format_whole(free_mb),
        format_whole(min_free_mb)
    )
}

/// A new job once its disk check is in: refused, with its message, or
/// queued. Either way the job records [`free_disk_mb`].
#[derive(Debug, Clone, PartialEq)]
pub enum Admission {
    /// Too little disk.
    Refused {
        /// `round(free_mb, 1)`.
        free_disk_mb: f64,
        /// [`refusal_message`].
        message: String,
    },
    /// Queued for its worker.
    Queued {
        /// `round(free_mb, 1)`.
        free_disk_mb: f64,
    },
}

/// A new job, from its disk check.
#[must_use]
pub fn admit(ok: bool, free_mb: f64, min_free_mb: f64) -> Admission {
    if ok {
        Admission::Queued {
            free_disk_mb: free_disk_mb(free_mb),
        }
    } else {
        Admission::Refused {
            free_disk_mb: free_disk_mb(free_mb),
            message: refusal_message(free_mb, min_free_mb),
        }
    }
}

/// The HTTP status a download request answers for its new job: 503 when the
/// owner is shutting down, 507 when the disk refused it, else 202.
#[must_use]
pub fn start_status(status: &str, error: Option<&str>) -> u16 {
    if error == Some(RETIRED_ERROR) {
        503
    } else if status == REFUSED {
        507
    } else {
        202
    }
}

/// How many jobs are in each state of [`STATES`], in that order; other
/// states are not counted.
#[must_use]
pub fn state_counts<S: AsRef<str>>(statuses: &[S]) -> Vec<(&'static str, usize)> {
    STATES
        .iter()
        .map(|state| {
            let count = statuses.iter().filter(|s| s.as_ref() == *state).count();
            (*state, count)
        })
        .collect()
}
