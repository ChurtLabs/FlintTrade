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
//! An engine without Python also has the strategy schedules
//! ([`ScheduleList`]) and the day's report ([`DayReport`]).
//!
//! The engine's own English is not shown, but for a job's description and
//! problem, which are the job's own (the engine's built-in jobs describe
//! themselves in IST), and a scan alert's problem. Each state is worded from the answer's fields, every
//! count is grouped the Indian way, and every time is shown in IST.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::journal::money;
use flinttrade_core::scan::condition::{Indicator, Operator};
use time::OffsetDateTime;

use crate::en_in;
use crate::engine::{
    AuditDay, DayReport, DaySide, JobList, JobStatus, Lifecycle, ProcessState, RunnerList,
    ScanAlert, ScanAlertList, ScanCondition, ScanLevel, ScheduleList, ScheduledJob, StrategyList,
    StrategyLog, StrategyRunner, StrategySchedule, UploadedStrategy,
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

/// A strategy that starts and stops on a schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleRow {
    /// Its number.
    pub id: u64,
    /// The strategy's name.
    pub name: String,
    /// What it trades: `NIFTYBEES on NSE`.
    pub trades: String,
    /// `09:20 to 15:15`.
    pub times: String,
    /// `Monday to Friday`.
    pub days: String,
    /// Whether it starts.
    pub enabled: bool,
    /// On, off, running.
    pub state: &'static str,
    /// How that looks.
    pub tone: Tone,
    /// What became of its last start.
    pub last: String,
    /// The same when something went wrong.
    pub went_wrong: bool,
}

/// One side of a day's report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportSide {
    /// `Practice account`, `Your brokers`.
    pub title: &'static str,
    /// Its figures.
    pub tiles: Vec<Line>,
    /// What the parts are: strategies, or accounts.
    pub parts_title: &'static str,
    /// Each part: its name, its trades, what it made, and how that looks.
    pub parts: Vec<(String, String, String, Tone)>,
}

/// A scheduled job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobRow {
    /// Its name as the engine knows it.
    pub id: String,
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
    /// Why its last run failed, in the engine's words.
    pub problem: Option<String>,
    /// It can be held, or `false` when it can be let go on; `None` when
    /// neither.
    pub runs_now: Option<bool>,
}

