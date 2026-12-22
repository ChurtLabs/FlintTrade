//! The Automation window: the strategies, scheduled jobs and scan alerts the
//! engine keeps, and the day's order audit.
//!
//! It replaces the React terminal's Automate page (its Monitors, Strategies,
//! Schedules and Logs sections) and its Strategy Monitor widget; see
//! `docs/desk-automation.md` for what was kept, merged, cut and left for
//! later. It is a window of its own, as the Journal is, because the Automate
//! page was a page of its own with its own sections, not a settings page.
//! It reads the engine on this computer through the desk's engine link,
//! with the session the System section signs in with, and writes nothing:
//!
//! - `GET /api/v1/strategies`: the uploaded strategies and their processes;
//! - `GET /api/v1/strategies/<id>/logs`: one strategy's log, when asked;
//! - `GET /api/v1/backtest/strategies/running`: the strategies running
//!   inside the engine;
//! - `GET /api/v1/cron/jobs`: the scheduled jobs;
//! - `GET /v1/scan-alerts`: the scan alerts;
//! - `GET /v1/audit/events`: a day's order and safety audit, a page at a
//!   time.
//!
//! Nothing here starts, stops, pauses, resumes, arms or changes a strategy,
//! a job or an alert, and nothing here sends, changes or cancels an order:
//! those stay in the terminal for now. Without a session (signed out, engine
//! not running) the window says so and shows nothing read; it never
//! makes one up. The saved scans' alerts stay in the Automation widget.
//!
//! Every word and figure comes from [`flinttrade_view::automation`]. The
//! window's contents are an NSH page ([`crate::screen_host`]) inside the
//! GPUI Kit window, which keeps its Practice frame and its Close shortcut;
//! the view keeps every read and works out the page, and a press on the
//! page comes back here.

use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{LogLine, Look, Page},
};
use flinttrade_view::automation::{self as model, Automation, LogLine as ModelLine};
use flinttrade_view::en_in;
use flinttrade_view::engine::{AuditDay, AuditEvent, StrategyLog};
use flinttrade_view::system::AuditRow;
use flinttrade_view::words::automation as w;
use gpui_kit::*;
use time::Date;

use crate::{
    app::Desk,
    engine::{
        EngineLink, LinkState, POLL, Reader,
        client::{AutomationSnapshot, LinkError, Part},
        now_ist,
    },
    page::{Builder, button, column, note, noted, state_tone, tab},
    screen_host::{self, Mount, ScreenPanel},
    settings_panel::Section,
    shortcuts::{AUTOMATION_CONTEXT, CloseAutomation},
};

/// The window's tabs, in the order the terminal's Automate page listed its
/// sections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// The uploaded strategies and the ones running inside the engine.
    Strategies,
    /// The scheduled jobs.
    Schedules,
    /// The scan alerts.
    ScanAlerts,
    /// A day's order and safety audit.
    ExecutionLog,
}

impl Tab {
    const ALL: [Self; 4] = [
        Self::Strategies,
        Self::Schedules,
        Self::ScanAlerts,
        Self::ExecutionLog,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Strategies => w::STRATEGIES,
            Self::Schedules => w::SCHEDULES,
            Self::ScanAlerts => w::SCAN_ALERTS,
            Self::ExecutionLog => w::EXECUTION_LOG,
        }
    }
}

/// Where a read of one strategy's log stands.
enum Log {
    Reading,
    Read(StrategyLog),
    Gone,
    NotAllowed,
    NotOpen,
    Unreadable,
}

/// The strategy whose log is open, and its read.
struct OpenLog {
    id: String,
    log: Log,
    _task: Option<Task<()>>,
}

/// Where the day's audit stands.
enum Audit {
    /// Not read: no session, or the tab not shown yet.
    Idle,
    /// The first page is on its way.
    Reading,
    /// Pages read so far, newest first, and the day's count.
    Read { events: Vec<AuditEvent>, total: u64 },
    /// The session may not read the audit.
    NotAllowed,
    /// The engine has not opened its audit.
    NotOpen,
    /// The engine answered something the desk cannot read.
    Unreadable,
}

