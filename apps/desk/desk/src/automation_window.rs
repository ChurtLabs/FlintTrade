//! The Automation window: the strategies that start and stop on a schedule,
//! the scan alerts, how the day went, what FlintTrade told, the engine's own
//! jobs and the day's order audit. An engine with Python also lists its
//! uploaded strategies, each with its log, and the ones it runs inside.
//!
//! A scan alert only tells, and a schedule starts a saved strategy on the
//! Practice account alone: nothing here places a real order. Each change is
//! sent once, on the user's press; when its answer is lost the page says so,
//! and only the list says what became of it.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks worked
//! out here from what was read. The forms are in
//! [`crate::automation_form`].

use flinttrade_desk_core::automate::Change;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{LogLine, Look, Page, StoryEntry},
};
use flinttrade_view::automation::{self as model, Automation, LogLine as ModelLine};
use flinttrade_view::en_in;
use flinttrade_view::engine::{AuditDay, AuditEvent, AutomationNotice, DayReport, StrategyLog};
use flinttrade_view::system::{AuditRow, engine_time};
use flinttrade_view::words::automation as w;
use gpui_kit::*;
use time::Date;

use crate::{
    app::Desk,
    automation_form::{self, Asks, Form},
    engine::{
        EngineLink, LinkState, POLL, Reader,
        client::{AutomationSnapshot, Kept, LinkError, Part},
        now_ist,
    },
    page::{Builder, button, column, note, noted, state_tone, tab},
    screen_host::{self, Mount, ScreenPanel},
    settings_panel::Section,
    shortcuts::{AUTOMATION_CONTEXT, CloseAutomation},
};

/// The window's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// The strategies on a schedule, and the engine's own jobs.
    Schedules,
    /// The scan alerts.
    ScanAlerts,
    /// How a day went.
    Report,
    /// What FlintTrade told.
    Notices,
    /// The uploaded strategies and the ones running inside the engine.
    Strategies,
    /// A day's order and safety audit.
    ExecutionLog,
}

impl Tab {
    const ALL: [Self; 6] = [
        Self::Schedules,
        Self::ScanAlerts,
        Self::Report,
        Self::Notices,
        Self::Strategies,
        Self::ExecutionLog,
    ];

    /// Whether the engine `snapshot` was read from has it.
    fn there(self, snapshot: Option<&AutomationSnapshot>) -> bool {
        let python = snapshot.is_some_and(|s| s.strategies.is_some());
        match self {
            Self::Report | Self::Notices => !python,
            Self::Strategies => python,
            Self::Schedules | Self::ScanAlerts | Self::ExecutionLog => true,
        }
    }

