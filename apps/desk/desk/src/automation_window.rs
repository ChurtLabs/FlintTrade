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
//! Every word and figure comes from [`flinttrade_view::automation`].

use flinttrade_view::automation::{
    self as model, AlertRow, Automation, JobRow, LogLine, RunnerRow, StrategyRow,
};
use flinttrade_view::en_in;
use flinttrade_view::engine::{AuditDay, AuditEvent, StrategyLog};
use flinttrade_view::system::{AuditRow, Line, Tone};
use flinttrade_view::words::automation as w;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use time::Date;

use crate::{
    app::Desk,
    engine::{
        EngineLink, LinkState, POLL, Reader,
        client::{AutomationSnapshot, LinkError, Part},
        now_ist,
    },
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

fn tone_colour(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::Plain => theme.foreground,
        Tone::Good => theme.success,
        Tone::Warn => theme.warning,
        Tone::Bad => theme.danger,
    }
}

fn heading(text: &'static str, cx: &App) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .child(text)
}

fn quiet(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

fn warning(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().warning)
        .child(text.into())
}

fn section(
    title: &'static str,
    detail: &'static str,
    body: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    v_flex()
        .gap_1p5()
        .child(heading(title, cx))
        .child(quiet(detail, cx))
        .child(body)
}

/// A part the engine did not let the desk read, in words.
fn refused<T>(part: &Part<T>, cx: &App) -> AnyElement {
    match part {
        Part::NotAllowed => quiet(w::NOT_ALLOWED, cx).into_any_element(),
        Part::NotOpen | Part::Read(_) => quiet(w::NOT_OPEN, cx).into_any_element(),
    }
}

/// The figures over the tabs.
fn tile_grid(tiles: &[Line], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    h_flex()
        .id("automation-tiles")
        .flex_wrap()
        .gap_2()
        .children(tiles.iter().map(|tile| {
            v_flex()
                .w(px(170.))
                .p_2()
                .gap_0p5()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .child(quiet(tile.label, cx))
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(theme.mono_font_family.clone())
                        .text_color(tone_colour(tile.tone, cx))
                        .child(tile.value.clone()),
                )
        }))
}

/// A row's left column: a name over a quiet line.
fn named(name: String, under: Option<String>, width: f32, cx: &App) -> Div {
    v_flex()
        .w(px(width))
        .flex_none()
        .gap_0p5()
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(name),
        )
        .when_some(under, |this, under| this.child(quiet(under, cx)))
}

fn state_cell(state: &'static str, tone: Tone, width: f32, cx: &App) -> Div {
    div()
        .w(px(width))
        .flex_none()
        .text_sm()
        .text_color(tone_colour(tone, cx))
        .child(state)
}

