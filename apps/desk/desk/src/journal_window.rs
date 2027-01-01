//! The Journal window: the fills the engine journalled, their scores, the
//! calendar, a per-trade breakdown, the list of fills and the day's note.
//!
//! It replaces the React terminal's Trade Journal tool (see
//! `docs/desk-journal.md` for what was kept, merged and cut). It reads the
//! engine on this computer through the desk's engine link, with the
//! session the System section signs in with:
//!
//! - `GET /api/v1/trades/journal` for the fills of a range of IST days, the
//!   same route the React tool reads;
//! - `GET /api/v1/journal/charges` for what a broker says it charged, when
//!   the Charges tab of the trades at brokers is opened;
//! - `GET` and `PUT /api/v1/journal/notes/<day>` for today's note, saved a
//!   moment after typing stops, as the React tool saves it.
//!
//! The note is the only thing this window writes, and it is not an order:
//! nothing here sends, changes or cancels an order. Without a session
//! (signed out, engine not running) the window says so in plain words and
//! shows no fill at all; it never makes one up.
//!
//! Every figure and word comes from [`flinttrade_view::journal`]. The
//! window's contents are an NSH page ([`crate::screen_host`]) inside the
//! GPUI Kit window, which keeps its Practice frame and its Close shortcut;
//! the view keeps every read and what is typed, and works out the page,
//! and a press on the page comes back here. The note's box keeps what is
//! typed across late updates: the view writes into it only when the note
//! is read and when Clear empties it.

mod coach;

use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Mode;
use flinttrade_core::journal::review::YearMonth;
use flinttrade_desk_core::candles::decimal;
use flinttrade_screens::tracking::{
    Action, Screen, Tone as PageTone,
    board::{Cell, Column, Table},
    page::{BarRow, Day, Field, Look, Month, NotedField, Page, Part, Tile as PageTile},
    plot::{Ink, Mark, Series},
};
use flinttrade_view::engine::{DailyNote, JournalPage, Traded};
use flinttrade_view::helper;
use flinttrade_view::journal::{
    self as model, Breakdown, Calendar, FillList, Journal, NoteState, Performance, Preset,
    RangeError, Row, Shade, SideFilter, Tile,
};
use flinttrade_view::system::Tone;
use flinttrade_view::words::{helper as helper_words, journal as w};
use gpui_kit::*;
use time::Date;

mod charges;

use charges::Charges;

use crate::{
    app::Desk,
    engine::{
        EngineLink, LinkState, Reader,
        client::{LinkError, Part as Read},
        now_ist,
    },
    helper_ask::HelperAsk,
    logbook,
    page::{Builder, button, column, note, state_tone, tab},
    plot_screen::PlotSpec,
    pnl_words,
    screen_host::{self, Mount, ScreenPanel},
    settings_panel::Section,
    shortcuts::{CloseJournal, JOURNAL_CONTEXT},
};

/// How long the note waits after the last key before it is saved, as the
/// React tool waited.
const SAVE_PAUSE: Duration = Duration::from_millis(800);
/// The equity curve's height.
const EQUITY_H: f32 = 180.0;
/// The note box's height, in lines.
const NOTE_LINES: u16 = 14;

/// The window's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    /// Scores, equity curve, streaks and the P&L by strategy, month,
    /// weekday and symbol.
    Performance,
    /// Three months of days, shaded by P&L.
    Calendar,
    /// Holding time, win rate by week and month, best and worst days,
    /// instruments and the reward spread.
    Breakdown,
    /// Every fill, filtered, with a CSV copy.
    Fills,
    /// What the person's own AI makes of the scores.
    Coach,
    /// What the brokers say they charged, for trades at brokers.
    Charges,
    /// Today's note.
    Notes,
}

impl Tab {
    const ALL: [Self; 7] = [
        Self::Performance,
        Self::Calendar,
        Self::Breakdown,
        Self::Fills,
        Self::Coach,
        Self::Charges,
        Self::Notes,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Performance => w::PERFORMANCE,
            Self::Calendar => w::CALENDAR,
            Self::Breakdown => w::BREAKDOWN,
            Self::Fills => w::FILLS,
            Self::Coach => helper_words::COACH,
            Self::Charges => flinttrade_view::words::broker_charges::TAB,
            Self::Notes => w::NOTES,
        }
    }

    /// Whether it is offered for `kind`: Practice trades have no broker to
    /// ask.
    fn offered(self, kind: Traded) -> bool {
        self != Self::Charges || kind == Traded::AtBrokers
    }
}

/// What the window's boxes, buttons and tabs post.
mod press {
    pub const OPEN_SYSTEM: &str = "open-system";
    pub const FROM: &str = "from";
    pub const TO: &str = "to";
    pub const STRATEGY: &str = "strategy";
    pub const SEARCH: &str = "search";
    pub const NOTE: &str = "note";
    pub const SHOW: &str = "show";
    pub const REFRESH: &str = "refresh";
    pub const PRESET: &str = "preset:";
    pub const TRADED: &str = "traded:";
    pub const TAB: &str = "tab:";
    pub const MONTH_BACK: &str = "month-back";
    pub const MONTH_NOW: &str = "month-now";
    pub const MONTH_ON: &str = "month-on";
    pub const SIDE: &str = "side:";
    pub const COPY_CSV: &str = "copy-csv";
    pub const NOTE_RETRY: &str = "note-retry";
    pub const NOTE_CLEAR: &str = "note-clear";
    pub const COACH: &str = "coach";
    pub const WITH_NOTE: &str = "with-note";
    pub const KEEP: &str = "keep:";
}