    /// Whether it shows one day at a time.
    const fn by_day(self) -> bool {
        matches!(self, Self::Report | Self::ExecutionLog)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Strategies => w::STRATEGIES,
            Self::Schedules => w::SCHEDULES,
            Self::ScanAlerts => w::SCAN_ALERTS,
            Self::Report => w::REPORT,
            Self::Notices => w::NOTICES,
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

/// Where the day's report stands.
enum Report {
    /// Not read: no session, or the tab not shown yet.
    Idle,
    Reading,
    Read(DayReport),
    /// The session may not read it.
    NotAllowed,
    /// The engine could not work it out.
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
    report: Report,
    /// The generation the day was read with.
    day_with: Option<u64>,
    day_task: Option<Task<()>>,
    /// The form that is open, in place of the tabs.
    form: Option<Form>,
    /// A change on its way: never dropped for another.
    act: Option<Task<()>>,
    /// Why the last change was not made.
    fault: Option<String>,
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
            tab: Tab::Schedules,
            read: None,
            unreadable: false,
            reading: None,
            _poll: poll,
            show_system: false,
            log: None,
            day: now_ist().date(),
            audit: Audit::Idle,
            report: Report::Idle,
            day_with: None,
            day_task: None,
            form: None,
            act: None,
            fault: None,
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
                if self.tab.by_day() && self.day_with != Some(reader.generation) {
                    self.read_day(cx);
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
        self.form = None;
        self.fault = None;
        self.forget_day();
    }

    fn forget_day(&mut self) {
        self.audit = Audit::Idle;
        self.report = Report::Idle;
        self.day_with = None;
        self.day_task = None;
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

    /// Reads the lists.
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

    /// Reads what the tab shows of the chosen day.
    fn read_day(&mut self, cx: &mut Context<'_, Self>) {
        self.forget_day();
        match self.tab {
            Tab::Report => self.read_report(cx),
            Tab::ExecutionLog => self.read_audit(cx),
            _ => cx.notify(),
        }
    }

    /// Reads the chosen day's report.
    fn read_report(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            self.forget_day();
            cx.notify();
            return;
        };
        self.report = Report::Reading;
        let generation = reader.generation;
        self.day_with = Some(generation);
        let day = self.day;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.day_report(&reader.session, day) });
        self.day_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.day_task = None;
                if this.day != day || !this.current(generation, cx) {
                    return;
                }
                this.report = match result {
                    Ok(Some(Part::Read(report))) => Report::Read(report),
                    Ok(Some(Part::NotAllowed)) => Report::NotAllowed,
                    Ok(Some(Part::NotOpen) | None) => Report::NotOpen,
                    Err(error) => {
                        this.failed(generation, &error, cx);
                        Report::Unreadable
                    }
                };
                cx.notify();
            });
        }));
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
            self.forget_day();
            cx.notify();
            return;
        };
        let generation = reader.generation;
        self.day_with = Some(generation);
        let day = self.day;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.audit_page(&reader.session, day, offset) });
        self.day_task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.day_task = None;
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
        if tab == self.tab {
            return;
        }
        self.tab = tab;
        self.fault = None;
        if tab.by_day() {
            self.read_day(cx);
        }
        cx.notify();
    }

    fn show_day(&mut self, day: Date, cx: &mut Context<'_, Self>) {
        self.day = day.min(now_ist().date());
        self.read_day(cx);
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        self.read_lists(cx);
        if let Some(id) = self.log.as_ref().map(|l| l.id.clone()) {
            self.read_log(id, cx);
        }
        if self.tab.by_day() {
            self.read_day(cx);
        }
    }

    /// Sends `change`, once. A press while one is on its way is not taken.
    fn send(&mut self, change: Change, cx: &mut Context<'_, Self>) {
        if self.act.is_some() {
            return;
        }
        let Some(reader) = self.reader(cx) else {
            self.fault = Some(w::SESSION_ENDED.to_owned());
            cx.notify();
            return;
        };
        self.fault = None;
        crate::logbook::note("automation: asked for a change");
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.automate(&reader.session, &change) });
        self.act = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.act = None;
                if let Err(error) = &answer {
                    this.failed(generation, error, cx);
                }
                match not_done(&answer) {
                    None => this.form = None,
                    Some(why) => match &mut this.form {
                        Some(form) => form.not_done(why),
                        None => this.fault = Some(why),
                    },
                }
                // A read from before the change says nothing of it.
                this.reading = None;
                this.read_lists(cx);
            });
        }));
        cx.notify();
    }

    /// Opens the form of the schedule with this number, or a new one's.
    fn open_schedule(&mut self, id: Option<u64>, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let list = self.read.as_ref().and_then(|(_, s)| s.schedules.as_ref());
        let list = list.and_then(Part::read);
        let found = list.and_then(|list| list.schedules.iter().find(|one| Some(one.id) == id));
        if id.is_some() && found.is_none() {
            return;
        }
        let found = found.cloned();
        let desk = self.desk.clone();
        let form = Form::schedule(found.as_ref(), &desk, reader, form_of, cx);
        self.form = Some(form);
        cx.notify();
    }

    /// Opens the form of the scan alert with this number, or a new one's.
    fn open_alert(&mut self, id: Option<i64>, cx: &mut Context<'_, Self>) {
        let list = self.read.as_ref().and_then(|(_, s)| s.alerts.read());
        let found = list.and_then(|list| list.alerts.iter().find(|one| Some(one.id) == id));
        if id.is_none() || found.is_some() {
            self.form = Some(Form::alert(found));
        }
        cx.notify();
    }

    /// Takes what the open form posts.
    fn act_on_form(&mut self, action: &Action, cx: &mut Context<'_, Self>) {
        // What was sent stays as it was until the answer comes.
        if self.act.is_some() {
            return;
        }
        let reader = self.link(cx).read(cx).reader();
        let Some(form) = &mut self.form else { return };
        match form.act(action, reader, form_of, cx) {
            Asks::Nothing => {}
            Asks::Leave => self.form = None,
            Asks::Send(change) => self.send(change, cx),
        }
        cx.notify();
    }

    fn open_system(&mut self, cx: &mut Context<'_, Self>) {
        self.desk
            .update(cx, |d, cx| d.open_settings_at(Section::System, cx));
    }
}