/// The Automation window's root view.
pub struct AutomationView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    tab: Tab,
    /// The last answer, with the link generation it was read with.
    read: Option<(u64, AutomationSnapshot)>,
    unreadable: bool,
    reading: Option<Task<()>>,
    _poll: Task<()>,
    show_system: bool,
    log: Option<OpenLog>,
    day: Date,
    audit: Audit,
    /// The generation the audit was read with.
    audit_with: Option<u64>,
    audit_task: Option<Task<()>>,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl AutomationView {
    /// The window on the running desk. Reads at once when the engine link
    /// has a session, again every [`POLL`], and whenever the session
    /// changes.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let engine = desk.read(cx).engine.clone();
        let appearance = desk.read(cx).appearance.clone();
        let subs = vec![
            cx.observe(&engine, |this, _, cx| this.follow_link(cx)),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |this, cx| this.poll_lists(cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            desk,
            focus,
            tab: Tab::Strategies,
            read: None,
            unreadable: false,
            reading: None,
            _poll: poll,
            show_system: false,
            log: None,
            day: now_ist().date(),
            audit: Audit::Idle,
            audit_with: None,
            audit_task: None,
            mount: None,
            _subs: subs
                .into_iter()
                .chain(crate::practice_frame::follow(cx))
                .collect(),
        };
        this.follow_link(cx);
        this
    }

    fn link(&self, cx: &App) -> Entity<EngineLink> {
        self.desk.read(cx).engine.clone()
    }

    /// Reads again when the session changed; forgets what was read when
    /// there is none, so a signed-out desk shows nothing read.
    fn follow_link(&mut self, cx: &mut Context<'_, Self>) {
        let reader = self.link(cx).read(cx).reader();
        match reader {
            Some(reader) => {
                let current = self.read.as_ref().map(|(g, _)| *g);
                if current != Some(reader.generation) && self.reading.is_none() {
                    self.read_lists(cx);
                }
                if self.tab == Tab::ExecutionLog && self.audit_with != Some(reader.generation) {
                    self.read_audit(cx);
                }
            }
            None => self.forget(),
        }
        cx.notify();
    }

    fn forget(&mut self) {
        self.read = None;
        self.reading = None;
        self.unreadable = false;
        self.log = None;
        self.audit = Audit::Idle;
        self.audit_with = None;
        self.audit_task = None;
    }

    /// The reader for a request, or `None` with the link asked to look again
    /// (a session that ran out is noticed there).
    fn reader(&self, cx: &mut Context<'_, Self>) -> Option<Reader> {
        let link = self.link(cx);
        let reader = link.read(cx).reader();
        if reader.is_none() {
            link.update(cx, |link, cx| link.refresh(cx));
        }
        reader
    }

    /// A read failed: the link follows an ended session or a stopped engine.
    fn failed(&self, generation: u64, error: &LinkError, cx: &mut Context<'_, Self>) {
        let link = self.link(cx);
        link.update(cx, |link, cx| link.read_failed(generation, error, cx));
    }

    fn current(&self, generation: u64, cx: &App) -> bool {
        self.link(cx).read(cx).reader().map(|r| r.generation) == Some(generation)
    }

    /// The poll's read: only while signed in, so a signed-out window asks
    /// the engine nothing.
    fn poll_lists(&mut self, cx: &mut Context<'_, Self>) {
        if self.reading.is_none() && self.link(cx).read(cx).reader().is_some() {
            self.read_lists(cx);
        }
    }

    /// Reads the strategies, runners, jobs and scan alerts.
    fn read_lists(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            self.forget();
            cx.notify();
            return;
        };
        let generation = reader.generation;
        let now = now_ist();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.automation(&reader.session, now) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if this.current(generation, cx) {
                    match result {
                        Ok(snapshot) => {
                            this.unreadable = false;
                            this.read = Some((generation, snapshot));
                        }
                        Err(error) => {
                            this.unreadable = matches!(error, LinkError::Unreadable(_));
                            this.failed(generation, &error, cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Opens one strategy's log and reads it, or closes it when it is open.
    fn toggle_log(&mut self, id: String, cx: &mut Context<'_, Self>) {
        if self.log.as_ref().is_some_and(|l| l.id == id) {
            self.log = None;
            cx.notify();
            return;
        }
        self.read_log(id, cx);
    }

    fn read_log(&mut self, id: String, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            self.log = None;
            cx.notify();
            return;
        };
        let generation = reader.generation;
        let asked = id.clone();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.strategy_log(&reader.session, &asked) });
        let task = cx.spawn({
            let id = id.clone();
            async move |this, cx| {
                let result = job.await;
                let _ = this.update(cx, |this, cx| {
                    if !this.log.as_ref().is_some_and(|l| l.id == id) {
                        return;
                    }
                    let log = match result {
                        Ok(Some(Part::Read(log))) => Log::Read(log),
                        Ok(None) => Log::Gone,
                        Ok(Some(Part::NotAllowed)) => Log::NotAllowed,
                        Ok(Some(Part::NotOpen)) => Log::NotOpen,
                        Err(error) => {
                            this.failed(generation, &error, cx);
                            Log::Unreadable
                        }
                    };
                    if let Some(open) = this.log.as_mut().filter(|l| l.id == id) {
                        open._task = None;
                        open.log = log;
                    }
                    cx.notify();
                });
            }
        });
        self.log = Some(OpenLog {
            id,
            log: Log::Reading,
            _task: Some(task),
        });
        cx.notify();
    }

    /// Reads the first page of the chosen day's audit.
    fn read_audit(&mut self, cx: &mut Context<'_, Self>) {
        self.audit = Audit::Reading;
        self.read_audit_page(0, cx);
    }

    /// Reads one page of the chosen day's audit from `offset`, adding it to
    /// what was read when `offset` is past the start.
    fn read_audit_page(&mut self, offset: u64, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            self.audit = Audit::Idle;
            self.audit_with = None;
            cx.notify();
            return;
        };
        let generation = reader.generation;
        self.audit_with = Some(generation);
        let day = self.day;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.audit_page(&reader.session, day, offset) });
        self.audit_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.audit_task = None;
                if this.day != day || !this.current(generation, cx) {
                    return;
                }
                this.audit = match (result, std::mem::replace(&mut this.audit, Audit::Idle)) {
                    (Ok(Part::Read(page)), Audit::Read { mut events, .. }) if offset > 0 => {
                        events.extend(page.logs);
                        Audit::Read {
                            events,
                            total: page.total,
                        }
                    }
                    (Ok(Part::Read(page)), _) => Audit::Read {
                        events: page.logs,
                        total: page.total,
                    },
                    (Ok(Part::NotAllowed), _) => Audit::NotAllowed,
                    (Ok(Part::NotOpen), _) => Audit::NotOpen,
                    (Err(error), _) => {
                        this.failed(generation, &error, cx);
                        Audit::Unreadable
                    }
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show_tab(&mut self, tab: Tab, cx: &mut Context<'_, Self>) {
        self.tab = tab;
        if tab == Tab::ExecutionLog && matches!(self.audit, Audit::Idle) {
            self.read_audit(cx);
        }
        cx.notify();
    }

    fn show_day(&mut self, day: Date, cx: &mut Context<'_, Self>) {
        self.day = day.min(now_ist().date());
        self.read_audit(cx);
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        self.read_lists(cx);
        if let Some(id) = self.log.as_ref().map(|l| l.id.clone()) {
            self.read_log(id, cx);
        }
        if self.tab == Tab::ExecutionLog {
            self.read_audit(cx);
        }
    }

    fn open_system(&mut self, cx: &mut Context<'_, Self>) {
        self.desk
            .update(cx, |d, cx| d.open_settings_at(Section::System, cx));
    }
}