/// Where the fills stand.
enum Fills {
    /// Nothing read: no session.
    Idle,
    /// On their way.
    Reading,
    /// Read.
    Read(Journal),
    /// The session may not read them.
    NotAllowed,
    /// The engine has not opened its trade journal.
    NotOpen,
    /// The engine answered something the desk cannot read.
    Unreadable,
}

/// The day's note: what was last saved and where the text stands.
struct Note {
    day: Date,
    saved: Option<DailyNote>,
    state: NoteState,
    /// The text as typed (or as read).
    text: String,
    /// Moves when the box should take [`Note::text`]: when the note is read
    /// or cleared, never while typing.
    reset: u64,
    /// The text last sent, to know whether more was typed meanwhile.
    sent: String,
    /// A read or a save on its way.
    busy: Option<Task<()>>,
    /// The pause before saving.
    pause: Option<Task<()>>,
}

impl Note {
    /// Puts `text` in the box.
    fn put(&mut self, text: String) {
        self.text = text;
        self.reset += 1;
    }
}

/// A box's text, and when the box should take it again.
#[derive(Default)]
struct Typed {
    text: String,
    reset: u64,
}

impl Typed {
    fn new(text: String) -> Self {
        Self { text, reset: 0 }
    }

    /// Puts `text` in the box.
    fn put(&mut self, text: String) {
        self.text = text;
        self.reset += 1;
    }
}

