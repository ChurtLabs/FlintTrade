//! The Automation window's view model: the strategies, scheduled jobs and
//! scan alerts the engine keeps, and the day's order audit, in words.
//!
//! Built from the answers in [`crate::engine`]: the uploaded strategies
//! ([`StrategyList`]) and a strategy's log ([`StrategyLog`]), the in-process
//! runners ([`RunnerList`]), the scheduled jobs ([`JobList`]), the scan
//! alerts ([`ScanAlertList`]) and a page of the order audit
//! ([`AuditDay`], worded as System words it). It replaces the React
//! terminal's Automate page (Monitors, Strategies, Schedules and Logs) and
//! its Strategy Monitor widget.
//!
//! Read only. The engine's own English is not shown, but for a job's
//! description, which is the job's own (the engine's built-in jobs describe
//! themselves in IST). Each state is worded from the answer's fields, every
//! count is grouped the Indian way, and every time is shown in IST.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::scan::condition::{Indicator, Operator};
use time::OffsetDateTime;

use crate::en_in;
use crate::engine::{
    AuditDay, JobList, JobStatus, Lifecycle, ProcessState, RunnerList, ScanAlert, ScanAlertList,
    ScanCondition, ScanLevel, ScheduledJob, StrategyList, StrategyLog, StrategyRunner,
    UploadedStrategy,
};
use crate::system::{self, AuditRow, Line, Tone};
use crate::words::{self, automation as w};

/// The engine's own housekeeping jobs, hidden until asked for, as the
/// terminal hid them.
pub const SYSTEM_JOBS: [&str; 7] = [
    "health_check_job",
    "health_check",
    "eod_logout_job",
    "backup",
    "db_optimise_job",
    "tick_retention_job",
    "webhook_nonce_gc_job",
];

/// An uploaded strategy, as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrategyRow {
    /// The runner's id, to read its log with.
    pub id: String,
    /// Its name.
    pub name: String,
    /// Its process: running, stopped, crashed.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// Why, when there is more to say than the state.
    pub detail: Option<String>,
    /// Memory and time up, while it runs: `212.4 MB · Up 1 h 2 min`.
    pub figures: Option<String>,
}

/// A strategy running inside the engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerRow {
    /// Its name.
    pub name: String,
    /// The exchange segment it trades.
    pub exchange: String,
    /// Its lifecycle.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// `18,430 ticks`.
    pub ticks: String,
    /// Why it is set aside, when it is.
    pub warning: Option<&'static str>,
}

/// A scheduled job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    /// Its name, as the terminal named it.
    pub name: String,
    /// What it does and when, as it was registered.
    pub description: String,
    /// At set times, at an interval, once.
    pub schedule: &'static str,
    /// On schedule, paused, off.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// When it last ran, in IST, or that it never ran.
    pub last_run: String,
    /// `2 runs`.
    pub runs: String,
    /// `1 failure`, when it failed.
    pub failures: Option<String>,
}

/// A scan alert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertRow {
    /// Its name.
    pub name: String,
    /// On or off.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// What it scans: `Nifty 50 · NSE · Daily bars`.
    pub scope: String,
    /// Each condition: `RSI (period 14) above 70`.
    pub conditions: Vec<String>,
    /// `Every 15 minutes · Quiet for 60 minutes after a match`.
    pub cadence: String,
    /// When it last ran, in IST, or that it has not.
    pub last_run: String,
}

/// One line of a strategy's log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// When, as the strategy wrote it, when the line carries a time.
    pub time: Option<String>,
    /// Info, warning, error, when the line carries a level.
    pub level: Option<&'static str>,
    /// How it looks: warnings and errors stand out.
    pub tone: Tone,
    /// The message, or the whole line when it has no time and level.
    pub message: String,
}