/// What the window's buttons, tabs and cells press.
mod press {
    pub const OPEN_SYSTEM: &str = "open-system";
    pub const REFRESH: &str = "refresh";
    pub const TAB: &str = "tab:";
    pub const LOG: &str = "log:";
    pub const SYSTEM_JOBS: &str = "system-jobs";
    pub const DAY_BEFORE: &str = "day-before";
    pub const DAY_AFTER: &str = "day-after";
    pub const TODAY: &str = "today";
    pub const AUDIT_MORE: &str = "audit-more";
}

/// A section's heading and what it holds.
fn section(b: &mut Builder, id: &str, title: &str, detail: &str) {
    b.heading(&format!("{id}-heading"), title, None)
        .quiet(&format!("{id}-detail"), detail);
}

/// A part the engine did not let the desk read, in words.
fn refused<T>(b: &mut Builder, id: &str, part: &Part<T>) {
    let words = match part {
        Part::NotAllowed => w::NOT_ALLOWED,
        Part::NotOpen | Part::Read(_) => w::NOT_OPEN,
    };
    b.quiet(id, words);
}

/// A table of `columns` and `rows`.
fn table(columns: Vec<Column>, rows: Vec<Vec<Cell>>) -> Table {
    Table { columns, rows }
}

/// The uploaded strategies, each with Show log or Hide log, then the open
/// log; and the strategies running inside the engine.
fn strategies(b: &mut Builder, snapshot: &AutomationSnapshot, log: Option<&OpenLog>) {
    let model = model_of(snapshot);
    section(b, "uploaded", w::UPLOADED_HEADING, w::UPLOADED_DETAIL);
    match &snapshot.strategies {
        Part::Read(_) => {
            let rows = model.strategy_rows();
            if rows.is_empty() {
                b.quiet("uploaded-none", w::NO_UPLOADED);
            } else {
                let open = log.map(|l| l.id.as_str());
                let cells = rows
                    .iter()
                    .map(|row| {
                        let label = if open == Some(row.id.as_str()) {
                            w::HIDE_LOG
                        } else {
                            w::SHOW_LOG
                        };
                        vec![
                            noted(row.name.clone(), row.figures.clone(), Tone::Plain),
                            Cell::toned(row.state, state_tone(row.tone)),
                            Cell::toned(row.detail.clone().unwrap_or_default(), Tone::Muted),
                            Cell::press(label, format!("{}{}", press::LOG, row.id)),
                        ]
                    })
                    .collect();
                b.table(
                    "uploaded-rows",
                    table(
                        vec![
                            column(w::STRATEGIES, 240.0, false),
                            column("", 140.0, false),
                            column("", 160.0, true),
                            column("", 100.0, false),
                        ],
                        cells,
                    ),
                );
                if let Some(open) = log {
                    let name = rows
                        .iter()
                        .find(|r| r.id == open.id)
                        .map_or_else(|| open.id.clone(), |r| r.name.clone());
                    b.heading("log-heading", &name, None);
                    open_log(b, &open.log);
                }
            }
        }
        part => refused(b, "uploaded-refused", part),
    }
    b.rule("strategies-rule");
    section(b, "runners", w::RUNNERS_HEADING, w::RUNNERS_DETAIL);
    match &snapshot.runners {
        Part::Read(_) => {
            let rows = model.runner_rows();
            if rows.is_empty() {
                b.quiet("runners-none", w::NO_RUNNERS);
            } else {
                let cells = rows
                    .into_iter()
                    .map(|row| {
                        vec![
                            noted(row.name, Some(row.exchange), Tone::Plain),
                            Cell::toned(row.state, state_tone(row.tone)),
                            Cell::plain(row.ticks),
                            Cell::toned(row.warning.unwrap_or_default(), Tone::Warn),
                        ]
                    })
                    .collect();
                let ticks = Column {
                    numbers: true,
                    ..column("", 160.0, false)
                };
                b.table(
                    "runners-rows",
                    table(
                        vec![
                            column("", 240.0, false),
                            column("", 140.0, false),
                            ticks,
                            column("", 160.0, true),
                        ],
                        cells,
                    ),
                );
            }
        }
        part => refused(b, "runners-refused", part),
    }
}

