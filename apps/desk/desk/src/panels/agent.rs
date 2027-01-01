//! The Agent widget, FlintTrade's own: the engine's Practice agent, what
//! it holds, what it may do, and what it did and why.
//!
//! While the desk is signed in to the engine and Practice is in effect, it
//! reads the agent's state, its last runs and one run's record every
//! [`POLL`], or [`AT_WORK_POLL`] while the agent is at work. Start asks the
//! engine to run the agent with the limits typed in the form, and from then
//! on the engine places Practice orders by itself; Stop asks it to close
//! what it holds and end. The engine refuses
//! both unless the session is Practice. Nothing here places an order
//! itself, changes a Live permission or touches Live.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]) worked out from what was read ([`flinttrade_view::agent`]).

use std::time::Duration;

use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Control, Field, Look, NotedField, Page, Part as Block, StoryEntry, Tile},
};
use flinttrade_view::agent::{
    AgentEvent, AgentRun, AgentState, Deed, INDICES, Stage, StartBox, StartForm, Trades, deeds,
    fault, refusal,
};
use flinttrade_view::engine::route::AGENT_EVENTS_PAGE;
use flinttrade_view::system::engine_time;
use flinttrade_view::words::agent as w;
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    app::Desk,
    engine::{
        EngineLink, POLL, Reader,
        client::{AgentAnswer, LinkError, Part},
    },
    page::{Builder, button, column, state_tone, tab},
    screen_host::{self, Mount, ScreenPanel},
    settings_panel::Section,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Agent";

/// How often the agent is read while it is at work.
const AT_WORK_POLL: Duration = Duration::from_secs(5);

/// The most entries of the record shown; the engine keeps them all.
const SHOWN_DEEDS: usize = 200;

mod press {
    pub const NOW: &str = "tab-now";
    pub const MAY: &str = "tab-may";
    pub const RUNS: &str = "tab-runs";
    pub const START_FORM: &str = "start-form";
    pub const START: &str = "start";
    pub const CANCEL: &str = "cancel";
    pub const STOP: &str = "stop";
    pub const SAFETY: &str = "open-safety";
    pub const CHOOSE_AI: &str = "choose-ai";
    /// Before what it is to trade, by code.
    pub const TRADE: &str = "trade:";
    /// Before an index's name.
    pub const INDEX: &str = "index:";
    /// Before a run's id.
    pub const RUN: &str = "run:";
}

/// What the widget shows of the agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    /// Its state and its record.
    #[default]
    Now,
    /// Its limits.
    May,
    /// Its earlier runs.
    Runs,
}

/// What was read of the agent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// How it stands.
    pub state: AgentState,
    /// Its last runs, newest first.
    pub runs: Vec<AgentRun>,
    /// The run whose record this is.
    pub run: Option<String>,
    /// That record, oldest first.
    pub events: Vec<AgentEvent>,
}

/// How reading the agent stands.
#[derive(Clone, Debug, PartialEq)]
pub enum Sight {
    /// The desk is not signed in to the engine.
    NoEngine,
    /// Another mode is in effect, or none.
    NotPractice,
    /// This install has no agent.
    Absent,
    /// Not read yet.
    Waiting,
    /// The engine could not say.
    Unread,
    /// Read.
    Read(Box<Reading>),
}

/// The start form while it is open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Form {
    /// What was typed.
    pub boxes: StartForm,
    /// Start was pressed: faults show.
    pub tried: bool,
}

/// A press on its way to the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// To start.
    Start,
    /// To stop.
    Stop,
}

/// The agent panel.
pub struct AgentPanel {
    h: WidgetHandles,
    engine: Entity<EngineLink>,
    tab: Tab,
    /// The run picked under Earlier runs.
    picked: Option<String>,
    form: Option<Form>,
    /// What came of the last press, when it did not do what was asked.
    note: Option<String>,
    /// The link generation it was read with, and what was read.
    read: Option<(u64, Option<Reading>)>,
    reading: Option<Task<()>>,
    asked: Option<(Asked, Task<()>)>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _poll: Task<()>,
    _subs: Vec<Subscription>,
}

