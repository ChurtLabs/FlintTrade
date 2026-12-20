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
//! - `GET` and `PUT /api/v1/journal/notes/<day>` for today's note, saved a
//!   moment after typing stops, as the React tool saves it.
//!
//! The note is the only thing this window writes, and it is not an order:
//! nothing here sends, changes or cancels an order. Without a session
//! (signed out, engine not running) the window says so in plain words and
//! shows no fill at all; it never makes one up.
//!
//! Every figure and word comes from [`flinttrade_view::journal`].

use std::rc::Rc;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::journal::review::YearMonth;
use flinttrade_ui::{
    chart::decimal,
    plot::{Body, Line, Mark, Plot},
};
use flinttrade_view::engine::{DailyNote, JournalPage};
use flinttrade_view::journal::{
    self as model, Breakdown, Calendar, FillList, Journal, NoteState, Performance, Preset,
    RangeError, Row, Shade, SideFilter, Tile,
};
use flinttrade_view::system::Tone;
use flinttrade_view::words::journal as w;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    tooltip::Tooltip,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use time::Date;

use crate::{
    app::Desk,
    engine::{
        EngineLink, LinkState, Reader,
        client::{LinkError, Part},
        now_ist,
    },
    logbook, pnl_words,
    settings_panel::Section,
    shortcuts::{CloseJournal, JOURNAL_CONTEXT},
};

/// How long the note waits after the last key before it is saved, as the
/// React tool waited.
const SAVE_PAUSE: Duration = Duration::from_millis(800);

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
    /// Today's note.
    Notes,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Performance,
        Self::Calendar,
        Self::Breakdown,
        Self::Fills,
        Self::Notes,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Performance => w::PERFORMANCE,
            Self::Calendar => w::CALENDAR,
            Self::Breakdown => w::BREAKDOWN,
            Self::Fills => w::FILLS,
            Self::Notes => w::NOTES,
        }
    }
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
    /// The text last sent, to know whether more was typed meanwhile.
    sent: String,
    /// A read or a save on its way.
    busy: Option<Task<()>>,
    /// Text read from the engine, put in the box at the next frame (the
    /// box needs the window to change).
    pending: Option<String>,
    /// The pause before saving.
    pause: Option<Task<()>>,
}

/// The Journal window's root view.
pub struct JournalView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    tab: Tab,
    from: Entity<InputState>,
    to: Entity<InputState>,
    strategy: Entity<InputState>,
    search: Entity<InputState>,
    note_box: Entity<TextareaState>,
    /// The range last read.
    range: (Date, Date),
    range_error: Option<RangeError>,
    fills: Fills,
    reading: Option<Task<()>>,
    /// The link's generation the window last read with.
    read_with: Option<u64>,
    side: SideFilter,
    month: YearMonth,
    copied: bool,
    note: Note,
    _subs: Vec<Subscription>,
}