/// An open strategy log, as far as it was read.
fn open_log(b: &mut Builder, log: &Log) {
    match log {
        Log::Reading => {
            b.quiet("log", w::READING_LOG);
        }
        Log::Read(log) => {
            let lines = model::log_lines(log);
            if lines.is_empty() {
                b.quiet("log", w::LOG_EMPTY);
            } else {
                b.lines(
                    "log-lines",
                    lines
                        .into_iter()
                        .map(|l: ModelLine| LogLine {
                            time: l.time,
                            level: l.level.map(str::to_owned),
                            text: l.message,
                            tone: state_tone(l.tone),
                        })
                        .collect(),
                );
            }
        }
        Log::Gone => {
            b.quiet("log", w::LOG_GONE);
        }
        Log::NotAllowed => {
            b.quiet("log", w::NOT_ALLOWED);
        }
        Log::NotOpen => {
            b.quiet("log", w::NOT_OPEN);
        }
        Log::Unreadable => {
            b.warning("log", w::UNREADABLE);
        }
    }
}

/// The scheduled jobs, with Show or Hide system jobs when there are any.
fn schedules(b: &mut Builder, snapshot: &AutomationSnapshot, show_system: bool) {
    let model = model_of(snapshot);
    section(b, "jobs", w::JOBS_HEADING, w::JOBS_DETAIL);
    match &snapshot.jobs {
        Part::Read(list) if list.jobs.is_empty() => {
            b.quiet("jobs-none", w::NO_JOBS);
        }
        Part::Read(_) => {
            if model.system_jobs() > 0 {
                let label = if show_system {
                    w::HIDE_SYSTEM
                } else {
                    w::SHOW_SYSTEM
                };
                b.controls(
                    "jobs-system",
                    vec![button(press::SYSTEM_JOBS, label, Look::Outline, false)],
                );
            }
            let cells = model
                .job_rows(show_system)
                .into_iter()
                .map(|row| {
                    let description = (!row.description.is_empty()).then_some(row.description);
                    vec![
                        noted(row.name, description, Tone::Plain),
                        noted(
                            row.state,
                            Some(row.schedule.to_owned()),
                            state_tone(row.tone),
                        ),
                        noted(row.last_run, Some(row.runs), Tone::Plain),
                        Cell::toned(row.failures.unwrap_or_default(), Tone::Bad),
                    ]
                })
                .collect();
            b.table(
                "jobs-rows",
                table(
                    vec![
                        column(w::JOB, 300.0, false),
                        column("", 110.0, false),
                        column(w::LAST_RUN, 200.0, true),
                        column("", 140.0, false),
                    ],
                    cells,
                ),
            );
        }
        part => refused(b, "jobs-refused", part),
    }
}