/// The window's open form, for what the form reads by itself.
fn form_of(view: &mut AutomationView) -> Option<&mut Form> {
    view.form.as_mut()
}

/// Why a change was not made, when it was not.
fn not_done(answer: &Result<Kept<()>, LinkError>) -> Option<String> {
    let words = match answer {
        Ok(Kept::Done(())) => return None,
        Ok(Kept::Refused(Some(why))) => why.as_str(),
        Ok(Kept::Refused(None)) => w::NOT_CHANGED,
        Ok(Kept::NotKept) => w::CHANGE_NEVER,
        // Nothing was sent.
        Err(LinkError::NotRunning | LinkError::SessionEnded) => w::NOT_CHANGED,
        Ok(Kept::Unknown) | Err(LinkError::Unreadable(_)) => w::CHANGE_UNKNOWN,
    };
    Some(words.to_owned())
}

/// What the window's buttons, tabs and cells press.
mod press {
    pub const NEW_SCHEDULE: &str = "schedule-new";
    pub const SCHEDULE: &str = "schedule:";
    pub const SCHEDULE_ON: &str = "schedule-on:";
    pub const SCHEDULE_OFF: &str = "schedule-off:";
    pub const NEW_ALERT: &str = "alert-new";
    pub const ALERT: &str = "alert:";
    pub const ALERT_ON: &str = "alert-on:";
    pub const ALERT_OFF: &str = "alert-off:";
    pub const JOB_ON: &str = "job-on:";
    pub const JOB_OFF: &str = "job-off:";
    pub const OPEN_STRATEGIES: &str = "open-strategies";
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
    let (Some(uploaded), Some(runners)) = (&snapshot.strategies, &snapshot.runners) else {
        return;
    };
    section(b, "uploaded", w::UPLOADED_HEADING, w::UPLOADED_DETAIL);
    match uploaded {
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
    match runners {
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

/// A button that turns one on or off.
fn switch(enabled: bool, (on, off): (&str, &str), id: impl std::fmt::Display) -> Cell {
    if enabled {
        Cell::press(w::TURN_OFF, format!("{off}{id}"))
    } else {
        Cell::press(w::TURN_ON, format!("{on}{id}"))
    }
}

/// The strategies on a schedule, each with Change and a switch.
fn on_a_schedule(b: &mut Builder, snapshot: &AutomationSnapshot, busy: bool) {
    let Some(part) = &snapshot.schedules else {
        return;
    };
    section(b, "schedules", w::ON_A_SCHEDULE, w::ON_A_SCHEDULE_DETAIL);
    if matches!(part, Part::Read(_)) {
        let rows = model_of(snapshot).schedule_rows();
        if rows.is_empty() {
            b.quiet("schedules-none", w::NO_SCHEDULES);
        } else {
            let cells = rows
                .into_iter()
                .map(|row| {
                    let last = if row.went_wrong {
                        Tone::Warn
                    } else {
                        Tone::Muted
                    };
                    vec![
                        noted(row.name, Some(row.trades), Tone::Plain),
                        noted(row.times, Some(row.days), Tone::Plain),
                        Cell::toned(row.state, state_tone(row.tone)),
                        Cell::toned(row.last, last),
                        Cell::press(w::CHANGE, format!("{}{}", press::SCHEDULE, row.id)),
                        switch(
                            row.enabled,
                            (press::SCHEDULE_ON, press::SCHEDULE_OFF),
                            row.id,
                        ),
                    ]
                })
                .collect();
            b.table(
                "schedules-rows",
                table(
                    vec![
                        column(w::COL_STRATEGY, 200.0, false),
                        column(w::COL_WHEN, 150.0, false),
                        column("", 110.0, false),
                        column(w::COL_LAST_START, 220.0, true),
                        column("", 80.0, false),
                        column("", 80.0, false),
                    ],
                    cells,
                ),
            );
        }
        b.controls(
            "schedules-add",
            vec![
                button(press::NEW_SCHEDULE, w::ADD_SCHEDULE, Look::Primary, busy),
                button(
                    press::OPEN_STRATEGIES,
                    w::OPEN_STRATEGIES,
                    Look::Ghost,
                    false,
                ),
            ],
        );
    } else {
        refused(b, "schedules-refused", part);
    }
    b.rule("schedules-rule");
}

/// The scheduled jobs, with Show or Hide system jobs when there are any.
fn jobs(b: &mut Builder, snapshot: &AutomationSnapshot, show_system: bool) {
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
                    let act = match row.runs_now {
                        Some(true) => {
                            Cell::press(w::PAUSE, format!("{}{}", press::JOB_OFF, row.id))
                        }
                        Some(false) => {
                            Cell::press(w::RESUME, format!("{}{}", press::JOB_ON, row.id))
                        }
                        None => Cell::default(),
                    };
                    vec![
                        noted(row.name, description, Tone::Plain),
                        noted(
                            row.state,
                            Some(row.schedule.to_owned()),
                            state_tone(row.tone),
                        ),
                        noted(row.last_run, Some(row.runs), Tone::Plain),
                        noted(row.failures.unwrap_or_default(), row.problem, Tone::Bad),
                        act,
                    ]
                })
                .collect();
            b.table(
                "jobs-rows",
                table(
                    vec![
                        column(w::JOB, 280.0, true),
                        column("", 110.0, false),
                        column(w::LAST_RUN, 190.0, false),
                        column("", 180.0, false),
                        column("", 80.0, false),
                    ],
                    cells,
                ),
            );
        }
        part => refused(b, "jobs-refused", part),
    }
}