/// What the window shows, from what was read. A part not read is `None`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Automation<'a> {
    /// The uploaded strategies.
    pub strategies: Option<&'a StrategyList>,
    /// The in-process runners.
    pub runners: Option<&'a RunnerList>,
    /// The scheduled jobs.
    pub jobs: Option<&'a JobList>,
    /// The scan alerts.
    pub alerts: Option<&'a ScanAlertList>,
}

impl Automation<'_> {
    /// The figures over the tabs: strategies running and stopped by a fault,
    /// jobs on schedule and scan alerts on. A figure not read is left out.
    #[must_use]
    pub fn tiles(&self) -> Vec<Line> {
        let mut tiles = Vec::new();
        if let Some(list) = self.strategies {
            let running = count(
                list.strategies
                    .iter()
                    .filter(|s| s.state == ProcessState::Running),
            );
            let crashed = count(
                list.strategies
                    .iter()
                    .filter(|s| s.state == ProcessState::Crashed),
            );
            tiles.push(tile(w::TILE_RUNNING, w::count(running), Tone::Plain));
            tiles.push(tile(
                w::TILE_CRASHED,
                w::count(crashed),
                if crashed > 0 { Tone::Bad } else { Tone::Plain },
            ));
        }
        if let Some(list) = self.jobs {
            let on = count(list.jobs.iter().filter(|j| j.status == JobStatus::Active));
            tiles.push(tile(w::TILE_JOBS, w::count(on), Tone::Plain));
        }
        if let Some(list) = self.alerts {
            let on = count(list.alerts.iter().filter(|a| a.enabled));
            tiles.push(tile(w::TILE_ALERTS, w::count(on), Tone::Plain));
        }
        tiles
    }

    /// The uploaded strategies, in the engine's order.
    #[must_use]
    pub fn strategy_rows(&self) -> Vec<StrategyRow> {
        self.strategies
            .map(|list| list.strategies.iter().map(strategy_row).collect())
            .unwrap_or_default()
    }

    /// The in-process runners, in the engine's order.
    #[must_use]
    pub fn runner_rows(&self) -> Vec<RunnerRow> {
        self.runners
            .map(|list| list.strategies.iter().map(runner_row).collect())
            .unwrap_or_default()
    }

    /// The scheduled jobs in the engine's order, the engine's own
    /// housekeeping jobs only when `system` is true.
    #[must_use]
    pub fn job_rows(&self, system: bool) -> Vec<JobRow> {
        self.jobs
            .map(|list| {
                list.jobs
                    .iter()
                    .filter(|job| system || !is_system_job(&job.name))
                    .map(job_row)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// How many of the jobs are the engine's own housekeeping.
    #[must_use]
    pub fn system_jobs(&self) -> usize {
        self.jobs.map_or(0, |list| {
            list.jobs.iter().filter(|j| is_system_job(&j.name)).count()
        })
    }

    /// The scan alerts, oldest first.
    #[must_use]
    pub fn alert_rows(&self) -> Vec<AlertRow> {
        self.alerts
            .map(|list| list.alerts.iter().map(alert_row).collect())
            .unwrap_or_default()
    }

    /// The widget's summary of what the engine runs: `1 of 4 running`, `2
    /// of 3 on`. A part not read is left out.
    #[must_use]
    pub fn summary(&self) -> Vec<(&'static str, String)> {
        let mut lines = Vec::new();
        if let Some(list) = self.strategies {
            let running = count(
                list.strategies
                    .iter()
                    .filter(|s| s.state == ProcessState::Running),
            );
            lines.push((
                w::STRATEGIES,
                w::of_running(running, count(list.strategies.iter())),
            ));
        }
        if let Some(list) = self.alerts {
            let on = count(list.alerts.iter().filter(|a| a.enabled));
            lines.push((w::SCAN_ALERTS, w::of_on(on, count(list.alerts.iter()))));
        }
        lines
    }
}

/// Whether a job is the engine's own housekeeping.
#[must_use]
pub fn is_system_job(name: &str) -> bool {
    SYSTEM_JOBS.contains(&name)
}

/// A strategy's log, oldest first. A line written as `2026-12-16 10:20:01
/// [INFO] Strategy started` is split into its time, level and message, as
/// the terminal split it; any other line is shown whole.
#[must_use]
pub fn log_lines(log: &StrategyLog) -> Vec<LogLine> {
    log.lines.iter().map(|line| log_line(line)).collect()
}

/// The order audit page's rows, as System words them, newest first.
#[must_use]
pub fn audit(day: &AuditDay) -> Vec<AuditRow> {
    system::audit(day)
}

/// `Showing 2 of 4`, for the events read so far of a day's audit.
#[must_use]
pub fn audit_shown(shown: usize, total: u64) -> String {
    w::showing(u64::try_from(shown).unwrap_or(u64::MAX), total)
}

fn count<T>(items: impl Iterator<Item = T>) -> u64 {
    u64::try_from(items.count()).unwrap_or(u64::MAX)
}

fn tile(label: &'static str, value: String, tone: Tone) -> Line {
    Line {
        label,
        value,
        detail: None,
        tone,
    }
}

fn strategy_row(strategy: &UploadedStrategy) -> StrategyRow {
    let (state, tone) = match strategy.state {
        ProcessState::Running => (w::RUNNING, Tone::Good),
        ProcessState::Stopped => (w::STOPPED, Tone::Plain),
        ProcessState::Crashed => (w::CRASHED, Tone::Bad),
        ProcessState::Unreadable => (w::UNREADABLE_PROCESS, Tone::Warn),
        ProcessState::Other => (w::NOT_KNOWN, Tone::Plain),
    };
    let detail = match strategy.reason.as_deref() {
        Some("leader_exited") => Some(w::REASON_LEADER_EXITED.to_owned()),
        Some("tree_unreadable") => Some(w::REASON_TREE_UNREADABLE.to_owned()),
        Some("exit_nonzero") => Some(
            strategy
                .exit_code
                .map_or_else(|| w::REASON_EXIT_MISSING.to_owned(), w::exit_code),
        ),
        Some("exit_clean") => Some(w::REASON_EXIT_CLEAN.to_owned()),
        Some("exit_missing") => Some(w::REASON_EXIT_MISSING.to_owned()),
        Some("cleanup_unproven") => Some(w::REASON_CLEANUP_UNPROVEN.to_owned()),
        _ => None,
    };
    let figures = (strategy.state == ProcessState::Running)
        .then(|| {
            let mut parts = Vec::new();
            if let Some(mb) = strategy.memory_mb.and_then(Decimal::from_f64_retain) {
                parts.push(w::memory(&en_in::number(mb.round_dp(1), 1)));
            }
            if let Some(seconds) = strategy
                .uptime_seconds
                .filter(|s| s.is_finite() && *s >= 0.0)
            {
                // Whole seconds: the engine measures to a fraction.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                parts.push(w::uptime(seconds as u64));
            }
            parts.join(" · ")
        })
        .filter(|f| !f.is_empty());
    StrategyRow {
        id: strategy.strategy_id.clone(),
        name: strategy.name.clone(),
        state,
        tone,
        detail,
        figures,
    }
}

fn lifecycle(state: Lifecycle) -> (&'static str, Tone) {
    match state {
        Lifecycle::Active => (w::ACTIVE, Tone::Good),
        Lifecycle::Paused => (w::PAUSED, Tone::Warn),
        Lifecycle::Stopped => (w::STOPPED, Tone::Plain),
        Lifecycle::Error => (w::FAULT, Tone::Bad),
        Lifecycle::Other => (w::NOT_KNOWN, Tone::Plain),
    }
}

fn runner_row(runner: &StrategyRunner) -> RunnerRow {
    let (state, tone) = lifecycle(runner.state);
    RunnerRow {
        name: runner.name.clone(),
        exchange: runner.exchange.clone(),
        state,
        tone: if runner.quarantined { Tone::Bad } else { tone },
        ticks: w::ticks(runner.tick_count),
        warning: runner.quarantined.then_some(w::QUARANTINED),
    }
}

fn job_row(job: &ScheduledJob) -> JobRow {
    let (state, tone) = match job.status {
        JobStatus::Active => (w::JOB_ON, Tone::Good),
        JobStatus::Paused => (w::PAUSED, Tone::Warn),
        JobStatus::Disabled => (w::JOB_OFF, Tone::Plain),
        JobStatus::Other => (w::NOT_KNOWN, Tone::Plain),
    };
    let schedule = match job.trigger_type.as_str() {
        "cron" => w::AT_SET_TIMES,
        "interval" => w::AT_INTERVAL,
        "date" => w::ONCE,
        _ => w::NOT_KNOWN,
    };
    let last_run = if job.last_run.trim().is_empty() {
        w::NEVER_RUN.to_owned()
    } else {
        system::engine_time(&job.last_run)
            .map_or_else(|| w::NOT_KNOWN.to_owned(), system::moment_words)
    };
    JobRow {
        name: w::job_name(&job.name),
        description: job.description.trim().to_owned(),
        schedule,
        state,
        tone,
        last_run,
        runs: w::runs(job.run_count),
        failures: (job.error_count > 0).then(|| w::failures(job.error_count)),
    }
}

fn alert_row(alert: &ScanAlert) -> AlertRow {
    let universe = match alert.universe.as_str() {
        "nifty50" => w::NIFTY_50.to_owned(),
        "niftybank" => w::NIFTY_BANK.to_owned(),
        "nifty200" => w::NIFTY_200.to_owned(),
        "all_fno" => w::ALL_FNO.to_owned(),
        "custom" => alert.symbols.join(", "),
        other => other.to_owned(),
    };
    let mut scope = vec![universe];
    if !alert.exchange.is_empty() {
        scope.push(alert.exchange.clone());
    }
    if !alert.timeframe.is_empty() {
        scope.push(w::timeframe(&alert.timeframe));
    }
    let last_run = alert
        .last_run_ms
        .and_then(moment_of_ms)
        .map_or_else(|| w::NOT_RUN_YET.to_owned(), system::moment_words);
    AlertRow {
        name: alert.name.clone(),
        state: if alert.enabled { w::ON } else { w::OFF },
        tone: if alert.enabled {
            Tone::Good
        } else {
            Tone::Plain
        },
        scope: scope.join(" · "),
        conditions: alert.conditions.iter().map(condition).collect(),
        cadence: format!(
            "{} · {}",
            w::every(alert.every_minutes),
            w::cooldown(alert.cooldown_minutes)
        ),
        last_run,
    }
}

fn moment_of_ms(ms: i64) -> Option<IstDateTime> {
    OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000)
        .ok()
        .map(IstDateTime::from_offset)
}

/// A level as the engine sends it: `70`, `2.5`.
fn level(value: f64) -> String {
    Decimal::from_f64_retain(value).map_or_else(
        || w::NOT_KNOWN.to_owned(),
        |d| {
            let d = d.normalize();
            en_in::number(d, d.scale())
        },
    )
}

fn condition(condition: &ScanCondition) -> String {
    let (Some(indicator), Some(operator)) = (
        Indicator::from_code(&condition.indicator),
        Operator::from_code(&condition.operator),
    ) else {
        return w::OTHER_CONDITION.to_owned();
    };
    let settings: Vec<String> = condition
        .params
        .iter()
        .map(|(name, value)| {
            let value = value.as_f64().map_or_else(|| value.to_string(), level);
            format!("{} {value}", name.replace('_', " "))
        })
        .collect();
    let level = match condition.value {
        ScanLevel::One(value) => level(value),
        ScanLevel::Range([low, high]) => w::range(&level(low), &level(high)),
    };
    w::condition(
        words::scan_indicator(indicator),
        &settings.join(", "),
        words::scan_operator(operator),
        &level,
    )
}

fn log_line(line: &str) -> LogLine {
    // `date time [LEVEL] message`, as the terminal's pattern read it.
    let parsed = (|| {
        let mut words = line.splitn(3, ' ');
        let date = words.next()?;
        let time = words.next()?;
        let rest = words.next()?.trim_start();
        let rest = rest.strip_prefix('[')?;
        let close = rest.find(']')?;
        let level = &rest[..close];
        if date.is_empty() || time.is_empty() || level.is_empty() {
            return None;
        }
        if !level.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        Some((format!("{date} {time}"), level, rest[close + 1..].trim()))
    })();
    match parsed {
        Some((time, level, message)) => {
            let (level, tone) = match level.to_ascii_uppercase().as_str() {
                "INFO" => (Some(w::LEVEL_INFO), Tone::Plain),
                "WARNING" | "WARN" => (Some(w::LEVEL_WARNING), Tone::Warn),
                "ERROR" | "CRITICAL" => (Some(w::LEVEL_ERROR), Tone::Bad),
                "DEBUG" => (Some(w::LEVEL_DEBUG), Tone::Plain),
                _ => (None, Tone::Plain),
            };
            LogLine {
                time: Some(time),
                level,
                tone,
                message: message.to_owned(),
            }
        }
        None => LogLine {
            time: None,
            level: None,
            tone: Tone::Plain,
            message: line.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_line_splits_as_the_terminal_split_it() {
        let line = log_line("2026-12-16 10:24:40 [WARNING] Quote 3 seconds old");
        assert_eq!(line.time.as_deref(), Some("2026-12-16 10:24:40"));
        assert_eq!(line.level, Some(w::LEVEL_WARNING));
        assert_eq!(line.tone, Tone::Warn);
        assert_eq!(line.message, "Quote 3 seconds old");

        for whole in [
            "a line with no time or level",
            "2026-12-16 10:24:40 no level",
            "",
        ] {
            let line = log_line(whole);
            assert_eq!((line.time, line.level), (None, None));
            assert_eq!(line.message, whole);
        }
        let odd = log_line("2026-12-16 10:24:40 [NOTICE] Something");
        assert_eq!((odd.level, odd.tone), (None, Tone::Plain));
        assert_eq!(odd.message, "Something");
    }

    #[test]
    fn levels_and_bar_lengths_read_as_the_desk_writes_them() {
        assert_eq!(level(70.0), "70");
        assert_eq!(level(2.5), "2.5");
        assert_eq!(level(150_000.0), "1,50,000");
        assert_eq!(w::timeframe("1D"), "Daily bars");
        assert_eq!(w::timeframe("15m"), "15-minute bars");
        assert_eq!(w::timeframe("1m"), "1-minute bars");
        assert_eq!(w::timeframe("1h"), "Hourly bars");
        assert_eq!(w::timeframe("odd"), "odd bars");
        assert_eq!(w::uptime(3_725), "Up 1 h 2 min");
        assert_eq!(w::uptime(125), "Up 2 min");
        assert_eq!(w::uptime(45), "Up 45 s");
        assert_eq!(w::every(1), "Every minute");
        assert_eq!(w::job_name("weekly_review"), "Weekly review");
        assert_eq!(w::job_name("nightly-sync_job"), "Nightly sync");
        assert_eq!(w::job_name("backup"), "Workspace backup");
    }

    #[test]
    fn an_unknown_condition_is_never_guessed() {
        let unknown = ScanCondition {
            indicator: "moon_phase".to_owned(),
            operator: "above".to_owned(),
            value: ScanLevel::One(1.0),
            params: std::collections::BTreeMap::new(),
        };
        assert_eq!(condition(&unknown), w::OTHER_CONDITION);
    }
}