/// The scan alerts the engine keeps.
fn scan_alerts(b: &mut Builder, snapshot: &AutomationSnapshot) {
    let model = model_of(snapshot);
    section(b, "alerts", w::ALERTS_HEADING, w::ALERTS_DETAIL);
    match &snapshot.alerts {
        Part::Read(_) => {
            let rows = model.alert_rows();
            if rows.is_empty() {
                b.quiet("alerts-none", w::NO_ALERTS);
            } else {
                let cells = rows
                    .into_iter()
                    .map(|row| {
                        vec![
                            noted(row.name, Some(row.scope), Tone::Plain),
                            Cell::toned(row.state, state_tone(row.tone)),
                            noted(row.conditions.join("; "), Some(row.cadence), Tone::Plain),
                            Cell::toned(w::last_run(&row.last_run), Tone::Muted),
                        ]
                    })
                    .collect();
                b.table(
                    "alerts-rows",
                    table(
                        vec![
                            column("", 300.0, false),
                            column("", 60.0, false),
                            column("", 240.0, true),
                            column("", 160.0, false),
                        ],
                        cells,
                    ),
                );
            }
        }
        part => refused(b, "alerts-refused", part),
    }
}

/// The day's order and safety audit, with the day's arrows and Load more.
fn execution_log(b: &mut Builder, day: Date, today: Date, busy: bool, audit: &Audit) {
    section(b, "audit", w::AUDIT_HEADING, w::AUDIT_DETAIL);
    let mut nav = vec![
        button(
            press::DAY_BEFORE,
            w::PREVIOUS_DAY,
            Look::Outline,
            busy || day.previous_day().is_none(),
        ),
        note(en_in::date(day), Tone::Plain),
        button(
            press::DAY_AFTER,
            w::NEXT_DAY,
            Look::Outline,
            busy || day >= today,
        ),
    ];
    if day != today {
        nav.push(button(press::TODAY, w::TODAY, Look::Ghost, busy));
    }
    b.controls("audit-day", nav);
    match audit {
        Audit::Idle | Audit::Reading => {
            b.quiet("audit-body", w::READING);
        }
        Audit::NotAllowed => {
            b.quiet("audit-body", w::NOT_ALLOWED);
        }
        Audit::NotOpen => {
            b.quiet("audit-body", w::NOT_OPEN);
        }
        Audit::Unreadable => {
            b.warning("audit-body", w::UNREADABLE);
        }
        Audit::Read { events, .. } if events.is_empty() => {
            b.quiet("audit-body", w::NO_EVENTS);
        }
        Audit::Read { events, total } => {
            let page = AuditDay {
                logs: events.clone(),
                total: *total,
            };
            let cells = model::audit(&page)
                .into_iter()
                .map(|row: AuditRow| {
                    vec![
                        Cell::plain(row.time),
                        Cell::toned(row.event, state_tone(row.tone)),
                        Cell::plain(row.details),
                    ]
                })
                .collect();
            let time = Column {
                numbers: true,
                ..column(w::TIME, 90.0, false)
            };
            b.quiet("audit-shown", model::audit_shown(events.len(), *total))
                .table(
                    "audit-rows",
                    table(
                        vec![
                            time,
                            column(w::EVENT, 200.0, false),
                            column(w::DETAILS, 240.0, true),
                        ],
                        cells,
                    ),
                );
            let shown = u64::try_from(events.len()).unwrap_or(u64::MAX);
            if shown < *total {
                b.controls(
                    "audit-more",
                    vec![button(press::AUDIT_MORE, w::LOAD_MORE, Look::Outline, busy)],
                );
            }
        }
    }
}