fn log_lines(lines: &[LogLine], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    v_flex()
        .id("automation-log-lines")
        .p_2()
        .gap_0p5()
        .rounded(theme.radius)
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_xs()
        .children(lines.iter().map(|line| {
            h_flex()
                .gap_2()
                .items_start()
                .when_some(line.time.clone(), |this, time| {
                    this.child(
                        div()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(time),
                    )
                })
                .when_some(line.level, |this, level| {
                    this.child(
                        div()
                            .w(px(64.))
                            .flex_none()
                            .text_color(tone_colour(line.tone, cx))
                            .child(level),
                    )
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(tone_colour(line.tone, cx))
                        .child(line.message.clone()),
                )
        }))
}

fn runner_list(rows: &[RunnerRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    v_flex()
        .id("automation-runners")
        .children(rows.iter().map(|row| {
            h_flex()
                .py_1p5()
                .gap_3()
                .items_start()
                .border_b_1()
                .border_color(theme.border)
                .child(named(
                    row.name.clone(),
                    Some(row.exchange.clone()),
                    240.,
                    cx,
                ))
                .child(state_cell(row.state, row.tone, 140., cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .font_family(theme.mono_font_family.clone())
                                .child(row.ticks.clone()),
                        )
                        .when_some(row.warning, |this, why| this.child(warning(why, cx))),
                )
        }))
}

fn job_list(rows: &[JobRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    let head = h_flex()
        .py_1()
        .gap_3()
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(div().w(px(300.)).flex_none().child(w::JOB))
        .child(div().w(px(110.)).flex_none().child(""))
        .child(div().flex_1().child(w::LAST_RUN));
    v_flex()
        .id("automation-jobs")
        .child(head)
        .children(rows.iter().map(|row| {
            let description = (!row.description.is_empty()).then(|| row.description.clone());
            h_flex()
                .py_1p5()
                .gap_3()
                .items_start()
                .border_b_1()
                .border_color(theme.border)
                .child(named(row.name.clone(), description, 300., cx))
                .child(
                    v_flex()
                        .w(px(110.))
                        .flex_none()
                        .gap_0p5()
                        .child(state_cell(row.state, row.tone, 110., cx))
                        .child(quiet(row.schedule, cx)),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_sm().child(row.last_run.clone()))
                        .child(quiet(row.runs.clone(), cx))
                        .when_some(row.failures.clone(), |this, failures| {
                            this.child(div().text_xs().text_color(theme.danger).child(failures))
                        }),
                )
        }))
}

fn alert_list(rows: &[AlertRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    v_flex()
        .id("automation-alerts")
        .children(rows.iter().map(|row| {
            h_flex()
                .py_1p5()
                .gap_3()
                .items_start()
                .border_b_1()
                .border_color(theme.border)
                .child(named(row.name.clone(), Some(row.scope.clone()), 300., cx))
                .child(state_cell(row.state, row.tone, 60., cx))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .children(
                            row.conditions
                                .iter()
                                .map(|c| div().text_sm().child(c.clone())),
                        )
                        .child(quiet(row.cadence.clone(), cx))
                        .child(quiet(w::last_run(&row.last_run), cx)),
                )
        }))
}

fn audit_list(rows: &[AuditRow], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    let head = h_flex()
        .py_1()
        .gap_3()
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(div().w(px(90.)).flex_none().child(w::TIME))
        .child(div().w(px(200.)).flex_none().child(w::EVENT))
        .child(div().flex_1().child(w::DETAILS));
    v_flex()
        .id("automation-audit")
        .child(head)
        .children(rows.iter().map(|row| {
            h_flex()
                .py_1()
                .gap_3()
                .items_start()
                .border_b_1()
                .border_color(theme.border)
                .text_sm()
                .child(
                    div()
                        .w(px(90.))
                        .flex_none()
                        .font_family(theme.mono_font_family.clone())
                        .child(row.time.clone()),
                )
                .child(
                    div()
                        .w(px(200.))
                        .flex_none()
                        .text_color(tone_colour(row.tone, cx))
                        .child(row.event.clone()),
                )
                .child(div().flex_1().min_w_0().child(row.details.clone()))
        }))
}

/// What stays in the terminal for now, listed so nobody looks for it here.
fn later(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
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
    section(
        w::LATER_HEADING,
        w::LATER_DETAIL,
        v_flex()
            .id("automation-later")
            .children(items.into_iter().map(|item| {
                div()
                    .py_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_sm()
                    .child(item)
            })),
        cx,
    )
}

impl AutomationView {
    /// What shows when there is no session.
    fn empty_state(&self, state: LinkState, cx: &mut Context<'_, Self>) -> AnyElement {
        let (headline, detail) = match state {
            LinkState::NotRunning => (w::NOT_RUNNING, w::NOT_RUNNING_DETAIL),
            LinkState::SessionEnded => (w::SESSION_ENDED, w::SESSION_ENDED_DETAIL),
            _ => (w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
        };
        v_flex()
            .id("automation-empty")
            .max_w(px(560.))
            .gap_2()
            .p_5()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(headline),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(detail),
            )
            .child(
                h_flex().pt_2().child(
                    Button::new("automation-open-system")
                        .small()
                        .primary()
                        .label(w::OPEN_SYSTEM)
                        .on_click(cx.listener(|this, _, _, cx| this.open_system(cx))),
                ),
            )
            .into_any_element()
    }

    /// The title, the note, Refresh, the figures and the tabs.
    fn header(
        &self,
        snapshot: Option<&AutomationSnapshot>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let reading = self.reading.is_some();
        let mut actions = h_flex().gap_2().items_center().child(
            Button::new("automation-refresh")
                .small()
                .outline()
                .label(w::REFRESH)
                .disabled(reading)
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
        );
        if let Some(snapshot) = snapshot {
            actions = actions.child(quiet(w::read_at(&en_in::clock(snapshot.read_at)), cx));
        }
        let tabs = h_flex()
            .gap_1()
            .children(Tab::ALL.iter().enumerate().map(|(i, &tab)| {
                Button::new(("automation-tab", i))
                    .small()
                    .when(tab == self.tab, |b| b.primary())
                    .when(tab != self.tab, |b| b.outline())
                    .selected(tab == self.tab)
                    .label(tab.name())
                    .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx)))
            }));
        let tiles = snapshot.map(|s| model_of(s).tiles()).unwrap_or_default();
        v_flex()
            .gap_2()
            .p_4()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(w::TITLE),
                    )
                    .child(actions),
            )
            .child(quiet(w::READ_ONLY_NOTE, cx))
            .when(self.unreadable, |this| {
                this.child(warning(w::UNREADABLE, cx))
            })
            .when(!tiles.is_empty(), |this| this.child(tile_grid(&tiles, cx)))
            .child(tabs)
            .into_any_element()
    }

    fn strategies(&self, snapshot: &AutomationSnapshot, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let model = model_of(snapshot);
        let uploaded = match &snapshot.strategies {
            Part::Read(_) => {
                let rows = model.strategy_rows();
                if rows.is_empty() {
                    quiet(w::NO_UPLOADED, cx).into_any_element()
                } else {
                    v_flex()
                        .id("automation-strategies")
                        .children(
                            rows.into_iter()
                                .enumerate()
                                .map(|(i, row)| self.strategy_row(i, row, cx)),
                        )
                        .into_any_element()
                }
            }
            part => refused(part, cx),
        };
        let runners = match &snapshot.runners {
            Part::Read(_) => {
                let rows = model.runner_rows();
                if rows.is_empty() {
                    quiet(w::NO_RUNNERS, cx).into_any_element()
                } else {
                    runner_list(&rows, cx).into_any_element()
                }
            }
            part => refused(part, cx),
        };
        v_flex()
            .gap_5()
            .child(section(
                w::UPLOADED_HEADING,
                w::UPLOADED_DETAIL,
                uploaded,
                cx,
            ))
            .child(div().border_t_1().border_color(theme.border))
            .child(section(w::RUNNERS_HEADING, w::RUNNERS_DETAIL, runners, cx))
            .into_any_element()
    }

    fn strategy_row(&self, i: usize, row: StrategyRow, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.log.as_ref().filter(|l| l.id == row.id);
        let id = row.id.clone();
        let log = open.map(|open| match &open.log {
            Log::Reading => quiet(w::READING_LOG, cx).into_any_element(),
            Log::Read(log) => {
                let lines = model::log_lines(log);
                if lines.is_empty() {
                    quiet(w::LOG_EMPTY, cx).into_any_element()
                } else {
                    log_lines(&lines, cx).into_any_element()
                }
            }
            Log::Gone => quiet(w::LOG_GONE, cx).into_any_element(),
            Log::NotAllowed => quiet(w::NOT_ALLOWED, cx).into_any_element(),
            Log::NotOpen => quiet(w::NOT_OPEN, cx).into_any_element(),
            Log::Unreadable => warning(w::UNREADABLE, cx).into_any_element(),
        });
        v_flex()
            .py_1p5()
            .gap_1p5()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(named(row.name.clone(), row.figures.clone(), 240., cx))
                    .child(state_cell(row.state, row.tone, 140., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .when_some(row.detail.clone(), |this, detail| {
                                this.child(quiet(detail, cx))
                            }),
                    )
                    .child(
                        Button::new(("automation-log", i))
                            .small()
                            .ghost()
                            .label(if open.is_some() {
                                w::HIDE_LOG
                            } else {
                                w::SHOW_LOG
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_log(id.clone(), cx);
                            })),
                    ),
            )
            .when_some(log, |this, log| this.child(log))
            .into_any_element()
    }

    fn schedules(&self, snapshot: &AutomationSnapshot, cx: &mut Context<'_, Self>) -> AnyElement {
        let model = model_of(snapshot);
        let body = match &snapshot.jobs {
            Part::Read(list) if list.jobs.is_empty() => quiet(w::NO_JOBS, cx).into_any_element(),
            Part::Read(_) => {
                let rows = model.job_rows(self.show_system);
                let system = model.system_jobs();
                v_flex()
                    .gap_2()
                    .when(system > 0, |this| {
                        this.child(
                            h_flex().child(
                                Button::new("automation-system-jobs")
                                    .small()
                                    .outline()
                                    .label(if self.show_system {
                                        w::HIDE_SYSTEM
                                    } else {
                                        w::SHOW_SYSTEM
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.show_system = !this.show_system;
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .child(job_list(&rows, cx))
                    .into_any_element()
            }
            part => refused(part, cx),
        };
        section(w::JOBS_HEADING, w::JOBS_DETAIL, body, cx).into_any_element()
    }

    fn scan_alerts(&self, snapshot: &AutomationSnapshot, cx: &mut Context<'_, Self>) -> AnyElement {
        let model = model_of(snapshot);
        let body = match &snapshot.alerts {
            Part::Read(_) => {
                let rows = model.alert_rows();
                if rows.is_empty() {
                    quiet(w::NO_ALERTS, cx).into_any_element()
                } else {
                    alert_list(&rows, cx).into_any_element()
                }
            }
            part => refused(part, cx),
        };
        section(w::ALERTS_HEADING, w::ALERTS_DETAIL, body, cx).into_any_element()
    }

    fn execution_log(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let today = now_ist().date();
        let day = self.day;
        let busy = self.audit_task.is_some();
        let nav = h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("automation-day-before")
                    .small()
                    .outline()
                    .label(w::PREVIOUS_DAY)
                    .disabled(busy || day.previous_day().is_none())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(before) = day.previous_day() {
                            this.show_day(before, cx);
                        }
                    })),
            )
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(en_in::date(day)),
            )
            .child(
                Button::new("automation-day-after")
                    .small()
                    .outline()
                    .label(w::NEXT_DAY)
                    .disabled(busy || day >= today)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(after) = day.next_day() {
                            this.show_day(after, cx);
                        }
                    })),
            )
            .when(day != today, |this| {
                this.child(
                    Button::new("automation-day-today")
                        .small()
                        .ghost()
                        .label(w::TODAY)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.show_day(today, cx))),
                )
            });
        let body = match &self.audit {
            Audit::Idle | Audit::Reading => quiet(w::READING, cx).into_any_element(),
            Audit::NotAllowed => quiet(w::NOT_ALLOWED, cx).into_any_element(),
            Audit::NotOpen => quiet(w::NOT_OPEN, cx).into_any_element(),
            Audit::Unreadable => warning(w::UNREADABLE, cx).into_any_element(),
            Audit::Read { events, .. } if events.is_empty() => {
                quiet(w::NO_EVENTS, cx).into_any_element()
            }
            Audit::Read { events, total } => {
                let page = AuditDay {
                    logs: events.clone(),
                    total: *total,
                };
                let rows = model::audit(&page);
                let shown = u64::try_from(events.len()).unwrap_or(u64::MAX);
                let offset = shown;
                v_flex()
                    .gap_2()
                    .child(quiet(model::audit_shown(events.len(), *total), cx))
                    .child(audit_list(&rows, cx))
                    .when(shown < *total, |this| {
                        this.child(
                            h_flex().child(
                                Button::new("automation-audit-more")
                                    .small()
                                    .outline()
                                    .label(w::LOAD_MORE)
                                    .disabled(busy)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.read_audit_page(offset, cx);
                                    })),
                            ),
                        )
                    })
                    .into_any_element()
            }
        };
        section(
            w::AUDIT_HEADING,
            w::AUDIT_DETAIL,
            v_flex().gap_2().child(nav).child(body),
            cx,
        )
        .into_any_element()
    }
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
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AutomationView {
    /// The window's contents, which [`Render::render`] frames in Practice.
    fn content(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = *self.desk.read(cx).appearance.read(cx);
        let page = flinttrade_ui::colour::background(appearance.palette().page);
        let theme = cx.theme().clone();
        let link = self.link(cx);
        let state = link.read(cx).state();
        let reader = link.read(cx).reader();
        let root = v_flex()
            .id("automation")
            .key_context(AUTOMATION_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseAutomation, window, _| window.remove_window())
            .size_full()
            .bg(page)
            .text_color(theme.foreground);
        let Some(reader) = reader else {
            return root
                .child(
                    div()
                        .p_4()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(w::TITLE),
                )
                .child(self.empty_state(state, cx));
        };
        let snapshot = self
            .read
            .as_ref()
            .filter(|(g, _)| *g == reader.generation)
            .map(|(_, s)| s.clone());
        let header = self.header(snapshot.as_ref(), cx);
        let body = match (self.tab, &snapshot) {
            (Tab::ExecutionLog, _) => self.execution_log(cx),
            (_, None) => quiet(w::READING, cx).into_any_element(),
            (Tab::Strategies, Some(s)) => self.strategies(s, cx),
            (Tab::Schedules, Some(s)) => self.schedules(s, cx),
            (Tab::ScanAlerts, Some(s)) => self.scan_alerts(s, cx),
        };
        root.child(header).child(
            v_flex()
                .id("automation-body")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .p_4()
                .gap_6()
                .child(body)
                .child(later(cx)),
        )
    }
}

impl Render for AutomationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = self.desk.read(cx).appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let content = self.content(window, cx).into_any_element();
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
}