/// The scan alerts the engine keeps, each with Change and a switch.
fn scan_alerts(b: &mut Builder, snapshot: &AutomationSnapshot, busy: bool) {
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
                        let went = row.problem.or(row.found);
                        vec![
                            noted(row.name, Some(row.scope), Tone::Plain),
                            Cell::toned(row.state, state_tone(row.tone)),
                            noted(row.conditions.join("; "), Some(row.cadence), Tone::Plain),
                            noted(row.last_run, went, Tone::Muted),
                            Cell::press(w::CHANGE, format!("{}{}", press::ALERT, row.id)),
                            switch(row.enabled, (press::ALERT_ON, press::ALERT_OFF), row.id),
                        ]
                    })
                    .collect();
                b.table(
                    "alerts-rows",
                    table(
                        vec![
                            column("", 200.0, false),
                            column("", 50.0, false),
                            column("", 220.0, true),
                            column("", 230.0, false),
                            column("", 80.0, false),
                            column("", 80.0, false),
                        ],
                        cells,
                    ),
                );
            }
            b.controls(
                "alerts-add",
                vec![button(press::NEW_ALERT, w::ADD_ALERT, Look::Primary, busy)],
            );
        }
        part => refused(b, "alerts-refused", part),
    }
}

/// The day shown, with its arrows.
fn day_nav(b: &mut Builder, day: Date, today: Date, busy: bool) {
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
    b.controls("day", nav);
}

/// How the day went: a part for each side that traded.
fn day_report(b: &mut Builder, (day, today): (Date, Date), busy: bool, report: &Report) {
    section(b, "report", w::REPORT_HEADING, w::REPORT_DETAIL);
    day_nav(b, day, today, busy);
    let report = match report {
        Report::Idle | Report::Reading => {
            b.quiet("report-body", w::READING);
            return;
        }
        Report::NotAllowed => {
            b.quiet("report-body", w::NOT_ALLOWED);
            return;
        }
        Report::NotOpen => {
            b.quiet("report-body", w::NOT_OPEN);
            return;
        }
        Report::Unreadable => {
            b.warning("report-body", w::UNREADABLE);
            return;
        }
        Report::Read(report) => report,
    };
    if report.sides.is_empty() {
        b.quiet("report-body", w::NO_TRADES);
    }
    for (i, side) in model::report(report).into_iter().enumerate() {
        b.heading(&format!("side-{i}"), side.title, None)
            .tiles(&format!("side-{i}-tiles"), &side.tiles);
        if side.parts.is_empty() {
            continue;
        }
        let made = Column {
            numbers: true,
            end: true,
            ..column(w::GROSS, 160.0, false)
        };
        let rows = side.parts.into_iter().map(|(name, trades, made, tone)| {
            vec![
                Cell::plain(name),
                Cell::toned(trades, Tone::Muted),
                Cell::toned(made, state_tone(tone)),
            ]
        });
        b.table(
            &format!("side-{i}-parts"),
            table(
                vec![
                    column(side.parts_title, 240.0, true),
                    column("", 180.0, false),
                    made,
                ],
                rows.collect(),
            ),
        );
    }
}

