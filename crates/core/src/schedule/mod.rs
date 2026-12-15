//! Scheduling rules: cron triggers, the market-hours gate on a cron fire,
//! and the maintenance jobs' schedules.
//!
//! The strategy cron scheduler (`flinttrade_engine.scheduler`) and the
//! maintenance cron manager (`flinttrade_automation.cron_manager`) decided
//! these in Python, on APScheduler 3's `CronTrigger`; they now ask this
//! module through `flinttrade_native`, and APScheduler only runs the jobs.
//! Golden vectors recorded from the Python copy and from APScheduler itself
//! pin the answers.
//!
//! Every time is IST and every function takes the instant it is asked
//! about: nothing here reads the clock.

mod cron;
mod gate;
mod jobs;
pub(crate) mod pytext;
mod standard;

pub use cron::{CronError, CronField, CronTrigger};
pub use gate::{GateSkip, gate, next_gated_fire};
pub use jobs::{BUILTIN_JOBS, FAIL_CLOSED_YEARS, JobTrigger, fail_closed_year, market_closed};
pub use standard::{parse_standard, translate_weekdays};