/// Reads the agent, and the rest of the record of `run`, or of the run it
/// is in or was last in. `held` is what was read of a record before. `None`
/// when the engine could not say.
fn read(
    reader: &Reader,
    run: Option<String>,
    held: Option<(String, Vec<AgentEvent>)>,
) -> Result<Option<Reading>, LinkError> {
    let Part::Read(state) = reader.client.agent(&reader.session)? else {
        return Ok(None);
    };
    let Part::Read(runs) = reader.client.agent_runs(&reader.session)? else {
        return Ok(None);
    };
    let run = run
        .or_else(|| state.run_id.clone())
        .or_else(|| runs.first().map(|r| r.run_id.clone()));
    let mut events = held
        .filter(|(held, _)| Some(held) == run.as_ref())
        .map(|(_, events)| events)
        .unwrap_or_default();
    if let Some(run) = &run {
        loop {
            let after = events.last().map_or(0, |e| e.seq);
            let Part::Read(more) = reader.client.agent_events(&reader.session, run, after)? else {
                return Ok(None);
            };
            let last = more.len() < AGENT_EVENTS_PAGE;
            let moved = more.last().is_some_and(|e| e.seq > after);
            events.extend(more);
            if last || !moved {
                break;
            }
        }
    }
    Ok(Some(Reading {
        state,
        runs,
        run,
        events,
    }))
}

impl AgentPanel {
    /// An agent widget.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let engine = h.practice.read(cx).engine().clone();
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let wait = this.update(cx, |this, cx| {
                    if this.reading.is_none() {
                        this.refresh(cx);
                    }
                    if this.held().is_some_and(|r| r.state.stage().at_work()) {
                        AT_WORK_POLL
                    } else {
                        POLL
                    }
                });
                let Ok(wait) = wait else {
                    break;
                };
                cx.background_executor().timer(wait).await;
            }
        });
        Self {
            h: h.clone(),
            tab: Tab::default(),
            picked: None,
            form: None,
            note: None,
            read: None,
            reading: None,
            asked: None,
            mount: None,
            focus: cx.focus_handle(),
            _poll: poll,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |this, _, cx| this.follow(cx)),
                cx.observe(&engine, |this, _, cx| this.follow(cx)),
            ],
            engine,
        }
    }

    /// The engine, while Practice is in effect on it.
    fn reader(&self, cx: &App) -> Option<Reader> {
        self.engine
            .read(cx)
            .reader()
            .filter(|_| self.h.practice.read(cx).in_practice())
    }

    /// Follows the link and the mode: reads at once when both are there
    /// anew, and forgets what was read when either is gone.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        match self.reader(cx) {
            Some(reader) => {
                let current = self.read.as_ref().map(|(g, _)| *g);
                if current != Some(reader.generation) && self.reading.is_none() {
                    self.refresh(cx);
                }
            }
            None => {
                self.read = None;
                self.reading = None;
                self.picked = None;
                self.form = None;
                self.note = None;
            }
        }
        cx.notify();
    }

    fn held(&self) -> Option<&Reading> {
        self.read.as_ref()?.1.as_ref()
    }

    /// Reads the agent now; a read already on its way is dropped.
    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let generation = reader.generation;
        let picked = self.picked.clone();
        let held = self
            .held()
            .and_then(|r| Some((r.run.clone()?, r.events.clone())));
        let job = cx
            .background_executor()
            .spawn(async move { read(&reader, picked, held) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if this.reader(cx).map(|r| r.generation) != Some(generation) {
                    return;
                }
                match result {
                    Ok(read) => this.read = Some((generation, read)),
                    Err(error) => {
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                cx.notify();
            });
        }));
    }

    /// Asks the engine to start or stop the agent, once.
    fn ask(&mut self, asked: Asked, cx: &mut Context<'_, Self>) {
        if self.asked.is_some() {
            return;
        }
        let start = match asked {
            Asked::Stop => None,
            Asked::Start => {
                let Some(form) = &mut self.form else {
                    return;
                };
                form.tried = true;
                let Some(start) = form.boxes.start() else {
                    cx.notify();
                    return;
                };
                Some(start)
            }
        };
        let Some(reader) = self.reader(cx) else {
            return;
        };
        self.note = None;
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            match &start {
                Some(start) => reader.client.start_agent(&reader.session, start),
                None => reader.client.stop_agent(&reader.session),
            }
        });
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.asked = None;
                if this.reader(cx).map(|r| r.generation) != Some(generation) {
                    return;
                }
                match result {
                    Ok(AgentAnswer::Taken(state)) => {
                        this.form = None;
                        this.tab = Tab::Now;
                        this.picked = None;
                        if let Some((_, Some(read))) = &mut this.read {
                            read.state = *state;
                        }
                    }
                    Ok(AgentAnswer::Refused(message)) => {
                        this.note = Some(refusal(message.as_deref()));
                    }
                    Ok(AgentAnswer::Unknown) => {
                        // It may be at work: the state above the form says.
                        this.form = None;
                        this.tab = Tab::Now;
                        this.note = Some(w::NOT_SURE.to_owned());
                    }
                    Err(error) => {
                        this.note = Some(w::REFUSED.to_owned());
                        let engine = this.engine.clone();
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                this.refresh(cx);
                cx.notify();
            });
        });
        self.asked = Some((asked, task));
        cx.notify();
    }

    fn sight(&self, cx: &App) -> Sight {
        if self.engine.read(cx).reader().is_none() {
            Sight::NoEngine
        } else if !self.h.practice.read(cx).in_practice() {
            Sight::NotPractice
        } else if self.engine.read(cx).missing().agent {
            Sight::Absent
        } else {
            match &self.read {
                None => Sight::Waiting,
                Some((_, None)) => Sight::Unread,
                Some((_, Some(read))) => Sight::Read(Box::new(read.clone())),
            }
        }
    }

    fn show(&mut self, tab: Tab, cx: &mut Context<'_, Self>) {
        self.tab = tab;
        self.note = None;
        if self.picked.take().is_some() {
            self.refresh(cx);
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for AgentPanel {}
impl Focusable for AgentPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for AgentPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for AgentPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_AGENT,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_AGENT.into())
    }
}