/// What stays in the terminal for now, listed so nobody looks for it here.
fn later(b: &mut Builder) {
    let items = [
        w::LATER_STRATEGIES,
        w::LATER_RUNNERS,
        w::LATER_JOBS,
        w::LATER_ALERTS,
        w::LATER_TRIGGERS,
        w::LATER_PRICE_ALERTS,
        w::LATER_REPORT,
        w::LATER_SCHEDULES,
        w::LATER_OVERNIGHT,
    ];
    b.rule("later-rule");
    section(b, "later", w::LATER_HEADING, w::LATER_DETAIL);
    b.table(
        "later-rows",
        table(
            vec![column("", 300.0, true)],
            items.into_iter().map(|i| vec![Cell::plain(i)]).collect(),
        ),
    );
}

/// The page while there is no session: what is wrong and the way to the
/// System section.
fn signed_out(state: LinkState) -> Page {
    let (headline, detail) = match state {
        LinkState::NotRunning => (w::NOT_RUNNING, w::NOT_RUNNING_DETAIL),
        LinkState::SessionEnded => (w::SESSION_ENDED, w::SESSION_ENDED_DETAIL),
        _ => (w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
    };
    let mut b = Builder::window();
    b.title("title", w::TITLE)
        .heading("headline", headline, None)
        .text("detail", detail, Tone::Muted)
        .controls(
            "open-system",
            vec![button(
                press::OPEN_SYSTEM,
                w::OPEN_SYSTEM,
                Look::Primary,
                false,
            )],
        );
    b.finish()
}

/// The view model over what was read.
fn model_of(snapshot: &AutomationSnapshot) -> Automation<'_> {
    Automation {
        strategies: snapshot.strategies.read(),
        runners: snapshot.runners.read(),
        jobs: snapshot.jobs.read(),
        alerts: snapshot.alerts.read(),
    }
}