/// The Journal window's root view.
pub struct JournalView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    tab: Tab,
    /// Whose fills are shown.
    kind: Traded,
    from: Typed,
    to: Typed,
    strategy: Typed,
    search: Typed,
    /// The range last read.
    range: (Date, Date),
    range_error: Option<RangeError>,
    fills: Fills,
    charges: Charges,
    reading: Option<Task<()>>,
    /// The link's generation the window last read with.
    read_with: Option<u64>,
    side: SideFilter,
    month: YearMonth,
    copied: bool,
    note: Note,
    /// The Coach tab's question.
    ask: Entity<HelperAsk>,
    /// Whether the day's note goes with it.
    with_note: bool,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl JournalView {
    /// The Journal on the running desk. Reads at once when the engine link
    /// has a session, and again whenever the session changes.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let today = now_ist().date();
        let range = Preset::Week.range(today);
        let engine = desk.read(cx).engine.clone();
        let appearance = desk.read(cx).appearance.clone();
        let ask = cx.new(|_| HelperAsk::new(desk.clone()));
        let subs = vec![
            cx.observe(&ask, |_, _, cx| cx.notify()),
            cx.observe(&engine, |this, _, cx| this.follow_link(cx)),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            desk,
            focus,
            tab: Tab::Performance,
            kind: if crate::practice_frame::mode(cx) == Some(Mode::Live) {
                Traded::AtBrokers
            } else {
                Traded::Practice
            },
            from: Typed::new(iso(range.0)),
            to: Typed::new(iso(range.1)),
            strategy: Typed::default(),
            search: Typed::default(),
            range,
            range_error: None,
            fills: Fills::Idle,
            charges: Charges::default(),
            reading: None,
            read_with: None,
            side: SideFilter::All,
            month: YearMonth::of(today),
            copied: false,
            note: Note {
                day: today,
                saved: None,
                state: NoteState::Reading,
                text: String::new(),
                reset: 0,
                sent: String::new(),
                busy: None,
                pause: None,
            },
            ask,
            with_note: false,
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
    /// there is none, so a signed-out desk shows no fill.
    fn follow_link(&mut self, cx: &mut Context<'_, Self>) {
        let link = self.link(cx);
        let link = link.read(cx);
        match link.reader() {
            Some(reader) if self.read_with != Some(reader.generation) => {
                self.read_with = Some(reader.generation);
                self.read_fills(cx);
                self.read_note(cx);
            }
            Some(_) => {}
            None => {
                if self.read_with.take().is_some() {
                    self.forget(cx);
                }
            }
        }
        cx.notify();
    }

    fn forget(&mut self, cx: &mut Context<'_, Self>) {
        self.ask.update(cx, HelperAsk::clear);
        self.reading = None;
        self.charges = Charges::default();
        self.fills = Fills::Idle;
        self.note.busy = None;
        self.note.pause = None;
        self.note.saved = None;
        self.note.sent.clear();
        self.note.put(String::new());
        self.note.state = NoteState::Reading;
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

    /// Reads the range typed in the boxes.
    fn show_typed(&mut self, cx: &mut Context<'_, Self>) {
        match model::read_range(&self.from.text, &self.to.text) {
            Ok(range) => {
                self.range_error = None;
                self.range = range;
                self.month = YearMonth::of(range.1);
                self.read_fills(cx);
            }
            Err(why) => self.range_error = Some(why),
        }
        cx.notify();
    }

    /// Reads a quick range, writing it into the boxes.
    fn show_preset(&mut self, preset: Preset, cx: &mut Context<'_, Self>) {
        let range = preset.range(now_ist().date());
        self.from.put(iso(range.0));
        self.to.put(iso(range.1));
        self.range_error = None;
        self.range = range;
        self.month = YearMonth::of(range.1);
        self.read_fills(cx);
        cx.notify();
    }

    /// Asks what the brokers charged on the days shown, once, when the tab
    /// that shows it is open.
    fn read_charges(&mut self, cx: &mut Context<'_, Self>) {
        let range = self.range;
        if self.tab != Tab::Charges || self.charges.of == Some(range) || charges::too_long(range) {
            return;
        }
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { charges::read(&reader.client, &reader.session, range) });
        let reading = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.charges.reading = None;
                match result {
                    Ok(accounts) => this.charges.accounts = Some(accounts),
                    Err(error) => {
                        this.charges.failed = true;
                        this.failed(generation, &error, cx);
                    }
                }
                cx.notify();
            });
        });
        self.charges = Charges {
            of: Some(range),
            reading: Some(reading),
            ..Charges::default()
        };
        cx.notify();
    }

    fn read_fills(&mut self, cx: &mut Context<'_, Self>) {
        // The same days and the same refresh.
        self.charges = Charges::default();
        self.read_charges(cx);
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let (start, end) = self.range;
        let kind = self.kind;
        let strategy = match kind {
            Traded::Practice => self.strategy.text.trim().to_owned(),
            Traded::AtBrokers => String::new(),
        };
        self.fills = Fills::Reading;
        // It was about the days shown before.
        self.ask.update(cx, HelperAsk::clear);
        self.copied = false;
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let strategy = (!strategy.is_empty()).then_some(strategy);
            reader
                .client
                .journal(&reader.session, kind, start, end, strategy.as_deref())
        });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                this.read_fills_answer(generation, result, start, end, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn read_fills_answer(
        &mut self,
        generation: u64,
        result: Result<Read<JournalPage>, LinkError>,
        start: Date,
        end: Date,
        cx: &mut Context<'_, Self>,
    ) {
        self.fills = match result {
            Ok(Read::Read(page)) => Fills::Read(Journal::new(&page, self.kind, start, end)),
            Ok(Read::NotAllowed) => Fills::NotAllowed,
            Ok(Read::NotOpen) => Fills::NotOpen,
            Err(error) => {
                let unreadable = matches!(error, LinkError::Unreadable(_));
                self.failed(generation, &error, cx);
                if unreadable {
                    Fills::Unreadable
                } else {
                    Fills::Idle
                }
            }
        };
    }

    /// Reads today's note. Until it is read the box cannot be changed, so a
    /// saved note is never overwritten by an empty one.
    fn read_note(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let day = now_ist().date();
        self.note.day = day;
        self.note.state = NoteState::Reading;
        self.note.pause = None;
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.note(&reader.session, day) });
        self.note.busy = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.note.busy = None;
                match result {
                    Ok(Read::Read(note)) => {
                        this.note.sent = note.content.clone();
                        this.note.put(note.content.clone());
                        this.note.saved = Some(note);
                        this.note.state = NoteState::Saved;
                    }
                    Ok(Read::NotAllowed | Read::NotOpen) => this.note.state = NoteState::Locked,
                    Err(error) => {
                        this.failed(generation, &error, cx);
                        this.note.state = NoteState::Locked;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// The note changed: wait for a pause in the typing, then save.
    fn note_typed(&mut self, text: String, cx: &mut Context<'_, Self>) {
        if matches!(self.note.state, NoteState::Reading | NoteState::Locked) {
            return;
        }
        self.note.text = text;
        if !model::note_fits(&self.note.text) {
            self.note.pause = None;
            self.note.state = NoteState::TooLong;
            cx.notify();
            return;
        }
        if self.note.busy.is_none() {
            self.note.state = NoteState::Unsaved;
        }
        self.note.pause = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_PAUSE).await;
            let _ = this.update(cx, |this, cx| {
                this.note.pause = None;
                this.save_note(cx);
            });
        }));
        cx.notify();
    }

    /// Saves the note as it stands. A save already on its way is let
    /// finish; the newer text is saved after it.
    fn save_note(&mut self, cx: &mut Context<'_, Self>) {
        if self.note.busy.is_some()
            || matches!(self.note.state, NoteState::Reading | NoteState::Locked)
        {
            return;
        }
        let text = self.note.text.clone();
        if !model::note_fits(&text) {
            self.note.state = NoteState::TooLong;
            cx.notify();
            return;
        }
        let Some(reader) = self.reader(cx) else {
            self.note.state = NoteState::Failed;
            cx.notify();
            return;
        };
        let day = self.note.day;
        self.note.state = NoteState::Saving;
        self.note.sent = text.clone();
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.save_note(&reader.session, day, &text) });
        self.note.busy = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.note.busy = None;
                match result {
                    Ok(Read::Read(note)) => {
                        this.note.saved = Some(note);
                        if this.note.text == this.note.sent {
                            this.note.state = NoteState::Saved;
                        } else {
                            this.note.state = NoteState::Unsaved;
                            this.save_note(cx);
                        }
                    }
                    Ok(Read::NotAllowed | Read::NotOpen) => this.note.state = NoteState::Failed,
                    Err(error) => {
                        if let LinkError::Unreadable(why) = &error {
                            logbook::note(&format!("journal: the note was not saved: {why}"));
                        }
                        this.failed(generation, &error, cx);
                        this.note.state = NoteState::Failed;
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn clear_note(&mut self, cx: &mut Context<'_, Self>) {
        self.note.put(String::new());
        self.note.pause = None;
        self.save_note(cx);
    }

    /// Puts the coach's question together and shows it.
    fn look(&mut self, cx: &mut Context<'_, Self>) {
        let Fills::Read(journal) = &self.fills else {
            return;
        };
        if !journal.performance().scored {
            return;
        }
        let journal = journal.clone();
        let day_note = self.with_note.then(|| self.note.text.clone());
        self.ask.update(cx, |ask, cx| {
            ask.look(
                move |memory| helper::coach(&journal, day_note.as_deref(), memory),
                cx,
            );
        });
    }

    /// Lets the AIs remember what the coach said to try.
    fn keep(&mut self, at: &str, cx: &mut Context<'_, Self>) {
        let said = self
            .ask
            .read(cx)
            .told()
            .and_then(|told| helper::coaching(&told.text));
        let point = said
            .zip(at.parse::<usize>().ok())
            .and_then(|(said, at)| said.next.into_iter().nth(at));
        if let Some(point) = point {
            self.ask.update(cx, |ask, cx| ask.keep(point, cx));
        }
    }

    fn open_system(&mut self, cx: &mut Context<'_, Self>) {
        self.desk
            .update(cx, |d, cx| d.open_settings_at(Section::System, cx));
    }

    fn copy_csv(&mut self, cx: &mut Context<'_, Self>) {
        let Fills::Read(journal) = &self.fills else {
            return;
        };
        let list = journal.fill_list(self.side, &self.search.text);
        if list.rows.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(list.csv));
        self.copied = true;
        cx.notify();
    }
}