/// One notice, for a story.
pub fn told(one: &AutomationNotice) -> StoryEntry {
    let at = engine_time(&one.at).map(|at| {
        let (day, time) = (en_in::day_month(at.date()), en_in::time_hm(at.time()));
        format!("{day}, {time}")
    });
    StoryEntry {
        time: at.unwrap_or_default(),
        what: one.title.clone(),
        why: one.body.clone(),
        tone: if one.warning { Tone::Warn } else { Tone::Plain },
        ..StoryEntry::default()
    }
}

/// What FlintTrade told, the newest first.
fn notices(b: &mut Builder, snapshot: &AutomationSnapshot) {
    section(b, "notices", w::NOTICES_HEADING, w::NOTICES_DETAIL);
    match &snapshot.notices {
        Some(Part::Read(list)) if list.notices.is_empty() => {
            b.quiet("notices-none", w::NO_NOTICES);
        }
        Some(Part::Read(list)) => {
            b.story("notices-list", list.notices.iter().map(told).collect());
        }
        Some(part) => refused(b, "notices-refused", part),
        None => {}
    }
}

/// The day's order and safety audit, with the day's arrows and Load more.
fn execution_log(b: &mut Builder, (day, today): (Date, Date), busy: bool, audit: &Audit) {
    section(b, "audit", w::AUDIT_HEADING, w::AUDIT_DETAIL);
    day_nav(b, day, today, busy);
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

/// What stays in the terminal for now on an engine with Python, listed so
/// nobody looks for it here.
fn later(b: &mut Builder) {
    let items = [w::LATER_STRATEGIES, w::LATER_RUNNERS, w::LATER_TRIGGERS];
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
        strategies: snapshot.strategies.as_ref().and_then(Part::read),
        runners: snapshot.runners.as_ref().and_then(Part::read),
        schedules: snapshot.schedules.as_ref().and_then(Part::read),
        jobs: snapshot.jobs.read(),
        alerts: snapshot.alerts.read(),
    }
}

/// What a form posted, without the form's prefix.
fn on_form(action: &Action) -> Option<Action> {
    let own = |id: &str| id.strip_prefix(automation_form::PREFIX).map(str::to_owned);
    match action {
        Action::Press { id } => own(id).map(|id| Action::Press { id }),
        Action::Check { id, on } => own(id).map(|id| Action::Check { id, on: *on }),
        Action::Field { id, text } => own(id).map(|id| Action::Field {
            id,
            text: text.clone(),
        }),
        _ => None,
    }
}

/// The change a press on a list asks for.
fn change_of(id: &str) -> Option<Change> {
    let (act, one) = id.split_at(id.find(':')? + 1);
    Some(match act {
        press::SCHEDULE_ON => Change::ScheduleOn(one.parse().ok()?, true),
        press::SCHEDULE_OFF => Change::ScheduleOn(one.parse().ok()?, false),
        press::ALERT_ON => Change::AlertOn(one.parse().ok()?, true),
        press::ALERT_OFF => Change::AlertOn(one.parse().ok()?, false),
        press::JOB_ON => Change::JobOn(one.to_owned(), true),
        press::JOB_OFF => Change::JobOn(one.to_owned(), false),
        _ => return None,
    })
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
        let busy = self.act.is_some();
        if let Some(form) = &self.form {
            form.page(&mut b, busy);
            return b.finish();
        }
        b.place("lists").title("title", w::TITLE);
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
        let python = snapshot.is_some_and(|s| s.strategies.is_some());
        b.controls("actions", actions)
            .quiet("safe", if python { w::ALERTS_NOTE } else { w::SAFE_NOTE });
        if let Some(why) = &self.fault {
            b.small("fault", why, Tone::Bad);
        }
        if self.unreadable {
            b.warning("unreadable", w::UNREADABLE);
        }
        let tiles = snapshot.map(|s| model_of(s).tiles()).unwrap_or_default();
        if !tiles.is_empty() {
            b.tiles("tiles", &tiles);
        }
        // One that this engine does not have gives way to the first.
        let shown = if self.tab.there(snapshot) {
            self.tab
        } else {
            Tab::ALL[0]
        };
        let days = (self.day, now_ist().date());
        b.controls(
            "tabs",
            Tab::ALL
                .iter()
                .enumerate()
                .filter(|(_, t)| t.there(snapshot))
                .map(|(i, &t)| tab(&format!("{}{i}", press::TAB), t.name(), t == shown))
                .collect(),
        )
        .rule("tabs-rule");
        match (shown, snapshot) {
            (Tab::ExecutionLog, _) => {
                execution_log(&mut b, days, self.day_task.is_some(), &self.audit);
            }
            (Tab::Report, _) => day_report(&mut b, days, self.day_task.is_some(), &self.report),
            (_, None) => {
                b.quiet("reading", w::READING);
            }
            (Tab::Schedules, Some(s)) => {
                on_a_schedule(&mut b, s, busy);
                jobs(&mut b, s, self.show_system);
            }
            (Tab::ScanAlerts, Some(s)) => scan_alerts(&mut b, s, busy),
            (Tab::Notices, Some(s)) => notices(&mut b, s),
            (Tab::Strategies, Some(s)) => strategies(&mut b, s, self.log.as_ref()),
        }
        if python {
            later(&mut b);
        }
        b.finish()
    }
}