impl Focusable for AutomationView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl AutomationView {
    /// The window's page: signed out, what is wrong; else the header, the
    /// tab shown and what stays in the terminal.
    fn page(&self, cx: &App) -> Page {
        let link = self.link(cx);
        let Some(reader) = link.read(cx).reader() else {
            return signed_out(link.read(cx).state());
        };
        let snapshot = self
            .read
            .as_ref()
            .filter(|(g, _)| *g == reader.generation)
            .map(|(_, s)| s);
        let mut b = Builder::window();
        b.title("title", w::TITLE);
        let mut actions = vec![button(
            press::REFRESH,
            w::REFRESH,
            Look::Outline,
            self.reading.is_some(),
        )];
        if let Some(snapshot) = snapshot {
            actions.push(note(
                w::read_at(&en_in::clock(snapshot.read_at)),
                Tone::Muted,
            ));
        }
        b.controls("actions", actions)
            .quiet("read-only", w::READ_ONLY_NOTE);
        if self.unreadable {
            b.warning("unreadable", w::UNREADABLE);
        }
        let tiles = snapshot.map(|s| model_of(s).tiles()).unwrap_or_default();
        if !tiles.is_empty() {
            b.tiles("tiles", &tiles);
        }
        b.controls(
            "tabs",
            Tab::ALL
                .iter()
                .enumerate()
                .map(|(i, &t)| tab(&format!("{}{i}", press::TAB), t.name(), t == self.tab))
                .collect(),
        )
        .rule("tabs-rule");
        match (self.tab, snapshot) {
            (Tab::ExecutionLog, _) => execution_log(
                &mut b,
                self.day,
                now_ist().date(),
                self.audit_task.is_some(),
                &self.audit,
            ),
            (_, None) => {
                b.quiet("reading", w::READING);
            }
            (Tab::Strategies, Some(s)) => strategies(&mut b, s, self.log.as_ref()),
            (Tab::Schedules, Some(s)) => schedules(&mut b, s, self.show_system),
            (Tab::ScanAlerts, Some(s)) => scan_alerts(&mut b, s),
        }
        later(&mut b);
        b.finish()
    }
}

impl ScreenPanel for AutomationView {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let Action::Press { id } = action else {
            return;
        };
        if let Some(i) = id.strip_prefix(press::TAB) {
            if let Some(&t) = i.parse::<usize>().ok().and_then(|i| Tab::ALL.get(i)) {
                self.show_tab(t, cx);
            }
            return;
        }
        if let Some(strategy) = id.strip_prefix(press::LOG) {
            self.toggle_log(strategy.to_owned(), cx);
            return;
        }
        let day = self.day;
        match id.as_str() {
            press::OPEN_SYSTEM => self.open_system(cx),
            press::REFRESH if self.reading.is_none() => self.refresh(cx),
            press::SYSTEM_JOBS => {
                self.show_system = !self.show_system;
                cx.notify();
            }
            press::DAY_BEFORE if self.audit_task.is_none() => {
                if let Some(before) = day.previous_day() {
                    self.show_day(before, cx);
                }
            }
            press::DAY_AFTER if self.audit_task.is_none() && day < now_ist().date() => {
                if let Some(after) = day.next_day() {
                    self.show_day(after, cx);
                }
            }
            press::TODAY if self.audit_task.is_none() => self.show_day(now_ist().date(), cx),
            press::AUDIT_MORE if self.audit_task.is_none() => {
                if let Audit::Read { events, total } = &self.audit {
                    let shown = u64::try_from(events.len()).unwrap_or(u64::MAX);
                    if shown < *total {
                        self.read_audit_page(shown, cx);
                    }
                }
            }
            _ => {}
        }
    }
}