/// `2026-12-16`.
fn iso(day: Date) -> String {
    flinttrade_view::engine::route::iso_date(day)
}

/// The journal's tiles on the page.
fn tiles(b: &mut Builder, id: &str, tiles: &[Tile]) {
    b.add(
        id,
        Part::Tiles {
            tiles: tiles
                .iter()
                .map(|t| PageTile {
                    label: t.label.to_owned(),
                    value: t.value.clone(),
                    tone: state_tone(t.tone),
                    detail: t.detail.clone(),
                })
                .collect(),
        },
    );
}

/// Named amounts, each with a bar against the largest.
fn rows(b: &mut Builder, id: &str, rows: &[Row]) {
    let largest = rows
        .iter()
        .map(|r| r.amount.abs())
        .max()
        .unwrap_or(Decimal::ZERO);
    b.add(
        id,
        Part::Bars {
            rows: rows
                .iter()
                .map(|row| BarRow {
                    label: row.name.clone(),
                    share: if largest.is_zero() {
                        0.0
                    } else {
                        f32::try_from(row.amount.abs() / largest).unwrap_or(0.0)
                    },
                    value: row.value.clone(),
                    tone: state_tone(row.tone),
                    note: row.count.clone(),
                })
                .collect(),
        },
    );
}

/// A section's heading.
fn heading(b: &mut Builder, id: &str, words: &str) {
    b.heading(id, words, None);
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
        .text("detail", detail, PageTone::Muted)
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

/// A labelled box of one line.
fn range_box(id: &str, label: &str, hint: &str, typed: &Typed, width: f32) -> NotedField {
    let field = Field {
        label: Some(label.to_owned()),
        hint: hint.to_owned(),
        value: Some(typed.text.clone()),
        submit: Some(press::SHOW.to_owned()),
        reset: typed.reset,
        width: Some(width),
        ..Field::default()
    };
    NotedField {
        id: id.to_owned(),
        field,
        note: None,
    }
}

fn performance(b: &mut Builder, p: &Performance, kind: Traded) {
    if !p.scored {
        b.quiet("no-closed", w::NO_CLOSED);
        return;
    }
    tiles(b, "scores", &p.tiles);
    heading(b, "equity-heading", w::EQUITY);
    let mut values: Vec<Option<f64>> = p.equity.iter().map(|v| f64::try_from(*v).ok()).collect();
    if values.len() == 1 {
        values.insert(0, Some(0.0));
    }
    let slots = values.len().max(2);
    let last = p.equity.last().copied().unwrap_or(Decimal::ZERO);
    let ink = if last < Decimal::ZERO {
        Ink::Down
    } else {
        Ink::Up
    };
    let axis = |v: f64| pnl_words::pnl_axis(decimal(v));
    let curve = PlotSpec::lines(
        slots,
        vec![Series {
            values,
            ink,
            ..Series::default()
        }],
        &axis,
    )
    .levels(vec![Mark {
        at: 0.0,
        ink: Ink::Dim,
        label: String::new(),
        ..Mark::default()
    }])
    .finish();
    b.add(
        "equity",
        Part::Plot {
            plot: Box::new(curve),
            height: EQUITY_H,
        },
    )
    .quiet("equity-detail", w::EQUITY_DETAIL);
    heading(b, "streaks-heading", w::STREAKS);
    tiles(b, "streaks", &p.streaks);
    heading(b, "strategies-heading", w::by_group(kind));
    rows(b, "strategies", &p.strategies);
    if let Some(line) = &p.restored {
        b.quiet("restored", line.clone());
    }
    heading(b, "months-heading", w::BY_MONTH);
    rows(b, "months", &p.months);
    heading(b, "weekdays-heading", w::BY_WEEKDAY);
    rows(b, "weekdays", &p.weekdays);
    heading(b, "symbols-heading", w::BY_SYMBOL);
    rows(b, "symbols", &p.symbols);
}

/// A day's shade, 0 (none) to 3.
const fn strength(shade: Shade) -> u8 {
    match shade {
        Shade::None => 0,
        Shade::Light => 1,
        Shade::Mid => 2,
        Shade::Strong => 3,
    }
}

/// A gain or a loss, for a day's shade.
const fn day_tone(tone: Tone) -> PageTone {
    match tone {
        Tone::Good => PageTone::Up,
        Tone::Bad => PageTone::Down,
        Tone::Plain | Tone::Warn => PageTone::Plain,
    }
}

fn calendar(b: &mut Builder, calendar: &Calendar) {
    tiles(b, "calendar-summary", &calendar.summary);
    b.controls(
        "calendar-nav",
        vec![
            button(press::MONTH_BACK, w::PREVIOUS, Look::Outline, false),
            button(press::MONTH_NOW, w::THIS_MONTH, Look::Ghost, false),
            button(press::MONTH_ON, w::NEXT, Look::Outline, false),
        ],
    );
    let heads: Vec<String> = w::WEEKDAYS.iter().map(|&d| d.to_owned()).collect();
    let months = calendar
        .months
        .iter()
        .map(|m| Month {
            title: m.title.clone(),
            total: m.total.clone(),
            tone: state_tone(m.tone),
            heads: heads.clone(),
            weeks: m
                .weeks
                .iter()
                .map(|week| {
                    week.iter()
                        .map(|cell| {
                            cell.as_ref().map(|c| Day {
                                day: c.day.to_string(),
                                value: c.value.clone(),
                                tone: day_tone(c.tone),
                                strength: strength(c.shade),
                                today: c.today,
                                faint: c.future,
                                detail: c.detail.clone(),
                            })
                        })
                        .collect()
                })
                .collect(),
        })
        .collect();
    b.add(
        "calendar",
        Part::Calendar {
            months,
            legend: Some((w::LOSS.to_owned(), w::GAIN.to_owned())),
        },
    )
    .quiet("calendar-detail", w::CALENDAR_DETAIL);
}

fn breakdown(b: &mut Builder, d: &Breakdown) {
    tiles(b, "breakdown", &d.tiles);
    heading(b, "holding-heading", w::HOLDING);
    if d.holding.is_empty() {
        b.quiet("no-holding", w::NO_HOLDING);
    } else {
        tiles(b, "holding", &d.holding);
        b.quiet("holding-detail", w::HOLDING_DETAIL);
    }
    for (id, title, list) in [
        ("weeks", w::WEEKLY_WIN_RATE, &d.weeks),
        ("win-months", w::MONTHLY_WIN_RATE, &d.months),
        ("best", w::BEST_DAYS, &d.best_days),
        ("worst", w::WORST_DAYS, &d.worst_days),
        ("instruments", w::INSTRUMENTS, &d.instruments),
    ] {
        heading(b, &format!("{id}-heading"), title);
        rows(b, id, list);
    }
    heading(b, "spread-heading", w::REWARD_SPREAD);
    if d.reward_spread.is_empty() {
        b.quiet("no-spread", w::NO_REWARD_SPREAD);
    } else {
        let most = d
            .reward_spread
            .iter()
            .map(|(_, n)| *n)
            .max()
            .unwrap_or(0)
            .max(1);
        b.add(
            "spread",
            Part::Bars {
                rows: d
                    .reward_spread
                    .iter()
                    .map(|(label, n)| {
                        #[allow(clippy::cast_precision_loss)]
                        let share = *n as f32 / most as f32;
                        BarRow {
                            label: label.clone(),
                            share,
                            value: w::fills(*n),
                            tone: PageTone::Good,
                            note: None,
                        }
                    })
                    .collect(),
            },
        );
    }
}

/// The fills' columns, as the GPUI Kit list had them.
fn fill_columns(kind: Traded) -> Vec<Column> {
    let figures = |title: &str, width: f32| Column {
        numbers: true,
        ..column(title, width, false)
    };
    vec![
        Column {
            small: true,
            ..column(w::TIME, 150.0, false)
        },
        column(w::SYMBOL, 190.0, true),
        column(w::EXCHANGE, 70.0, false),
        column(w::SIDE, 50.0, false),
        figures(w::QUANTITY, 75.0),
        figures(w::PRICE, 90.0),
        figures(w::VALUE, 110.0),
        figures(w::PNL, 105.0),
        figures(w::CHARGES, 80.0),
        Column {
            small: true,
            ..column(w::group(kind), 130.0, false)
        },
    ]
}

fn fill_list(
    b: &mut Builder,
    list: &FillList,
    kind: Traded,
    side: SideFilter,
    search: &Typed,
    copied: bool,
) {
    let mut tools: Vec<_> = list
        .filters
        .iter()
        .enumerate()
        .map(|(i, (filter, label))| tab(&format!("{}{i}", press::SIDE), label, *filter == side))
        .collect();
    tools.push(button(
        press::COPY_CSV,
        if copied { w::COPIED } else { w::COPY_CSV },
        Look::Outline,
        list.rows.is_empty(),
    ));
    b.controls("fill-tools", tools).field(
        press::SEARCH,
        Field {
            hint: w::SEARCH_SYMBOL.to_owned(),
            value: Some(search.text.clone()),
            reset: search.reset,
            width: Some(200.0),
            ..Field::default()
        },
    );
    if list.rows.is_empty() {
        b.quiet("no-match", w::NO_MATCH);
    } else {
        b.table(
            "fills",
            Table {
                columns: fill_columns(kind),
                rows: list
                    .rows
                    .iter()
                    .map(|row| {
                        vec![
                            Cell::toned(row.time.clone(), PageTone::Muted),
                            Cell::plain(row.symbol.clone()),
                            Cell::plain(row.exchange.clone()),
                            Cell::toned(row.side, state_tone(row.side_tone)),
                            Cell::plain(row.quantity.clone()),
                            Cell::plain(row.price.clone()),
                            Cell::plain(row.value.clone()),
                            Cell::toned(
                                row.pnl.clone().unwrap_or_default(),
                                state_tone(row.pnl_tone),
                            ),
                            Cell::plain(row.fees.clone().unwrap_or_default()),
                            Cell::plain(row.strategy.clone()),
                        ]
                    })
                    .collect(),
            },
        );
    }
    b.quiet("fills-footer", list.footer.clone());
}

/// The Notes tab: the day's note in a box of several lines, how it stands,
/// Try again while it could not be read, and Clear.
fn notes(b: &mut Builder, day_note: &Note) {
    let view = model::note_view(
        day_note.day,
        &day_note.text,
        day_note.state,
        day_note.saved.as_ref(),
    );
    let locked = day_note.state == NoteState::Locked;
    b.heading("note-title", &view.title, None).field(
        press::NOTE,
        Field {
            hint: w::NOTE_PLACEHOLDER.to_owned(),
            value: Some(day_note.text.clone()),
            readonly: !view.editable,
            reset: day_note.reset,
            width: Some(760.0),
            lines: Some(NOTE_LINES),
            ..Field::default()
        },
    );
    let mut row = vec![
        note(view.state, state_tone(view.tone)),
        note(view.words, PageTone::Muted),
    ];
    if locked {
        row.push(button(
            press::NOTE_RETRY,
            w::TRY_AGAIN,
            Look::Outline,
            false,
        ));
    }
    row.push(button(
        press::NOTE_CLEAR,
        w::CLEAR,
        Look::Ghost,
        !view.editable || day_note.text.is_empty(),
    ));
    b.controls("note-state", row)
        .quiet("note-detail", w::NOTE_DETAIL);
}

impl JournalView {
    /// The window's page: signed out, what is wrong; else the range, the
    /// tabs and the tab.
    fn page(&self, cx: &App) -> Page {
        let link = self.link(cx);
        if link.read(cx).reader().is_none() {
            return signed_out(link.read(cx).state());
        }
        let reading = self.reading.is_some();
        let mut b = Builder::window();
        b.title("title", w::TITLE).controls(
            "traded",
            Traded::ALL
                .iter()
                .enumerate()
                .map(|(i, &kind)| {
                    let id = format!("{}{i}", press::TRADED);
                    tab(&id, w::traded(kind), kind == self.kind)
                })
                .collect(),
        );
        let mut boxes = vec![
            range_box(press::FROM, w::FROM, "YYYY-MM-DD", &self.from, 120.0),
            range_box(press::TO, w::TO, "YYYY-MM-DD", &self.to, 120.0),
        ];
        // No broker says which strategy a trade came from.
        if self.kind == Traded::Practice {
            let typed = &self.strategy;
            boxes.push(range_box(
                press::STRATEGY,
                w::STRATEGY,
                w::ALL_STRATEGIES,
                typed,
                160.0,
            ));
        }
        b.pair("range", boxes);
        let range_words = match &self.fills {
            Fills::Read(journal) => journal.range_words(),
            _ => w::range(
                &flinttrade_view::en_in::date(self.range.0),
                &flinttrade_view::en_in::date(self.range.1),
            ),
        };
        let mut presets = vec![
            button(press::SHOW, w::SHOW, Look::Primary, reading),
            button(press::REFRESH, w::REFRESH, Look::Outline, reading),
        ];
        presets.extend(Preset::ALL.iter().enumerate().map(|(i, p)| {
            button(
                &format!("{}{i}", press::PRESET),
                p.label(),
                Look::Ghost,
                false,
            )
        }));
        presets.push(note(range_words, PageTone::Muted));
        b.controls("presets", presets);
        if let Some(why) = self.range_error {
            b.small("range-error", why.words(), PageTone::Bad);
        }
        if self.kind == Traded::AtBrokers {
            b.quiet("traded-detail", w::AT_BROKERS_DETAIL);
        }
        b.controls(
            "tabs",
            Tab::ALL
                .iter()
                .enumerate()
                .filter(|(_, t)| t.offered(self.kind))
                .map(|(i, &t)| tab(&format!("{}{i}", press::TAB), t.name(), t == self.tab))
                .collect(),
        )
        .rule("tabs-rule");
        self.body(&mut b, cx);
        b.finish()
    }

    /// The tab's body, once the fills are read.
    fn body(&self, b: &mut Builder, cx: &App) {
        if self.tab == Tab::Notes {
            notes(b, &self.note);
            return;
        }
        if self.tab == Tab::Charges {
            charges::page(b, self.range, &self.charges);
            return;
        }
        let journal = match &self.fills {
            Fills::Read(journal) => journal,
            Fills::Idle | Fills::Reading => {
                b.quiet("reading", w::READING);
                return;
            }
            Fills::NotAllowed => {
                b.quiet("not-allowed", w::NOT_ALLOWED);
                return;
            }
            Fills::NotOpen => {
                b.quiet("not-open", w::NOT_OPEN);
                return;
            }
            Fills::Unreadable => {
                b.heading("unreadable", w::UNREADABLE, None)
                    .quiet("unreadable-detail", w::UNREADABLE_DETAIL);
                return;
            }
        };
        if journal.is_empty() {
            b.quiet(
                "no-fills",
                match self.kind {
                    Traded::Practice => w::NO_FILLS,
                    Traded::AtBrokers => w::NO_BROKER_FILLS,
                },
            );
            return;
        }
        if let Some(slice) = journal.slice_note() {
            b.warning("slice", slice);
        }
        match self.tab {
            Tab::Performance => performance(b, &journal.performance(), self.kind),
            Tab::Calendar => calendar(b, &journal.calendar(self.month, now_ist().date())),
            Tab::Breakdown => breakdown(b, &journal.breakdown()),
            Tab::Fills => fill_list(
                b,
                &journal.fill_list(self.side, &self.search.text),
                self.kind,
                self.side,
                &self.search,
                self.copied,
            ),
            Tab::Coach => coach::coach(b, journal, self.ask.read(cx), self.with_note),
            Tab::Charges | Tab::Notes => {}
        }
    }

    fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let reading = self.reading.is_some();
        if self.ask.update(cx, |ask, cx| ask.press(id, cx)) {
            return;
        }
        if let Some(at) = id.strip_prefix(press::KEEP) {
            self.keep(at, cx);
        } else if let Some(i) = id.strip_prefix(press::TRADED) {
            let kind = i.parse::<usize>().ok().and_then(|i| Traded::ALL.get(i));
            if let Some(&kind) = kind.filter(|kind| **kind != self.kind) {
                self.kind = kind;
                if !self.tab.offered(kind) {
                    self.tab = Tab::Performance;
                }
                self.read_fills(cx);
            }
        } else if let Some(i) = id.strip_prefix(press::TAB) {
            if let Some(&t) = i.parse::<usize>().ok().and_then(|i| Tab::ALL.get(i)) {
                self.tab = t;
                self.read_charges(cx);
                cx.notify();
            }
        } else if let Some(i) = id.strip_prefix(press::PRESET) {
            if let Some(&p) = i.parse::<usize>().ok().and_then(|i| Preset::ALL.get(i)) {
                self.show_preset(p, cx);
            }
        } else if let Some(i) = id.strip_prefix(press::SIDE) {
            if let Some(&s) = i.parse::<usize>().ok().and_then(|i| SideFilter::ALL.get(i)) {
                self.side = s;
                cx.notify();
            }
        } else {
            match id {
                press::OPEN_SYSTEM => self.open_system(cx),
                press::SHOW if !reading => self.show_typed(cx),
                press::REFRESH if !reading => {
                    self.read_fills(cx);
                    if matches!(self.note.state, NoteState::Locked) {
                        self.read_note(cx);
                    }
                }
                press::MONTH_BACK => {
                    self.month = self.month.previous();
                    cx.notify();
                }
                press::MONTH_NOW => {
                    self.month = YearMonth::of(now_ist().date());
                    cx.notify();
                }
                press::MONTH_ON => {
                    self.month = self.month.next();
                    cx.notify();
                }
                press::COPY_CSV => self.copy_csv(cx),
                press::COACH => self.look(cx),
                press::NOTE_RETRY => self.read_note(cx),
                press::NOTE_CLEAR
                    if !matches!(self.note.state, NoteState::Reading | NoteState::Locked) =>
                {
                    self.clear_note(cx);
                }
                _ => {}
            }
        }
    }
}