impl ScreenPanel for AutomationView {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(action) = on_form(&action) {
            self.act_on_form(&action, cx);
            return;
        }
        let Action::Press { id } = action else {
            return;
        };
        if let Some(change) = change_of(&id) {
            self.send(change, cx);
            return;
        }
        if let Some(id) = id.strip_prefix(press::SCHEDULE) {
            self.open_schedule(id.parse().ok(), cx);
            return;
        }
        if let Some(id) = id.strip_prefix(press::ALERT) {
            self.open_alert(id.parse().ok(), cx);
            return;
        }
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
            press::NEW_SCHEDULE => self.open_schedule(None, cx),
            press::NEW_ALERT => self.open_alert(None, cx),
            press::OPEN_STRATEGIES => self.desk.update(cx, |d, cx| d.open_strategies(cx)),
            press::REFRESH if self.reading.is_none() => self.refresh(cx),
            press::SYSTEM_JOBS => {
                self.show_system = !self.show_system;
                cx.notify();
            }
            press::DAY_BEFORE if self.day_task.is_none() => {
                if let Some(before) = day.previous_day() {
                    self.show_day(before, cx);
                }
            }
            press::DAY_AFTER if self.day_task.is_none() && day < now_ist().date() => {
                if let Some(after) = day.next_day() {
                    self.show_day(after, cx);
                }
            }
            press::TODAY if self.day_task.is_none() => self.show_day(now_ist().date(), cx),
            press::AUDIT_MORE if self.day_task.is_none() => {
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

    use flinttrade_screens::tracking::page::{Control, Part as Block};
    use flinttrade_view::engine::StrategyList;

    fn find<'a>(page: &'a Page, id: &str) -> Option<&'a Block> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    fn snapshot(strategies: Part<StrategyList>) -> AutomationSnapshot {
        AutomationSnapshot {
            strategies: Some(strategies),
            runners: Some(Part::NotOpen),
            ..alone()
        }
    }

    /// An engine without Python that answered nothing else.
    fn alone() -> AutomationSnapshot {
        AutomationSnapshot {
            strategies: None,
            runners: None,
            schedules: None,
            notices: None,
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
        jobs(&mut b, &snapshot(Part::NotAllowed), false);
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
            execution_log(&mut b, (day, today), busy, &Audit::Reading);
            match find(&b.finish(), "day") {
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

    fn told_as<T: serde::de::DeserializeOwned>(value: serde_json::Value) -> Part<T> {
        Part::Read(serde_json::from_value(value).expect("reads"))
    }

    fn rows<'a>(page: &'a Page, id: &str) -> &'a [Vec<Cell>] {
        match find(page, id) {
            Some(Block::Table { table }) => &table.rows,
            _ => panic!("no {id}"),
        }
    }

    #[::core::prelude::v1::test]
    fn an_engine_shows_only_the_tabs_it_has() {
        let shown = |snapshot: &AutomationSnapshot| -> Vec<&str> {
            let there = Tab::ALL.iter().filter(|t| t.there(Some(snapshot)));
            there.map(|t| t.name()).collect()
        };
        assert_eq!(
            shown(&alone()),
            [
                w::SCHEDULES,
                w::SCAN_ALERTS,
                w::REPORT,
                w::NOTICES,
                w::EXECUTION_LOG
            ]
        );
        assert_eq!(
            shown(&snapshot(Part::NotOpen)),
            [
                w::SCHEDULES,
                w::SCAN_ALERTS,
                w::STRATEGIES,
                w::EXECUTION_LOG
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn each_row_opens_its_form_and_switches_the_other_way() {
        let read = AutomationSnapshot {
            schedules: Some(told_as(serde_json::json!({"schedules": [{
                "id": 2, "enabled": true, "strategy": 7, "name": "Cross", "exchange": "NSE",
                "symbol": "ITC", "start": "09:20", "stop": "15:15", "days": ["mon"],
            }]}))),
            alerts: told_as(serde_json::json!({"alerts": [{
                "id": 4, "name": "Gap", "enabled": false, "problem": "1 share could not be read.",
            }]})),
            jobs: told_as(serde_json::json!({"jobs": [
                {"name": "scan_alert_job", "status": "ACTIVE"},
                {"name": "post_market_analysis", "status": "PAUSED"},
            ]})),
            ..alone()
        };
        let mut b = Builder::window();
        on_a_schedule(&mut b, &read, false);
        jobs(&mut b, &read, false);
        scan_alerts(&mut b, &read, false);
        let page = b.finish();
        let press = |id: &str, row: usize, cell: usize| {
            let press = rows(&page, id)[row][cell].press.clone();
            press.expect("a button")
        };
        assert_eq!(press("schedules-rows", 0, 4), "schedule:2");
        assert_eq!(
            change_of(&press("schedules-rows", 0, 5)),
            Some(Change::ScheduleOn(2, false))
        );
        assert_eq!(press("alerts-rows", 0, 4), "alert:4");
        assert_eq!(
            change_of(&press("alerts-rows", 0, 5)),
            Some(Change::AlertOn(4, true))
        );
        assert_eq!(
            rows(&page, "alerts-rows")[0][3].note.as_deref(),
            Some("1 share could not be read.")
        );
        let job = |name: &str, on| Some(Change::JobOn(name.to_owned(), on));
        assert_eq!(
            change_of(&press("jobs-rows", 0, 4)),
            job("scan_alert_job", false)
        );
        assert_eq!(
            change_of(&press("jobs-rows", 1, 4)),
            job("post_market_analysis", true)
        );
        // Opening a form changes nothing.
        assert_eq!(change_of("schedule:2"), None);
        assert_eq!(change_of("alert:4"), None);
    }

    #[::core::prelude::v1::test]
    fn a_day_without_a_trade_says_so_and_a_day_with_one_shows_each_side() {
        let day = now_ist().date();
        let drawn = |sides: serde_json::Value| {
            let report = serde_json::json!({"day": "2026-12-31", "sides": sides});
            let report = Report::Read(serde_json::from_value(report).expect("a report"));
            let mut b = Builder::window();
            day_report(&mut b, (day, day), false, &report);
            b.finish()
        };
        assert!(matches!(
            find(&drawn(serde_json::json!([])), "report-body"),
            Some(Block::Text { text, .. }) if text == w::NO_TRADES
        ));
        let page = drawn(serde_json::json!([{
            "account": "practice", "fills": 2, "trades": 1, "won": 1, "lost": 0,
            "gross_pnl": 10.0, "parts": [{"name": "manual", "trades": 1, "won": 1, "pnl": 10.0}],
        }]));
        assert!(matches!(
            find(&page, "side-0"),
            Some(Block::Heading { text, .. }) if text == w::PRACTICE
        ));
        assert_eq!(rows(&page, "side-0-parts")[0][0].text, "Your own orders");
    }

    #[::core::prelude::v1::test]
    fn a_change_without_a_clear_answer_is_never_called_done() {
        assert_eq!(not_done(&Ok(Kept::Done(()))), None);
        let said = |answer| not_done(&answer).expect("words");
        assert_eq!(said(Ok(Kept::Refused(Some("Stop it.".into())))), "Stop it.");
        assert_eq!(said(Ok(Kept::Unknown)), w::CHANGE_UNKNOWN);
        assert_eq!(
            said(Err(LinkError::Unreadable("late".into()))),
            w::CHANGE_UNKNOWN
        );
        assert_eq!(said(Err(LinkError::NotRunning)), w::NOT_CHANGED);
    }
}