/// A scan alert.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertRow {
    /// Its number.
    pub id: i64,
    /// Whether it runs.
    pub enabled: bool,
    /// What its last run could not read, in the engine's words.
    pub problem: Option<String>,
    /// `3 of 50 shares matched`, where the engine says so.
    pub found: Option<String>,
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
    /// The strategy schedules.
    pub schedules: Option<&'a ScheduleList>,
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
        if let Some(list) = self.schedules {
            let on = count(list.schedules.iter().filter(|s| s.enabled));
            tiles.push(tile(w::TILE_SCHEDULES, w::count(on), Tone::Plain));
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

    /// The strategy schedules, oldest first.
    #[must_use]
    pub fn schedule_rows(&self) -> Vec<ScheduleRow> {
        self.schedules
            .map(|list| list.schedules.iter().map(schedule_row).collect())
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
        if let Some(list) = self.schedules {
            let on = count(list.schedules.iter().filter(|s| s.enabled));
            lines.push((w::ON_A_SCHEDULE, w::of_on(on, count(list.schedules.iter()))));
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

/// A day's report, a part for each side that traded.
#[must_use]
pub fn report(day: &DayReport) -> Vec<ReportSide> {
    day.sides.iter().map(report_side).collect()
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
        id: job.name.clone(),
        name: w::job_name(&job.name),
        description: job.description.trim().to_owned(),
        schedule,
        state,
        tone,
        last_run,
        runs: w::runs(job.run_count),
        failures: (job.error_count > 0).then(|| w::failures(job.error_count)),
        problem: job.problem.clone(),
        runs_now: match job.status {
            JobStatus::Active => Some(true),
            JobStatus::Paused => Some(false),
            JobStatus::Disabled | JobStatus::Other => None,
        },
    }
}

/// Whether it was made or switched on after that day's start, which it then
/// leaves out.
fn missed_its_first_day(schedule: &StrategySchedule) -> bool {
    schedule.enabled
        && system::engine_time(&schedule.since)
            .is_some_and(|since| en_in::time_hm(since.time()) >= schedule.start)
}

fn schedule_row(schedule: &StrategySchedule) -> ScheduleRow {
    let last = schedule.last.as_ref();
    let waits = schedule.waits_for.as_deref().filter(|_| schedule.enabled);
    let (state, tone) = if last.is_some_and(|last| !last.over) {
        (w::RUNNING, Tone::Good)
    } else if waits.is_some() {
        (w::WAITING, Tone::Warn)
    } else if schedule.enabled {
        (w::ON, Tone::Good)
    } else {
        (w::OFF, Tone::Plain)
    };
    let (words, went_wrong) = match (waits, last) {
        (Some(code), _) => (w::not_started(code).to_owned(), true),
        (None, None) if missed_its_first_day(schedule) => (w::FROM_NEXT_DAY.to_owned(), false),
        (None, None) => (w::NOT_STARTED_YET.to_owned(), false),
        (None, Some(last)) => {
            let at = system::engine_time(&last.at);
            let when = at.map_or_else(
                || w::NOT_KNOWN.to_owned(),
                |at| {
                    format!(
                        "{}, {}",
                        en_in::day_month(at.date()),
                        en_in::time_hm(at.time())
                    )
                },
            );
            let (what, went_wrong) = match (last.started, last.over, last.reason.as_deref()) {
                (true, false, _) => (w::STARTED, false),
                (true, true, None) => (w::STARTED_AND_STOPPED, false),
                (true, true, Some("user")) => (w::STOPPED_BY_YOU, false),
                (true, true, Some("restarted")) => (w::ENDED_WITH_APP, true),
                (true, true, Some(_)) => (w::ENDED_EARLY, true),
                (false, _, code) => (w::not_started(code.unwrap_or_default()), true),
            };
            (format!("{when}: {what}"), went_wrong)
        }
    };
    ScheduleRow {
        id: schedule.id,
        name: schedule
            .name
            .clone()
            .unwrap_or_else(|| w::DELETED_STRATEGY.to_owned()),
        trades: format!("{} on {}", schedule.symbol, schedule.exchange),
        times: w::times(&schedule.start, &schedule.stop),
        days: w::days(&schedule.days),
        enabled: schedule.enabled,
        state,
        tone,
        last: words,
        went_wrong,
    }
}

/// A rupee amount as the engine sends it, and how it looks.
fn amount(value: f64) -> (String, Tone) {
    let tone = if value > 0.0 {
        Tone::Good
    } else if value < 0.0 {
        Tone::Bad
    } else {
        Tone::Plain
    };
    let words = money::exact(value)
        .map_or_else(|| w::NOT_KNOWN.to_owned(), |value| en_in::rupees(value, 2));
    (words, tone)
}

fn report_side(side: &DaySide) -> ReportSide {
    let practice = side.account == "practice";
    let mut tiles = Vec::new();
    let mut figure = |label, (value, tone): (String, Tone), detail: Option<String>| {
        tiles.push(Line {
            label,
            value,
            detail,
            tone,
        });
    };
    let plain = |words: String| (words, Tone::Plain);
    if let Some(net) = side.net_pnl {
        figure(w::NET, amount(net), None);
    }
    figure(
        w::GROSS,
        side.gross_pnl
            .map_or_else(|| plain(w::NOT_KNOWN.to_owned()), amount),
        (side.unclear > 0).then(|| w::unclear(side.unclear)),
    );
    figure(
        w::CHARGES,
        plain(
            side.charges
                .map_or_else(|| w::NOT_KNOWN.to_owned(), |charges| amount(charges).0),
        ),
        None,
    );
    figure(
        w::TRADES,
        plain(w::count(side.trades)),
        Some(w::won_lost(side.won, side.lost)),
    );
    figure(w::FILLS, plain(w::count(side.fills)), None);
    for (label, trade) in [(w::BEST, &side.best), (w::WORST, &side.worst)] {
        if let Some(trade) = trade {
            figure(label, amount(trade.pnl), Some(trade.symbol.clone()));
        }
    }
    ReportSide {
        title: if practice { w::PRACTICE } else { w::BROKERS },
        tiles,
        parts_title: if practice {
            w::BY_STRATEGY
        } else {
            w::BY_ACCOUNT
        },
        // Beside an unknown result they would pass for the whole.
        parts: side
            .parts
            .iter()
            .filter(|_| side.gross_pnl.is_some())
            .map(|part| {
                let (made, tone) = amount(part.pnl);
                let trades = w::trades_won(part.trades, part.won);
                (w::source(&part.name), trades, made, tone)
            })
            .collect(),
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
    let last_run = alert.last_run_ms.and_then(moment_of_ms).map_or_else(
        || w::NOT_RUN_YET.to_owned(),
        |at| w::last_run(&system::moment_words(at)),
    );
    AlertRow {
        id: alert.id,
        enabled: alert.enabled,
        problem: alert.problem.clone(),
        found: alert
            .checked
            .zip(alert.matched)
            .filter(|(checked, _)| *checked > 0)
            .map(|(checked, matched)| w::found(matched, checked)),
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

/// A condition in words: `RSI (period 14) above 70`, `EMA 20 crosses above
/// EMA 50`.
#[must_use]
pub fn condition(condition: &ScanCondition) -> String {
    let (Some(indicator), Some(operator)) = (
        Indicator::from_code(&condition.indicator),
        Operator::from_code(&condition.operator),
    ) else {
        return w::OTHER_CONDITION.to_owned();
    };
    let setting = |name: &str, usual: &str| {
        let given = condition
            .params
            .get(name)
            .and_then(serde_json::Value::as_f64);
        given.map_or_else(|| usual.to_owned(), level)
    };
    // Those that compare with something of their own have no level to show.
    match (indicator, operator, condition.value) {
        (Indicator::MacdCrossover, Operator::Between, _)
        | (Indicator::EmaCross, Operator::Between, _) => {}
        (Indicator::MacdCrossover, ..) => return w::macd(words::scan_operator(operator)),
        (Indicator::EmaCross, ..) => {
            return w::ema(
                &setting("fast", "20"),
                words::scan_operator(operator),
                &setting("slow", "50"),
            );
        }
        (Indicator::PriceBreakout, Operator::Above, _) => {
            return w::breakout(true, &setting("days", "52"));
        }
        (Indicator::PriceBreakout, Operator::Below, _) => {
            return w::breakout(false, &setting("days", "52"));
        }
        (Indicator::BbSqueeze, Operator::Below, ScanLevel::Range(_)) => {
            return w::squeeze(&setting("squeeze_window", "120"));
        }
        (
            Indicator::NearSupport | Indicator::NearResistance,
            Operator::Above | Operator::Below,
            ScanLevel::One(at),
        ) => {
            return w::near(
                indicator == Indicator::NearSupport,
                &setting("pct", "1"),
                &level(at),
            );
        }
        _ => {}
    }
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

    fn row(more: serde_json::Value) -> ScheduleRow {
        let mut schedule = serde_json::json!({
            "id": 2, "enabled": true, "strategy": 7, "name": "Cross", "exchange": "NSE",
            "symbol": "ITC", "start": "09:20", "stop": "15:15",
            "days": ["mon", "tue", "wed", "thu", "fri"],
        });
        for (key, value) in more.as_object().expect("an object") {
            schedule[key] = value.clone();
        }
        schedule_row(&serde_json::from_value(schedule).expect("a schedule"))
    }

    #[test]
    fn a_schedule_says_when_it_runs_and_what_became_of_its_last_start() {
        let fresh = row(serde_json::json!({}));
        assert_eq!(fresh.name, "Cross");
        assert_eq!(fresh.trades, "ITC on NSE");
        assert_eq!(fresh.times, "09:20 to 15:15");
        assert_eq!(fresh.days, "Monday to Friday");
        assert_eq!(
            (fresh.state, fresh.last.as_str()),
            (w::ON, w::NOT_STARTED_YET)
        );

        let made_at = |at: &str| row(serde_json::json!({"since": at})).last;
        assert_eq!(made_at("2026-12-31T09:19:59+05:30"), w::NOT_STARTED_YET);
        assert_eq!(made_at("2026-12-31T09:20:07+05:30"), w::FROM_NEXT_DAY);

        let last = |started: bool, over: bool, reason: Option<&str>| {
            row(serde_json::json!({"last": {
                "day": "2026-12-31", "at": "2026-12-31T09:20:00+05:30",
                "started": started, "over": over, "reason": reason,
            }}))
        };
        let running = last(true, false, None);
        assert_eq!(running.state, w::RUNNING);
        assert_eq!(running.last, format!("31 Dec, 09:20: {}", w::STARTED));
        assert!(!last(true, true, None).went_wrong);
        assert!(!last(true, true, Some("user")).went_wrong);
        assert!(last(true, true, Some("restarted")).went_wrong);
        let missed = last(false, true, Some("missed"));
        assert!(missed.went_wrong && missed.last.ends_with(w::not_started("missed")));

        let waits = row(serde_json::json!({"waits_for": "prices_unavailable"}));
        assert_eq!((waits.state, waits.tone), (w::WAITING, Tone::Warn));
        // Off, nothing is waited for.
        let off = row(serde_json::json!({"enabled": false, "waits_for": "prices_unavailable"}));
        assert_eq!((off.state, off.went_wrong), (w::OFF, false));
        assert_eq!(
            row(serde_json::json!({"name": null})).name,
            w::DELETED_STRATEGY
        );
    }

    #[test]
    fn days_of_the_week_read_as_people_say_them() {
        let days =
            |codes: &[&str]| w::days(&codes.iter().map(|&c| c.to_owned()).collect::<Vec<_>>());
        assert_eq!(
            days(&["mon", "tue", "wed", "thu", "fri", "sat", "sun"]),
            "Every trading day"
        );
        assert_eq!(days(&["tue", "thu"]), "Tue, Thu");
        assert_eq!(days(&["fri"]), "Fri");
    }

    #[test]
    fn a_report_keeps_the_sides_apart_and_never_calls_an_unknown_charge_zero() {
        let day: DayReport = serde_json::from_value(serde_json::json!({
            "day": "2026-12-31",
            "sides": [
                {"account": "practice", "fills": 4, "trades": 2, "won": 1, "lost": 1,
                 "gross_pnl": 1250.5, "charges": 50.5, "net_pnl": 1200.0,
                 "best": {"symbol": "ITC", "pnl": 1500.5}, "worst": {"symbol": "SBIN", "pnl": -250.0},
                 "parts": [{"name": "Cross", "trades": 2, "won": 1, "pnl": 1250.5}]},
                {"account": "live", "fills": 1, "trades": 1, "won": 0, "lost": 1,
                 "gross_pnl": -10.0, "charges": null, "net_pnl": null,
                 "best": null, "worst": null, "parts": []},
            ],
        }))
        .expect("a report");
        let sides = report(&day);
        assert_eq!((sides[0].title, sides[1].title), (w::PRACTICE, w::BROKERS));
        let value = |side: &ReportSide, label: &str| {
            let tile = side.tiles.iter().find(|tile| tile.label == label);
            tile.map(|tile| (tile.value.clone(), tile.tone))
        };
        assert_eq!(
            value(&sides[0], w::NET),
            Some(("\u{20b9}1,200.00".to_owned(), Tone::Good))
        );
        assert_eq!(value(&sides[1], w::NET), None);
        assert_eq!(
            value(&sides[1], w::CHARGES),
            Some((w::NOT_KNOWN.to_owned(), Tone::Plain))
        );
        assert_eq!(
            value(&sides[1], w::GROSS).map(|(_, tone)| tone),
            Some(Tone::Bad)
        );
        assert_eq!(sides[0].parts[0].1, "2 trades, 1 won");
    }

    #[test]
    fn a_result_that_cant_be_worked_out_is_said_to_be_unknown() {
        let day: DayReport = serde_json::from_value(serde_json::json!({
            "day": "2026-12-31",
            "sides": [{"account": "live", "fills": 3, "trades": 1, "won": 1, "lost": 0,
                "unclear": 1, "gross_pnl": null, "charges": 3.0, "net_pnl": null,
                "best": null, "worst": null,
                "parts": [{"name": "upstox:main", "trades": 1, "won": 1, "pnl": 50.0}]}],
        }))
        .expect("a report");
        let side = &report(&day)[0];
        let gross = side.tiles.iter().find(|tile| tile.label == w::GROSS);
        let gross = gross.expect("the tile");
        assert_eq!(gross.value, w::NOT_KNOWN);
        assert_eq!(gross.detail.as_deref(), Some("1 order can't be worked out"));
        assert!(side.parts.is_empty());
    }

    #[test]
    fn a_condition_that_compares_with_itself_shows_no_level() {
        let say = |indicator: &str, operator: &str, value: serde_json::Value, params| {
            condition(
                &serde_json::from_value(serde_json::json!({
                    "indicator": indicator, "operator": operator, "value": value, "params": params,
                }))
                .expect("a condition"),
            )
        };
        let none = || serde_json::json!({});
        assert_eq!(
            say("macd_crossover", "crosses_above", 0.into(), none()),
            "MACD crosses above its signal line"
        );
        assert_eq!(
            say(
                "ema_cross",
                "above",
                0.into(),
                serde_json::json!({"fast": 9})
            ),
            "EMA 9 above EMA 50"
        );
        assert_eq!(
            say(
                "price_breakout",
                "above",
                0.into(),
                serde_json::json!({"days": 20})
            ),
            "Close above the highest close of the 20 candles before it"
        );
        assert_eq!(
            say("bb_squeeze", "below", serde_json::json!([0, 0]), none()),
            "Bollinger Bands near their narrowest in 120 candles"
        );
        assert_eq!(
            say("near_support", "below", 1500.into(), none()),
            "Within 1% of support at 1,500"
        );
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