impl ScreenPanel for JournalView {
    fn shows_amounts(&self) -> bool {
        true
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } => match id.as_str() {
                press::FROM => self.from.text = text,
                press::TO => self.to.text = text,
                press::STRATEGY => self.strategy.text = text,
                press::SEARCH => {
                    self.search.text = text;
                    cx.notify();
                }
                press::NOTE => self.note_typed(text, cx),
                _ => {}
            },
            Action::Press { id } => self.press(&id, cx),
            Action::Check { id, on } if id == press::WITH_NOTE => {
                self.with_note = on;
                cx.notify();
            }
            _ => {}
        }
    }
}

impl Focusable for JournalView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for JournalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        // Real trades never stand under the Practice band.
        let look =
            crate::practice_frame::current(theme, cx).filter(|_| self.kind == Traded::Practice);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("journal")
            .key_context(JOURNAL_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseJournal, window, _| window.remove_window())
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

    fn find<'a>(page: &'a Page, id: &str) -> Option<&'a Block> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    fn note_at(state: NoteState, text: &str, reset: u64) -> Note {
        Note {
            day: now_ist().date(),
            saved: None,
            state,
            text: text.to_owned(),
            reset,
            sent: String::new(),
            busy: None,
            pause: None,
        }
    }

    #[::core::prelude::v1::test]
    fn every_tab_has_a_name_and_notes_come_last() {
        for tab in Tab::ALL {
            assert!(!tab.name().is_empty());
        }
        assert_eq!(Tab::ALL.last(), Some(&Tab::Notes));
        assert_eq!(Tab::ALL[0], Tab::Performance);
    }

    #[::core::prelude::v1::test]
    fn charges_are_offered_only_for_trades_at_brokers() {
        assert!(Tab::Charges.offered(Traded::AtBrokers));
        assert!(!Tab::Charges.offered(Traded::Practice));
        assert!(Tab::Notes.offered(Traded::Practice));
    }

    #[::core::prelude::v1::test]
    fn the_note_waits_as_the_terminal_did() {
        assert_eq!(SAVE_PAUSE, Duration::from_millis(800));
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
    fn the_note_box_is_read_only_until_read_and_keeps_its_reset() {
        let mut b = Builder::window();
        notes(&mut b, &note_at(NoteState::Reading, "", 0));
        let page = b.finish();
        let Some(Block::Field { field }) = find(&page, press::NOTE) else {
            panic!("the note");
        };
        assert!(field.readonly);
        assert_eq!(field.lines, Some(NOTE_LINES));
        let mut b = Builder::window();
        notes(&mut b, &note_at(NoteState::Saved, "Held the stop", 2));
        let page = b.finish();
        let Some(Block::Field { field }) = find(&page, press::NOTE) else {
            panic!("the note");
        };
        assert!(!field.readonly);
        assert_eq!(field.value.as_deref(), Some("Held the stop"));
        assert_eq!(field.reset, 2);
        let Some(Block::Controls { controls }) = find(&page, "note-state") else {
            panic!("the note's state");
        };
        assert!(controls.iter().any(|c| matches!(
            c,
            Control::Button { id, disabled: false, .. } if id == press::NOTE_CLEAR
        )));
    }

    #[::core::prelude::v1::test]
    fn a_locked_note_offers_try_again_and_no_clear() {
        let mut b = Builder::window();
        notes(&mut b, &note_at(NoteState::Locked, "", 0));
        let page = b.finish();
        let Some(Block::Controls { controls }) = find(&page, "note-state") else {
            panic!("the note's state");
        };
        assert!(controls.iter().any(|c| matches!(
            c,
            Control::Button { id, .. } if id == press::NOTE_RETRY
        )));
        assert!(controls.iter().any(|c| matches!(
            c,
            Control::Button { id, disabled: true, .. } if id == press::NOTE_CLEAR
        )));
    }

    #[::core::prelude::v1::test]
    fn a_new_note_moves_the_reset_and_typing_does_not() {
        let mut note = note_at(NoteState::Saved, "", 0);
        note.put("Read from the engine".to_owned());
        assert_eq!(note.reset, 1);
        note.text = "Typed".to_owned();
        assert_eq!(note.reset, 1);
    }

    #[::core::prelude::v1::test]
    fn amounts_get_bars_against_the_largest() {
        let row = |name: &str, amount: i64| Row {
            name: name.to_owned(),
            value: amount.to_string(),
            count: None,
            tone: Tone::Plain,
            amount: Decimal::from(amount),
        };
        let mut b = Builder::window();
        rows(&mut b, "r", &[row("a", -200), row("b", 50)]);
        let page = b.finish();
        let Some(Block::Bars { rows }) = find(&page, "r") else {
            panic!("the bars");
        };
        assert!((rows[0].share - 1.0).abs() < f32::EPSILON);
        assert!((rows[1].share - 0.25).abs() < f32::EPSILON);
    }

    #[::core::prelude::v1::test]
    fn a_day_is_shaded_by_its_tone_and_strength() {
        assert_eq!(strength(Shade::None), 0);
        assert_eq!(strength(Shade::Strong), 3);
        assert_eq!(day_tone(Tone::Good), PageTone::Up);
        assert_eq!(day_tone(Tone::Bad), PageTone::Down);
        assert_eq!(day_tone(Tone::Plain), PageTone::Plain);
    }
}