/// The page's words when there is nothing to read.
fn nothing(heading: &str, detail: &str) -> Page {
    let mut b = Builder::widget();
    b.empty("nothing", heading, detail);
    b.finish()
}

/// The widget's page.
#[must_use]
pub fn page(
    sight: &Sight,
    tab_shown: Tab,
    picked: Option<&str>,
    form: Option<&Form>,
    asked: Option<Asked>,
    note: Option<&str>,
) -> Page {
    let read = match sight {
        Sight::NoEngine => return nothing(w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
        Sight::NotPractice => return nothing(w::NEEDS_PRACTICE, w::NEEDS_PRACTICE_DETAIL),
        Sight::Absent => return nothing(w::ABSENT, w::ABSENT_DETAIL),
        Sight::Waiting => return nothing(w::READING, ""),
        Sight::Unread => return nothing(w::UNREAD, ""),
        Sight::Read(read) => read,
    };
    let mut b = Builder::widget();
    if let Some(form) = form {
        b.place("form");
        start_form(&mut b, form, asked, note);
        return b.finish();
    }
    let at_work = read.state.stage().at_work();
    if !read.state.enabled && !at_work && read.runs.is_empty() {
        return nothing(w::SWITCHED_OFF, w::SWITCHED_OFF_DETAIL);
    }
    b.controls(
        "tabs",
        vec![
            tab(press::NOW, w::TAB_NOW, tab_shown == Tab::Now),
            tab(press::MAY, w::TAB_MAY, tab_shown == Tab::May),
            tab(press::RUNS, w::TAB_RUNS, tab_shown == Tab::Runs),
        ],
    );
    match tab_shown {
        Tab::Now => {
            b.place("now");
            now(&mut b, read, asked, note);
        }
        Tab::May => {
            b.place("may");
            may(&mut b, read);
        }
        Tab::Runs => {
            b.place(format!("runs {}", picked.unwrap_or_default()));
            runs(&mut b, read, picked);
        }
    }
    b.finish()
}

fn now(b: &mut Builder, read: &Reading, asked: Option<Asked>, note: Option<&str>) {
    let state = &read.state;
    let stage = state.stage();
    b.title("headline", stage.words());
    if stage == Stage::Unsure {
        b.text("unsure", w::UNSURE_WHY, Tone::Bad);
    }
    for (id, said) in [("error", &state.error), ("not-closed", &state.stop_failure)] {
        if let Some(said) = fault(said) {
            b.warning(id, &said);
        }
    }
    if stage.at_work() {
        b.controls(
            "stop",
            vec![button(
                press::STOP,
                if asked == Some(Asked::Stop) || stage == Stage::Stopping {
                    w::STOP_BUSY
                } else {
                    w::STOP_NOW
                },
                Look::Outline,
                asked.is_some() || stage == Stage::Stopping,
            )],
        );
    } else if !state.enabled {
        b.text("off", w::SWITCHED_OFF, Tone::Warn)
            .quiet("off-detail", w::SWITCHED_OFF_DETAIL);
    } else if stage.may_start() {
        b.controls(
            "start",
            vec![button(press::START_FORM, w::START, Look::Primary, false)],
        );
    }
    if let Some(note) = note {
        b.warning("note", note);
    }
    if stage.at_work() || state.cycle_count > 0 {
        b.add(
            "figures",
            Block::Tiles {
                tiles: figures(state),
            },
        );
    }
    if stage.at_work() || !state.position_details.is_empty() {
        b.heading("holds", w::HOLDS, None);
        holds(b, state);
    }
    b.heading("story", w::STORY, None);
    story(b, &read.events);
}

fn figures(state: &AgentState) -> Vec<Tile> {
    let day = state.daily_pnl.unwrap_or_default();
    let tile = |label: &str, value: String, tone: Tone| Tile {
        label: label.to_owned(),
        value,
        tone,
        detail: None,
    };
    let mut tiles = vec![
        tile(
            w::DAY,
            if day.is_zero() {
                en_in::rupees(day, 2)
            } else {
                en_in::signed(day, 2)
            },
            if day.is_zero() {
                Tone::Plain
            } else if day.is_sign_positive() {
                Tone::Up
            } else {
                Tone::Down
            },
        ),
        tile(w::ENTRIES, state.entries().to_string(), Tone::Plain),
        tile(
            w::LOOKS,
            en_in::group(&state.cycle_count.to_string()),
            Tone::Plain,
        ),
    ];
    if let (Some(used), Some(most)) = (
        state.model_usage.model_calls_used,
        state.model_usage.model_call_limit,
    ) {
        tiles.push(tile(w::CALLS, w::of(used, most), Tone::Plain));
    }
    tiles
}

fn holds(b: &mut Builder, state: &AgentState) {
    if state.position_details.is_empty() {
        b.quiet("holds-none", w::HOLDS_NOTHING);
        return;
    }
    let price = |p: Option<flinttrade_core::Decimal>| {
        p.map_or_else(|| desk::NO_VALUE.to_owned(), |p| en_in::number(p, 2))
    };
    let figure = |title: &str, width: f32| {
        let mut c = column(title, width, false);
        c.end = true;
        c.numbers = true;
        c
    };
    let rows = state
        .position_details
        .iter()
        .map(|(symbol, held)| {
            let sold = held.action == "SELL";
            let units = held.quantity.saturating_abs();
            vec![
                Cell::plain(symbol.clone()),
                Cell::toned(
                    en_in::quantity(if sold { -units } else { units }),
                    if sold { Tone::Down } else { Tone::Up },
                ),
                Cell::plain(price(held.entry_price)),
                Cell::plain(price(held.stop_loss)),
                Cell::plain(price(held.take_profit)),
            ]
        })
        .collect();
    b.table(
        "holds-table",
        Table {
            columns: vec![
                column(w::SYMBOL, 90.0, true),
                figure(w::UNITS, 56.0),
                figure(w::ENTRY, 76.0),
                figure(w::STOP_AT, 76.0),
                figure(w::TARGET_AT, 76.0),
            ],
            rows,
        },
    );
}

fn story(b: &mut Builder, events: &[AgentEvent]) {
    let told = deeds(events);
    if told.is_empty() {
        b.quiet("story-none", w::STORY_EMPTY);
        return;
    }
    b.story(
        "story-list",
        told.into_iter().take(SHOWN_DEEDS).map(entry).collect(),
    );
}

fn entry(deed: Deed) -> StoryEntry {
    StoryEntry {
        press: None,
        time: deed
            .at
            .map_or_else(String::new, |at| en_in::time_hm(at.time())),
        what: deed.what,
        why: deed.why,
        tone: state_tone(deed.tone),
        note: (deed.times > 1).then(|| w::times(deed.times)),
    }
}

fn may(b: &mut Builder, read: &Reading) {
    // Not started since the engine did: the last run's limits.
    let mut rows = read.state.plan_rows();
    let mut plan = read.state.params.entry_rationale.as_str();
    if rows.is_empty()
        && let Some(run) = read.runs.first()
    {
        rows = run.config.rows();
        plan = &run.config.entry_rationale;
    }
    if !rows.is_empty() {
        b.table(
            "limits",
            Table {
                columns: vec![column("", 190.0, false), column("", 120.0, true)],
                rows: rows
                    .into_iter()
                    .map(|(label, value)| vec![Cell::toned(label, Tone::Muted), Cell::plain(value)])
                    .collect(),
            },
        );
    }
    if !plan.is_empty() {
        b.heading("plan", w::PLAN, None)
            .text("plan-text", plan, Tone::Plain);
    }
    b.quiet("may-detail", w::MAY_DETAIL)
        .rule("live-rule")
        .heading("live", w::LIVE, None)
        .quiet("live-detail", w::LIVE_DETAIL)
        .controls(
            "live-open",
            vec![button(press::SAFETY, w::OPEN_SAFETY, Look::Outline, false)],
        );
}

fn runs(b: &mut Builder, read: &Reading, picked: Option<&str>) {
    if read.runs.is_empty() {
        b.quiet("runs-none", w::RUNS_EMPTY);
        return;
    }
    let began = |run: &AgentRun| {
        engine_time(&run.created_at).map_or_else(|| desk::NO_VALUE.to_owned(), en_in::date_time)
    };
    let rows = read
        .runs
        .iter()
        .map(|run| {
            let stage = Stage::of(&run.status);
            let ended = match stage {
                Stage::Failed => w::RUN_FAILED,
                Stage::Unsure | Stage::Unknown => w::RUN_UNSURE,
                Stage::Off => w::RUN_DONE,
                _ => w::RUN_ON,
            };
            let snapshot = &run.snapshot;
            let pnl = snapshot.closed_pnl.or(snapshot.daily_pnl);
            let pnl = pnl.unwrap_or_default();
            vec![
                Cell::press(began(run), format!("{}{}", press::RUN, run.run_id)),
                Cell::plain(run.config.symbols.join(", ")),
                Cell::toned(ended, state_tone(stage.tone())),
                Cell::toned(
                    en_in::signed(pnl, 2),
                    if pnl.is_zero() {
                        Tone::Muted
                    } else if pnl.is_sign_positive() {
                        Tone::Up
                    } else {
                        Tone::Down
                    },
                ),
            ]
        })
        .collect();
    let mut result = column(w::RUN_RESULT, 140.0, false);
    result.end = true;
    result.numbers = true;
    b.table(
        "runs",
        Table {
            columns: vec![
                column(w::RUN_BEGAN, 150.0, false),
                column(w::RUN_SYMBOLS, 80.0, true),
                column(w::RUN_ENDED, 84.0, false),
                result,
            ],
            rows,
        },
    );
    if let Some(run) = picked.and_then(|id| read.runs.iter().find(|r| r.run_id == id)) {
        b.heading("story", w::STORY, Some(began(run)));
        if read.run.as_deref() == picked {
            story(b, &read.events);
        } else {
            b.quiet("story-reading", w::READING);
        }
    }
}

fn start_form(b: &mut Builder, form: &Form, asked: Option<Asked>, note: Option<&str>) {
    let busy = asked.is_some();
    let make = |one: StartBox| Field {
        label: Some(one.label().to_owned()),
        value: Some(form.boxes.text(one).to_owned()),
        error: form
            .tried
            .then(|| form.boxes.fault(one))
            .flatten()
            .map(str::to_owned),
        readonly: busy,
        lines: (one == StartBox::Plan).then_some(3),
        submit: (one != StartBox::Plan).then(|| press::START.to_owned()),
        // The usual stop-loss and target change with what it trades.
        reset: u64::from(form.boxes.trades() == Trades::IndexOptions),
        ..Field::default()
    };
    let pair = |list: &[StartBox]| -> Vec<NotedField> {
        list.iter()
            .map(|&one| NotedField {
                id: one.id().to_owned(),
                field: make(one),
                note: None,
            })
            .collect()
    };
    b.title("form-title", w::START_TITLE)
        .quiet("form-detail", w::START_DETAIL)
        .controls(
            "form-ai",
            vec![button(press::CHOOSE_AI, w::CHOOSE_AI, Look::Outline, busy)],
        );
    let trades = form.boxes.trades();
    b.controls(
        "form-trades",
        Trades::ALL
            .map(|one| {
                let id = format!("{}{}", press::TRADE, one.code());
                tab(&id, one.words(), one == trades)
            })
            .to_vec(),
    );
    match trades {
        Trades::Shares => {
            b.field(StartBox::Symbols.id(), make(StartBox::Symbols));
            let fault = form.tried && form.boxes.fault(StartBox::Symbols).is_some();
            if let Some(note) = StartBox::Symbols.note().filter(|_| !fault) {
                b.small("symbols-note", note, Tone::Muted);
            }
            b.pair("size", pair(&[StartBox::Units, StartBox::Entries]));
        }
        Trades::IndexOptions => {
            let switches = INDICES.map(|index| Control::Switch {
                id: format!("{}{index}", press::INDEX),
                label: index.to_owned(),
                on: form.boxes.is_picked(index),
            });
            b.controls("form-indices", switches.to_vec());
            if form.tried && form.boxes.needs_index() {
                b.small("indices-fault", w::FAULT_INDICES, Tone::Bad);
            }
            b.small("options-note", w::NOTE_OPTIONS, Tone::Muted)
                .field(StartBox::Entries.id(), make(StartBox::Entries));
        }
    }
    b.pair("exits", pair(&[StartBox::Stop, StartBox::Target]));
    b.field(StartBox::DayLoss.id(), make(StartBox::DayLoss));
    b.field(StartBox::Plan.id(), make(StartBox::Plan));
    if let Some(note) = StartBox::Plan.note() {
        b.small("plan-note", note, Tone::Muted);
    }
    if let Some(note) = note {
        b.warning("note", note);
    }
    b.controls(
        "form-buttons",
        vec![
            button(
                press::START,
                if busy { w::START_BUSY } else { w::START },
                Look::Primary,
                busy,
            ),
            button(press::CANCEL, w::CANCEL, Look::Ghost, busy),
        ],
    );
}

impl ScreenPanel for AgentPanel {
    fn shows_amounts(&self) -> bool {
        true
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(page(
            &self.sight(cx),
            self.tab,
            self.picked.as_deref(),
            self.form.as_ref(),
            self.asked.as_ref().map(|(asked, _)| *asked),
            self.note.as_deref(),
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } => {
                if let Some(form) = &mut self.form {
                    form.boxes.typed(&id, text);
                    if form.tried {
                        cx.notify();
                    }
                }
            }
            Action::Check { id, .. } => {
                if let (Some(form), Some(index)) = (&mut self.form, id.strip_prefix(press::INDEX)) {
                    form.boxes.pick(index);
                    self.note = None;
                    cx.notify();
                }
            }
            Action::Press { id } => match id.as_str() {
                press::NOW => self.show(Tab::Now, cx),
                press::MAY => self.show(Tab::May, cx),
                press::RUNS => self.show(Tab::Runs, cx),
                press::START_FORM => {
                    self.form = Some(Form::default());
                    self.note = None;
                    cx.notify();
                }
                press::CANCEL => {
                    self.form = None;
                    self.note = None;
                    cx.notify();
                }
                press::START => self.ask(Asked::Start, cx),
                press::STOP => self.ask(Asked::Stop, cx),
                press::SAFETY => {
                    Desk::global(cx).update(cx, |d, cx| d.open_settings_at(Section::Risk, cx));
                }
                press::CHOOSE_AI => {
                    Desk::global(cx).update(cx, |d, cx| d.open_settings_at(Section::Models, cx));
                }
                other => {
                    let trades = other.strip_prefix(press::TRADE);
                    if let Some(code) = trades {
                        let picked = Trades::ALL.into_iter().find(|one| one.code() == code);
                        if let (Some(form), Some(trades)) = (&mut self.form, picked) {
                            form.boxes.trade(trades);
                            self.note = None;
                            cx.notify();
                        }
                    } else if let Some(run) = other.strip_prefix(press::RUN) {
                        self.picked = Some(run.to_owned());
                        self.refresh(cx);
                        cx.notify();
                    }
                }
            },
            _ => {}
        }
    }
}

impl Render for AgentPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.h.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_AGENT,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn state(status: &str) -> AgentState {
        serde_json::from_value(json!({
            "mode": "practice",
            "enabled": true,
            "status": status,
            "run_id": "run-1",
            "cycle_count": 3,
            "daily_pnl": -120.5,
            "params": {"symbols": ["TCS"], "max_position_size": 2},
            "trade_counts": {"TCS": 2},
            "position_details": {"TCS":
                {"action": "SELL", "quantity": 2, "entry_price": 100.0}},
        }))
        .expect("state")
    }

    fn read_with(state: AgentState) -> Sight {
        Sight::Read(Box::new(Reading {
            state,
            ..Reading::default()
        }))
    }

    /// The presses on offer, and those that take none.
    fn presses(page: &Page) -> Vec<(String, bool)> {
        page.blocks
            .iter()
            .filter_map(|b| match &b.part {
                Block::Controls { controls } => Some(controls),
                _ => None,
            })
            .flatten()
            .filter_map(|c| match c {
                Control::Button { id, disabled, .. } => Some((id.clone(), *disabled)),
                _ => None,
            })
            .collect()
    }

    fn titled(page: &Page) -> String {
        page.blocks
            .iter()
            .find_map(|b| match &b.part {
                Block::Title { text } => Some(text.clone()),
                Block::Empty { heading, .. } => Some(heading.clone()),
                _ => None,
            })
            .expect("a headline")
    }

    fn shown(sight: &Sight) -> Page {
        page(sight, Tab::Now, None, None, None, None)
    }

    #[::core::prelude::v1::test]
    fn without_the_engine_or_practice_it_says_so_and_offers_nothing() {
        for (sight, words) in [
            (Sight::NoEngine, w::NEEDS_ENGINE),
            (Sight::NotPractice, w::NEEDS_PRACTICE),
            (Sight::Absent, w::ABSENT),
            (Sight::Waiting, w::READING),
            (Sight::Unread, w::UNREAD),
        ] {
            let page = shown(&sight);
            assert_eq!(titled(&page), words);
            assert_eq!(presses(&page), []);
        }
    }

    #[::core::prelude::v1::test]
    fn it_offers_a_start_or_a_stop_and_never_both() {
        for (status, press) in [
            ("idle", Some(press::START_FORM)),
            ("stopped", Some(press::START_FORM)),
            ("failed", Some(press::START_FORM)),
            ("starting", Some(press::STOP)),
            ("waiting", Some(press::STOP)),
            ("running", Some(press::STOP)),
            // Neither: its positions are not settled, or not known.
            ("reconciliation_required", None),
            ("a_newer_state", None),
        ] {
            let page = shown(&read_with(state(status)));
            let offered: Vec<String> = presses(&page).into_iter().map(|(id, _)| id).collect();
            assert_eq!(
                offered,
                press.map(str::to_owned).into_iter().collect::<Vec<_>>()
            );
        }
        // Asked to stop once is enough.
        let stopping = shown(&read_with(state("stopping")));
        assert_eq!(presses(&stopping), [(press::STOP.to_owned(), true)]);
        let asked = page(
            &read_with(state("running")),
            Tab::Now,
            None,
            None,
            Some(Asked::Stop),
            None,
        );
        assert_eq!(presses(&asked), [(press::STOP.to_owned(), true)]);
    }

    #[::core::prelude::v1::test]
    fn switched_off_it_can_be_stopped_but_not_started() {
        let off = |status| AgentState {
            enabled: false,
            ..state(status)
        };
        assert_eq!(titled(&shown(&read_with(off("idle")))), w::SWITCHED_OFF);
        let running = shown(&read_with(off("running")));
        assert_eq!(presses(&running), [(press::STOP.to_owned(), false)]);
    }

    #[::core::prelude::v1::test]
    fn a_sold_position_is_below_zero_and_a_missing_price_is_not_zero() {
        let page = shown(&read_with(state("running")));
        let table = page
            .blocks
            .iter()
            .find_map(|b| match &b.part {
                Block::Table { table } => Some(table),
                _ => None,
            })
            .expect("what it holds");
        let cells: Vec<&str> = table.rows[0].iter().map(|c| c.text.as_str()).collect();
        assert_eq!(
            cells,
            ["TCS", "-2", "100.00", desk::NO_VALUE, desk::NO_VALUE]
        );
    }

    #[::core::prelude::v1::test]
    fn the_form_shows_its_faults_only_once_start_is_pressed() {
        let faults = |tried| {
            let form = Form {
                boxes: StartForm::default(),
                tried,
            };
            page(
                &read_with(state("idle")),
                Tab::Now,
                None,
                Some(&form),
                None,
                None,
            )
            .blocks
            .iter()
            .filter_map(|b| match &b.part {
                Block::Field { field } => field.error.clone(),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        assert!(faults(false).is_empty());
        assert_eq!(faults(true), [w::FAULT_SYMBOLS]);
    }

    #[::core::prelude::v1::test]
    fn for_index_options_it_asks_which_index_and_no_symbols() {
        let shown = |boxes: StartForm| {
            let form = Form { boxes, tried: true };
            page(
                &read_with(state("idle")),
                Tab::Now,
                None,
                Some(&form),
                None,
                None,
            )
        };
        let has = |page: &Page, id: &str| page.blocks.iter().any(|block| block.id == id);
        let shares = shown(StartForm::default());
        assert!(has(&shares, StartBox::Symbols.id()) && !has(&shares, "form-indices"));

        let mut boxes = StartForm::default();
        boxes.trade(Trades::IndexOptions);
        let options = shown(boxes.clone());
        assert!(!has(&options, StartBox::Symbols.id()) && has(&options, "form-indices"));
        assert!(!has(&options, "indices-fault"));
        for index in INDICES {
            boxes.pick(index);
        }
        assert!(has(&shown(boxes), "indices-fault"));
    }
}