impl Render for AutomationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("automation")
            .key_context(AUTOMATION_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseAutomation, window, _| window.remove_window())
            .size_full()
            .child(shown)
            .into_any_element();
        crate::practice_frame::frame(content, look)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn every_tab_has_a_name_in_the_terminal_order() {
        let names: Vec<&str> = Tab::ALL.iter().map(|t| t.name()).collect();
        assert_eq!(
            names,
            [
                w::STRATEGIES,
                w::SCHEDULES,
                w::SCAN_ALERTS,
                w::EXECUTION_LOG
            ]
        );
    }

    use flinttrade_screens::tracking::page::{Control, Part as Block};
    use flinttrade_view::engine::StrategyList;

    fn find<'a>(page: &'a Page, id: &str) -> Option<&'a Block> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    fn snapshot(strategies: Part<StrategyList>) -> AutomationSnapshot {
        AutomationSnapshot {
            strategies,
            runners: Part::NotOpen,
            jobs: Part::NotAllowed,
            alerts: Part::NotOpen,
            read_at: now_ist(),
        }
    }

    #[::core::prelude::v1::test]
    fn signed_out_says_why_and_offers_the_system_section() {
        let page = signed_out(LinkState::NotRunning);
        assert!(matches!(
            find(&page, "headline"),
            Some(Block::Heading { text, .. }) if text == w::NOT_RUNNING
        ));
        assert!(matches!(
            find(&page, "open-system"),
            Some(Block::Controls { controls })
                if controls[0] == button(press::OPEN_SYSTEM, w::OPEN_SYSTEM, Look::Primary, false)
        ));
    }

    #[::core::prelude::v1::test]
    fn a_refused_part_says_so_and_shows_nothing_read() {
        let mut b = Builder::window();
        strategies(&mut b, &snapshot(Part::NotAllowed), None);
        schedules(&mut b, &snapshot(Part::NotAllowed), false);
        let page = b.finish();
        assert!(matches!(
            find(&page, "uploaded-refused"),
            Some(Block::Text { text, .. }) if text == w::NOT_ALLOWED
        ));
        assert!(matches!(
            find(&page, "runners-refused"),
            Some(Block::Text { text, .. }) if text == w::NOT_OPEN
        ));
        assert!(matches!(
            find(&page, "jobs-refused"),
            Some(Block::Text { text, .. }) if text == w::NOT_ALLOWED
        ));
        assert!(find(&page, "uploaded-rows").is_none());
    }

    #[::core::prelude::v1::test]
    fn a_strategy_offers_its_log_and_an_open_log_shows_under_the_list() {
        let list: StrategyList = serde_json::from_value(serde_json::json!({
            "strategies": [{ "strategy_id": "s1", "name": "Iron fly", "state": "running" }]
        }))
        .expect("a list");
        let read = snapshot(Part::Read(list));
        let mut b = Builder::window();
        strategies(&mut b, &read, None);
        let page = b.finish();
        let Some(Block::Table { table }) = find(&page, "uploaded-rows") else {
            panic!("the strategies");
        };
        assert_eq!(table.rows[0][0].text, "Iron fly");
        assert_eq!(table.rows[0][3].text, w::SHOW_LOG);
        assert_eq!(table.rows[0][3].press.as_deref(), Some("log:s1"));
        let open = OpenLog {
            id: "s1".to_owned(),
            log: Log::Gone,
            _task: None,
        };
        let mut b = Builder::window();
        strategies(&mut b, &read, Some(&open));
        let page = b.finish();
        let Some(Block::Table { table }) = find(&page, "uploaded-rows") else {
            panic!("the strategies");
        };
        assert_eq!(table.rows[0][3].text, w::HIDE_LOG);
        assert!(matches!(
            find(&page, "log"),
            Some(Block::Text { text, .. }) if text == w::LOG_GONE
        ));
    }

    #[::core::prelude::v1::test]
    fn the_day_arrows_stop_at_today_and_wait_for_a_read() {
        let today = now_ist().date();
        let day_controls = |day, busy| {
            let mut b = Builder::window();
            execution_log(&mut b, day, today, busy, &Audit::Reading);
            match find(&b.finish(), "audit-day") {
                Some(Block::Controls { controls }) => controls.clone(),
                _ => Vec::new(),
            }
        };
        let disabled = |controls: &[Control], id: &str| {
            controls
                .iter()
                .any(|c| matches!(c, Control::Button { id: i, disabled: true, .. } if i == id))
        };
        let now = day_controls(today, false);
        assert!(disabled(&now, press::DAY_AFTER));
        assert!(!disabled(&now, press::DAY_BEFORE));
        assert_eq!(now.len(), 3, "no Today on today");
        let before = today.previous_day().expect("a day before");
        let earlier = day_controls(before, false);
        assert!(!disabled(&earlier, press::DAY_AFTER));
        assert_eq!(earlier.len(), 4);
        let busy = day_controls(before, true);
        assert!(disabled(&busy, press::DAY_BEFORE) && disabled(&busy, press::DAY_AFTER));
    }
}