impl JournalView {
    /// The Journal on the running desk. Reads at once when the engine link
    /// has a session, and again whenever the session changes.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let today = now_ist().date();
        let range = Preset::Week.range(today);
        let text_box = |value: String, hint: &'static str, window: &mut Window, cx: &mut App| {
            cx.new(|cx| {
                let mut state = InputState::new(window, cx).placeholder(hint);
                state.set_value(value, window, cx);
                state
            })
        };
        let from = text_box(iso(range.0), "YYYY-MM-DD", window, cx);
        let to = text_box(iso(range.1), "YYYY-MM-DD", window, cx);
        let strategy = text_box(String::new(), w::ALL_STRATEGIES, window, cx);
        let search = text_box(String::new(), w::SEARCH_SYMBOL, window, cx);
        let note_box = cx.new(|cx| {
            let mut state = TextareaState::new(window, cx).placeholder(w::NOTE_PLACEHOLDER);
            state.set_disabled(true, cx);
            state
        });
        let engine = desk.read(cx).engine.clone();
        let appearance = desk.read(cx).appearance.clone();
        let mut subs = vec![
            cx.observe(&engine, |this, _, cx| this.follow_link(cx)),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
        ];
        for range_box in [&from, &to, &strategy] {
            subs.push(cx.subscribe_in(
                range_box,
                window,
                |this: &mut Self, _, ev: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = ev {
                        this.show_typed(window, cx);
                    }
                },
            ));
        }
        subs.push(cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        }));
        subs.push(cx.subscribe_in(
            &note_box,
            window,
            |this: &mut Self, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::Change) {
                    this.note_typed(cx);
                }
            },
        ));
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut this = Self {
            desk,
            focus,
            tab: Tab::Performance,
            from,
            to,
            strategy,
            search,
            note_box,
            range,
            range_error: None,
            fills: Fills::Idle,
            reading: None,
            read_with: None,
            side: SideFilter::All,
            month: YearMonth::of(today),
            copied: false,
            note: Note {
                day: today,
                saved: None,
                state: NoteState::Reading,
                sent: String::new(),
                busy: None,
                pause: None,
                pending: None,
            },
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
        self.reading = None;
        self.fills = Fills::Idle;
        self.note.busy = None;
        self.note.pause = None;
        self.note.saved = None;
        self.note.sent.clear();
        self.note.pending = Some(String::new());
        self.note.state = NoteState::Reading;
        self.note_box
            .update(cx, |state, cx| state.set_disabled(true, cx));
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
    fn show_typed(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) {
        let start = self.from.read(cx).value().to_string();
        let end = self.to.read(cx).value().to_string();
        match model::read_range(&start, &end) {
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
    fn show_preset(&mut self, preset: Preset, window: &mut Window, cx: &mut Context<'_, Self>) {
        let range = preset.range(now_ist().date());
        self.from
            .update(cx, |state, cx| state.set_value(iso(range.0), window, cx));
        self.to
            .update(cx, |state, cx| state.set_value(iso(range.1), window, cx));
        self.range_error = None;
        self.range = range;
        self.month = YearMonth::of(range.1);
        self.read_fills(cx);
        cx.notify();
    }

    fn read_fills(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let (start, end) = self.range;
        let strategy = self.strategy.read(cx).value().trim().to_owned();
        self.fills = Fills::Reading;
        self.copied = false;
        let generation = reader.generation;
        let job = cx.background_executor().spawn(async move {
            let strategy = (!strategy.is_empty()).then_some(strategy);
            reader
                .client
                .journal(&reader.session, start, end, strategy.as_deref())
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
        result: Result<Part<JournalPage>, LinkError>,
        start: Date,
        end: Date,
        cx: &mut Context<'_, Self>,
    ) {
        self.fills = match result {
            Ok(Part::Read(page)) => Fills::Read(Journal::new(&page, start, end)),
            Ok(Part::NotAllowed) => Fills::NotAllowed,
            Ok(Part::NotOpen) => Fills::NotOpen,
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
        self.note_box
            .update(cx, |state, cx| state.set_disabled(true, cx));
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.note(&reader.session, day) });
        self.note.busy = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.note.busy = None;
                match result {
                    Ok(Part::Read(note)) => {
                        this.note.sent = note.content.clone();
                        this.note.pending = Some(note.content.clone());
                        this.note_box
                            .update(cx, |state, cx| state.set_disabled(false, cx));
                        this.note.saved = Some(note);
                        this.note.state = NoteState::Saved;
                    }
                    Ok(Part::NotAllowed | Part::NotOpen) => this.note.state = NoteState::Locked,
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
    fn note_typed(&mut self, cx: &mut Context<'_, Self>) {
        if matches!(self.note.state, NoteState::Reading | NoteState::Locked) {
            return;
        }
        let text = self.note_box.read(cx).value().to_string();
        if !model::note_fits(&text) {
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
        let text = self.note_box.read(cx).value().to_string();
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
                    Ok(Part::Read(note)) => {
                        this.note.saved = Some(note);
                        let now = this.note_box.read(cx).value().to_string();
                        if now == this.note.sent {
                            this.note.state = NoteState::Saved;
                        } else {
                            this.note.state = NoteState::Unsaved;
                            this.save_note(cx);
                        }
                    }
                    Ok(Part::NotAllowed | Part::NotOpen) => this.note.state = NoteState::Failed,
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

    fn clear_note(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.note_box
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.note.pause = None;
        self.save_note(cx);
    }

    fn open_system(&mut self, cx: &mut Context<'_, Self>) {
        self.desk
            .update(cx, |d, cx| d.open_settings_at(Section::System, cx));
    }

    fn copy_csv(&mut self, csv: String, cx: &mut Context<'_, Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(csv));
        self.copied = true;
        cx.notify();
    }
}

/// `2026-12-16`.
fn iso(day: Date) -> String {
    flinttrade_view::engine::route::iso_date(day)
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

/// A grid of score tiles.
fn tiles(id: &'static str, tiles: &[Tile], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    h_flex()
        .id(id)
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
                .when_some(tile.detail.clone(), |this, detail| {
                    this.child(quiet(detail, cx))
                })
        }))
}

/// A list of named amounts, with a bar for each against the largest.
fn rows(id: impl Into<ElementId>, rows: &[Row], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    let largest = rows
        .iter()
        .map(|r| r.amount.abs())
        .max()
        .unwrap_or(Decimal::ZERO);
    v_flex().id(id.into()).children(rows.iter().map(|row| {
        let share = if largest.is_zero() {
            0.0
        } else {
            f32::try_from(row.amount.abs() / largest).unwrap_or(0.0)
        };
        h_flex()
            .py(px(3.))
            .gap_3()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .text_sm()
            .child(
                div()
                    .w(px(200.))
                    .flex_none()
                    .truncate()
                    .child(row.name.clone()),
            )
            .child(
                div().w(px(120.)).flex_none().h(px(6.)).child(
                    div()
                        .h_full()
                        .w(px(120. * share))
                        .rounded(px(2.))
                        .bg(tone_colour(row.tone, cx).opacity(0.6)),
                ),
            )
            .child(
                div()
                    .w(px(130.))
                    .flex_none()
                    .font_family(theme.mono_font_family.clone())
                    .text_color(tone_colour(row.tone, cx))
                    .child(row.value.clone()),
            )
            .when_some(row.count.clone(), |this, count| {
                this.child(quiet(count, cx))
            })
    }))
}

fn section(title: &'static str, body: impl IntoElement, cx: &App) -> impl IntoElement {
    v_flex().gap_1p5().child(heading(title, cx)).child(body)
}

impl JournalView {
    /// What shows when there is no session, or nothing could be read.
    fn empty_state(&self, state: LinkState, cx: &mut Context<'_, Self>) -> AnyElement {
        let (headline, detail) = match state {
            LinkState::NotRunning => (w::NOT_RUNNING, w::NOT_RUNNING_DETAIL),
            LinkState::SessionEnded => (w::SESSION_ENDED, w::SESSION_ENDED_DETAIL),
            _ => (w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
        };
        v_flex()
            .id("journal-empty")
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
                    Button::new("journal-open-system")
                        .small()
                        .primary()
                        .label(w::OPEN_SYSTEM)
                        .on_click(cx.listener(|this, _, _, cx| this.open_system(cx))),
                ),
            )
            .into_any_element()
    }

    /// The range boxes, the quick ranges and the tabs.
    fn header(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let reading = self.reading.is_some();
        let labelled = |label: &'static str, input: &Entity<InputState>, width: f32| {
            v_flex()
                .gap_0p5()
                .child(quiet(label, cx))
                .child(div().w(px(width)).child(Input::new(input).small()))
        };
        let presets = h_flex()
            .gap_1()
            .children(Preset::ALL.iter().enumerate().map(|(i, &preset)| {
                Button::new(("journal-preset", i))
                    .small()
                    .ghost()
                    .label(preset.label())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.show_preset(preset, window, cx);
                    }))
            }));
        let range_words = match &self.fills {
            Fills::Read(journal) => journal.range_words(),
            _ => w::range(
                &flinttrade_view::en_in::date(self.range.0),
                &flinttrade_view::en_in::date(self.range.1),
            ),
        };
        let tabs = h_flex()
            .gap_1()
            .children(Tab::ALL.iter().enumerate().map(|(i, &tab)| {
                Button::new(("journal-tab", i))
                    .small()
                    .when(tab == self.tab, |b| b.primary())
                    .when(tab != self.tab, |b| b.outline())
                    .selected(tab == self.tab)
                    .label(tab.name())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab;
                        cx.notify();
                    }))
            }));
        v_flex()
            .gap_2()
            .p_4()
            .border_b_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .flex_wrap()
                    .child(labelled(w::FROM, &self.from, 120.))
                    .child(labelled(w::TO, &self.to, 120.))
                    .child(labelled(w::STRATEGY, &self.strategy, 160.))
                    .child(
                        Button::new("journal-show")
                            .small()
                            .primary()
                            .label(w::SHOW)
                            .disabled(reading)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show_typed(window, cx);
                            })),
                    )
                    .child(
                        Button::new("journal-refresh")
                            .small()
                            .outline()
                            .label(w::REFRESH)
                            .disabled(reading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.read_fills(cx);
                                if matches!(this.note.state, NoteState::Locked) {
                                    this.read_note(cx);
                                }
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(presets)
                    .child(quiet(range_words, cx)),
            )
            .child(match self.range_error {
                Some(why) => div()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(why.words())
                    .into_any_element(),
                None => quiet(w::RANGE_DETAIL, cx).into_any_element(),
            })
            .child(tabs)
            .into_any_element()
    }

    /// The tab's body, once the fills are read.
    fn body(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> AnyElement {
        if self.tab == Tab::Notes {
            return self.notes(window, cx);
        }
        let journal = match &self.fills {
            Fills::Read(journal) => journal,
            Fills::Idle | Fills::Reading => return quiet(w::READING, cx).into_any_element(),
            Fills::NotAllowed => return quiet(w::NOT_ALLOWED, cx).into_any_element(),
            Fills::NotOpen => return quiet(w::NOT_OPEN, cx).into_any_element(),
            Fills::Unreadable => {
                return v_flex()
                    .gap_1()
                    .child(heading(w::UNREADABLE, cx))
                    .child(quiet(w::UNREADABLE_DETAIL, cx))
                    .into_any_element();
            }
        };
        if journal.is_empty() {
            return quiet(w::NO_FILLS, cx).into_any_element();
        }
        let slice = journal.slice_note();
        let body = match self.tab {
            Tab::Performance => performance(&journal.performance(), &self.desk, cx),
            Tab::Calendar => self.calendar(&journal.calendar(self.month, now_ist().date()), cx),
            Tab::Breakdown => breakdown(&journal.breakdown(), cx),
            Tab::Fills => {
                let search = self.search.read(cx).value().to_string();
                let list = journal.fill_list(self.side, &search);
                self.fill_list(list, cx)
            }
            Tab::Notes => unreachable!("handled above"),
        };
        v_flex()
            .gap_4()
            .when_some(slice, |this, slice| {
                this.child(div().text_xs().text_color(cx.theme().warning).child(slice))
            })
            .child(body)
            .into_any_element()
    }

    fn calendar(&self, calendar: &Calendar, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let nav = h_flex()
            .gap_1()
            .child(
                Button::new("journal-month-back")
                    .small()
                    .outline()
                    .label(w::PREVIOUS)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.month = this.month.previous();
                        cx.notify();
                    })),
            )
            .child(
                Button::new("journal-month-now")
                    .small()
                    .ghost()
                    .label(w::THIS_MONTH)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.month = YearMonth::of(now_ist().date());
                        cx.notify();
                    })),
            )
            .child(
                Button::new("journal-month-on")
                    .small()
                    .outline()
                    .label(w::NEXT)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.month = this.month.next();
                        cx.notify();
                    })),
            );
        let cell_size = px(64.);
        let months = h_flex().gap_4().items_start().flex_wrap().children(
            calendar.months.iter().enumerate().map(|(m, month)| {
                let head = h_flex().children(w::WEEKDAYS.iter().map(|day| {
                    div()
                        .w(cell_size)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(*day)
                }));
                let weeks = month.weeks.iter().map(|week| {
                    h_flex().children(week.iter().map(|cell| match cell {
                        None => div().w(cell_size).h(px(44.)).into_any_element(),
                        Some(cell) => {
                            let base = match cell.tone {
                                Tone::Good => theme.success,
                                Tone::Bad => theme.danger,
                                _ => theme.muted,
                            };
                            let fill = match cell.shade {
                                Shade::None => theme.muted.opacity(0.4),
                                Shade::Light => base.opacity(0.25),
                                Shade::Mid => base.opacity(0.5),
                                Shade::Strong => base.opacity(0.8),
                            };
                            div()
                                .id(SharedString::from(format!("journal-day-{}", cell.date)))
                                .w(cell_size)
                                .h(px(44.))
                                .p(px(2.))
                                .child(
                                    v_flex()
                                        .size_full()
                                        .px_1()
                                        .rounded(theme.radius)
                                        .bg(fill)
                                        .when(cell.today, |this| {
                                            this.border_2().border_color(theme.ring)
                                        })
                                        .when(cell.future, |this| this.opacity(0.4))
                                        .text_xs()
                                        .child(cell.day.to_string())
                                        .when_some(cell.value.clone(), |this, value| {
                                            this.child(
                                                div()
                                                    .text_size(px(9.5))
                                                    .font_family(theme.mono_font_family.clone())
                                                    .truncate()
                                                    .child(value),
                                            )
                                        }),
                                )
                                .tooltip({
                                    let detail = cell.detail.clone();
                                    move |window, cx| Tooltip::new(detail.clone()).build(window, cx)
                                })
                                .into_any_element()
                        }
                    }))
                });
                v_flex()
                    .id(("journal-month", m))
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .child(heading_owned(month.title.clone(), cx))
                            .child(
                                div()
                                    .text_sm()
                                    .font_family(theme.mono_font_family.clone())
                                    .text_color(tone_colour(month.tone, cx))
                                    .child(month.total.clone()),
                            ),
                    )
                    .child(head)
                    .children(weeks)
            }),
        );
        let legend = h_flex()
            .gap_1()
            .items_center()
            .child(quiet(w::LOSS, cx))
            .children([0.8, 0.5, 0.25].iter().map(|o| {
                div()
                    .size(px(12.))
                    .rounded(px(2.))
                    .bg(theme.danger.opacity(*o))
            }))
            .child(
                div()
                    .size(px(12.))
                    .rounded(px(2.))
                    .bg(theme.muted.opacity(0.4)),
            )
            .children([0.25, 0.5, 0.8].iter().map(|o| {
                div()
                    .size(px(12.))
                    .rounded(px(2.))
                    .bg(theme.success.opacity(*o))
            }))
            .child(quiet(w::GAIN, cx));
        v_flex()
            .gap_3()
            .child(tiles("journal-calendar-summary", &calendar.summary, cx))
            .child(nav)
            .child(months)
            .child(legend)
            .child(quiet(w::CALENDAR_DETAIL, cx))
            .into_any_element()
    }

    fn fill_list(&self, list: FillList, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let filters = h_flex()
            .gap_1()
            .children(list.filters.iter().enumerate().map(|(i, (filter, label))| {
                let filter = *filter;
                Button::new(("journal-side", i))
                    .small()
                    .when(filter == self.side, |b| b.primary())
                    .when(filter != self.side, |b| b.outline())
                    .selected(filter == self.side)
                    .label(label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.side = filter;
                        cx.notify();
                    }))
            }));
        let csv = list.csv.clone();
        let tools = h_flex()
            .gap_3()
            .items_center()
            .flex_wrap()
            .child(filters)
            .child(
                div()
                    .w(px(200.))
                    .child(Input::new(&self.search).small().cleanable(true)),
            )
            .child(
                Button::new("journal-copy-csv")
                    .small()
                    .outline()
                    .label(if self.copied { w::COPIED } else { w::COPY_CSV })
                    .disabled(list.rows.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| this.copy_csv(csv.clone(), cx))),
            );
        let widths: [f32; 10] = [170., 200., 70., 50., 80., 90., 120., 110., 80., 110.];
        let heads = [
            w::TIME,
            w::SYMBOL,
            w::EXCHANGE,
            w::SIDE,
            w::QUANTITY,
            w::PRICE,
            w::VALUE,
            w::PNL,
            w::CHARGES,
            w::STRATEGY,
        ];
        let head = h_flex()
            .py_1()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .children(
                heads
                    .iter()
                    .zip(widths)
                    .map(|(h, wd)| div().w(px(wd)).flex_none().child(*h)),
            );
        let table = if list.rows.is_empty() {
            quiet(w::NO_MATCH, cx).into_any_element()
        } else {
            v_flex()
                .id("journal-fills")
                .child(head)
                .children(list.rows.iter().map(|row| {
                    let cell = |text: String, i: usize| {
                        div().w(px(widths[i])).flex_none().truncate().child(text)
                    };
                    h_flex()
                        .py(px(3.))
                        .gap_2()
                        .border_b_1()
                        .border_color(theme.border)
                        .text_sm()
                        .child(
                            cell(row.time.clone(), 0)
                                .text_xs()
                                .text_color(theme.muted_foreground),
                        )
                        .child(cell(row.symbol.clone(), 1))
                        .child(cell(row.exchange.clone(), 2))
                        .child(
                            cell(row.side.to_owned(), 3).text_color(tone_colour(row.side_tone, cx)),
                        )
                        .child(
                            cell(row.quantity.clone(), 4)
                                .font_family(theme.mono_font_family.clone()),
                        )
                        .child(
                            cell(row.price.clone(), 5).font_family(theme.mono_font_family.clone()),
                        )
                        .child(
                            cell(row.value.clone(), 6).font_family(theme.mono_font_family.clone()),
                        )
                        .child(
                            cell(row.pnl.clone().unwrap_or_default(), 7)
                                .font_family(theme.mono_font_family.clone())
                                .text_color(tone_colour(row.pnl_tone, cx)),
                        )
                        .child(
                            cell(row.fees.clone().unwrap_or_default(), 8)
                                .font_family(theme.mono_font_family.clone()),
                        )
                        .child(cell(row.strategy.clone(), 9).text_xs())
                }))
                .into_any_element()
        };
        v_flex()
            .gap_2()
            .child(tools)
            .child(
                div()
                    .id("journal-fills-scroll")
                    .overflow_x_scroll()
                    .child(table),
            )
            .child(quiet(list.footer, cx))
            .into_any_element()
    }

    fn notes(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let text = self.note_box.read(cx).value().to_string();
        let view = model::note_view(
            self.note.day,
            &text,
            self.note.state,
            self.note.saved.as_ref(),
        );
        let locked = self.note.state == NoteState::Locked;
        v_flex()
            .gap_2()
            .max_w(px(760.))
            .child(heading_owned(view.title, cx))
            .child(
                Textarea::new(&self.note_box)
                    .h(px(320.))
                    .disabled(!view.editable),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(tone_colour(view.tone, cx))
                            .child(view.state),
                    )
                    .child(quiet(view.words, cx))
                    .child(div().flex_1())
                    .when(locked, |this| {
                        this.child(
                            Button::new("journal-note-retry")
                                .small()
                                .outline()
                                .label(w::TRY_AGAIN)
                                .on_click(cx.listener(|this, _, _, cx| this.read_note(cx))),
                        )
                    })
                    .child(
                        Button::new("journal-note-clear")
                            .small()
                            .ghost()
                            .label(w::CLEAR)
                            .disabled(!view.editable || text.is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.clear_note(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(w::NOTE_DETAIL),
            )
            .into_any_element()
    }
}

fn heading_owned(text: String, cx: &App) -> Div {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .child(text)
}

fn performance(p: &Performance, desk: &Entity<Desk>, cx: &App) -> AnyElement {
    if !p.scored {
        return quiet(w::NO_CLOSED, cx).into_any_element();
    }
    let look = *desk.read(cx).appearance.read(cx);
    let colours = look.chart_colours();
    let mut values: Vec<Option<f64>> = p.equity.iter().map(|v| f64::try_from(*v).ok()).collect();
    if values.len() == 1 {
        values.insert(0, Some(0.0));
    }
    let slots = values.len().max(2);
    let last = p.equity.last().copied().unwrap_or(Decimal::ZERO);
    let ink = if last < Decimal::ZERO {
        colours.down
    } else {
        colours.up
    };
    let curve = Plot::new(
        "journal-equity",
        Body::Lines(vec![Line::new(values, ink)]),
        slots,
        Rc::new(|v| pnl_words::pnl_axis(decimal(v))),
        colours,
    )
    .levels(vec![Mark {
        at: 0.0,
        colour: colours.dim,
        label: String::new(),
        right: false,
    }])
    .text_scale(look.text_scale());
    v_flex()
        .gap_4()
        .child(tiles("journal-scores", &p.tiles, cx))
        .child(section(
            w::EQUITY,
            v_flex()
                .gap_1()
                .child(div().h(px(180.)).w_full().child(curve))
                .child(quiet(w::EQUITY_DETAIL, cx)),
            cx,
        ))
        .child(section(
            w::STREAKS,
            tiles("journal-streaks", &p.streaks, cx),
            cx,
        ))
        .child(section(
            w::BY_STRATEGY,
            v_flex()
                .gap_1()
                .child(rows("journal-strategies", &p.strategies, cx))
                .when_some(p.restored.clone(), |this, line| this.child(quiet(line, cx))),
            cx,
        ))
        .child(section(
            w::BY_MONTH,
            rows("journal-months", &p.months, cx),
            cx,
        ))
        .child(section(
            w::BY_WEEKDAY,
            rows("journal-weekdays", &p.weekdays, cx),
            cx,
        ))
        .child(section(
            w::BY_SYMBOL,
            rows("journal-symbols", &p.symbols, cx),
            cx,
        ))
        .into_any_element()
}

fn breakdown(b: &Breakdown, cx: &App) -> AnyElement {
    let holding = if b.holding.is_empty() {
        quiet(w::NO_HOLDING, cx).into_any_element()
    } else {
        v_flex()
            .gap_1()
            .child(tiles("journal-holding", &b.holding, cx))
            .child(quiet(w::HOLDING_DETAIL, cx))
            .into_any_element()
    };
    let spread = if b.reward_spread.is_empty() {
        quiet(w::NO_REWARD_SPREAD, cx).into_any_element()
    } else {
        let most = b
            .reward_spread
            .iter()
            .map(|(_, n)| *n)
            .max()
            .unwrap_or(0)
            .max(1);
        let theme = cx.theme().clone();
        v_flex()
            .id("journal-reward-spread")
            .children(b.reward_spread.iter().map(|(label, n)| {
                #[allow(clippy::cast_precision_loss)]
                let share = *n as f32 / most as f32;
                h_flex()
                    .py(px(3.))
                    .gap_3()
                    .items_center()
                    .text_sm()
                    .child(div().w(px(120.)).flex_none().child(label.clone()))
                    .child(
                        div().w(px(160.)).h(px(6.)).child(
                            div()
                                .h_full()
                                .w(px(160. * share))
                                .rounded(px(2.))
                                .bg(theme.success.opacity(0.6)),
                        ),
                    )
                    .child(
                        div()
                            .font_family(theme.mono_font_family.clone())
                            .child(w::fills(*n)),
                    )
            }))
            .into_any_element()
    };
    v_flex()
        .gap_4()
        .child(tiles("journal-breakdown", &b.tiles, cx))
        .child(section(w::HOLDING, holding, cx))
        .child(section(
            w::WEEKLY_WIN_RATE,
            rows("journal-weeks", &b.weeks, cx),
            cx,
        ))
        .child(section(
            w::MONTHLY_WIN_RATE,
            rows("journal-win-months", &b.months, cx),
            cx,
        ))
        .child(
            h_flex()
                .gap_6()
                .items_start()
                .flex_wrap()
                .child(section(
                    w::BEST_DAYS,
                    rows("journal-best", &b.best_days, cx),
                    cx,
                ))
                .child(section(
                    w::WORST_DAYS,
                    rows("journal-worst", &b.worst_days, cx),
                    cx,
                )),
        )
        .child(section(
            w::INSTRUMENTS,
            rows("journal-instruments", &b.instruments, cx),
            cx,
        ))
        .child(section(w::REWARD_SPREAD, spread, cx))
        .into_any_element()
}

impl Focusable for JournalView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl JournalView {
    /// The window's contents, which [`Render::render`] frames in Practice.
    fn content(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = *self.desk.read(cx).appearance.read(cx);
        let page = flinttrade_ui::colour::background(appearance.palette().page);
        let theme = cx.theme().clone();
        if let Some(text) = self.note.pending.take() {
            self.note_box
                .update(cx, |state, cx| state.set_value(text, window, cx));
        }
        let link = self.link(cx);
        let state = link.read(cx).state();
        let signed_in = link.read(cx).reader().is_some();
        let root = v_flex()
            .id("journal")
            .key_context(JOURNAL_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseJournal, window, _| window.remove_window())
            .size_full()
            .bg(page)
            .text_color(theme.foreground);
        if !signed_in {
            return root
                .child(
                    div()
                        .p_4()
                        .text_lg()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(w::TITLE),
                )
                .child(self.empty_state(state, cx));
        }
        let header = self.header(cx);
        let body = self.body(window, cx);
        root.child(header).child(
            v_flex()
                .id("journal-body")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .p_4()
                .child(body),
        )
    }
}

impl Render for JournalView {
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
    fn every_tab_has_a_name_and_notes_come_last() {
        for tab in Tab::ALL {
            assert!(!tab.name().is_empty());
        }
        assert_eq!(Tab::ALL.last(), Some(&Tab::Notes));
        assert_eq!(Tab::ALL[0], Tab::Performance);
    }

    #[::core::prelude::v1::test]
    fn the_note_waits_as_the_terminal_did() {
        assert_eq!(SAVE_PAUSE, Duration::from_millis(800));
    }
}
