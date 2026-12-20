//! The Evaluation window: the decision model's state and the Live
//! qualification record, the model runs and adoptions the engine holds, a
//! model run with its backtest and forward test side by side, an adoption
//! with the qualification evidence it rested on, the saved models' ONNX
//! copies and manifests, and signal retraining.
//!
//! It replaces the read side of the React terminal's testing evidence and
//! adoption screens; see `docs/desk-studio.md` for what was kept, merged,
//! cut and left for later. It is a window of its own, as Automation is,
//! because it reads the engine and the Studio window's code reaches no
//! engine route. It reads the engine on this computer through the desk's
//! engine link, with the session the System section signs in with, and
//! writes nothing:
//!
//! - `GET /api/v1/ping`: the Practice and Live decision model's state and
//!   whether a Live qualification record exists, on every refresh;
//! - `GET /api/v1/backtest/experiments?limit=&offset=` and
//!   `GET /api/v1/backtest/adoptions?limit=&offset=`: model runs and
//!   adoptions, newest first, a page at a time (More reads the next);
//! - `GET /api/v1/backtest/evaluation/model-files`,
//!   `GET /api/v1/backtest/evaluation/retraining` and
//!   `GET /api/v1/backtest/evaluation/live-qualification`: the saved
//!   models' files, the retraining attempts and the Live qualification
//!   record. These and the two lists are read when the window opens, on
//!   Refresh and when the session changes;
//! - `GET /api/v1/backtest/experiments/<id>`: one model run, by its id;
//! - `GET /api/v1/backtest/trials/<id>`: each of its trials, at most
//!   [`evaluation::MOST_TRIALS`];
//! - `GET /api/v1/backtest/adoptions/<id>`: one adoption, by its id.
//!
//! Picking a run or an adoption in a list reads it in full, as typing its
//! id does. Nothing here trains, grades, qualifies or adopts a model, and
//! nothing here sends, changes or cancels an order: adopting stays in the
//! terminal for now, and Live stays locked. Without a session
//! (signed out, engine not running) the window says so and shows nothing
//! read; it never makes one up.
//!
//! Every word and figure comes from [`flinttrade_view::evaluation`].

use flinttrade_core::ist::IstDateTime;
use flinttrade_view::en_in;
use flinttrade_view::engine::{
    Adoption, AdoptionPage, ExperimentPage, LiveQualification, ModelFile, Ping,
};
use flinttrade_view::evaluation::{self, Comparison, Row};
use flinttrade_view::system::{Line, Tone};
use flinttrade_view::words::evaluation as w;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::{
    app::Desk,
    engine::{
        EngineLink, LinkState, POLL, Reader,
        client::{EvaluationLists, LinkError, Listed, Lookup, RunReading},
        now_ist,
    },
    settings_panel::Section,
    shortcuts::{CloseEvaluation, EVALUATION_CONTEXT},
};

/// Where a read of one record by its id stands.
enum Shown<T> {
    /// Nothing asked yet.
    Idle,
    /// The id typed is not one the engine could hold.
    BadId,
    /// On its way.
    Reading,
    /// Read.
    Found(T),
    /// The engine holds no such record.
    Unknown,
    /// The session may not read it.
    NotAllowed,
    /// The engine is not keeping these just now.
    NotOpen,
    /// The engine answered something the desk cannot read.
    Unreadable,
}

impl<T> Shown<T> {
    fn of(result: Result<Lookup<T>, LinkError>) -> Self {
        match result {
            Ok(Lookup::Found(value)) => Self::Found(value),
            Ok(Lookup::Unknown) => Self::Unknown,
            Ok(Lookup::NotAllowed) => Self::NotAllowed,
            Ok(Lookup::NotOpen) => Self::NotOpen,
            Err(_) => Self::Unreadable,
        }
    }
}

/// One record the window reads by id: what was asked and where it stands.
struct ById<T> {
    /// The id asked for.
    id: Option<String>,
    shown: Shown<T>,
    /// The link generation it was read with.
    with: Option<u64>,
    task: Option<Task<()>>,
}

impl<T> ById<T> {
    const fn new() -> Self {
        Self {
            id: None,
            shown: Shown::Idle,
            with: None,
            task: None,
        }
    }

    fn forget(&mut self) {
        if !matches!(self.shown, Shown::BadId) {
            self.shown = Shown::Idle;
        }
        self.with = None;
        self.task = None;
    }
}

/// Which record a read is for, and which list holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Run,
    Adoption,
}

/// One page of a list, as rows.
struct PageRows {
    rows: Vec<Row>,
    offset: u64,
    total: u64,
}

impl PageRows {
    fn runs(page: ExperimentPage) -> Self {
        Self {
            rows: page.experiments.iter().map(evaluation::run_row).collect(),
            offset: page.offset,
            total: page.total,
        }
    }

    fn adoptions(page: AdoptionPage) -> Self {
        Self {
            rows: page
                .adoptions
                .iter()
                .map(evaluation::adoption_row)
                .collect(),
            offset: page.offset,
            total: page.total,
        }
    }
}

/// A list read a page at a time.
struct Paged {
    rows: Vec<Row>,
    total: u64,
    /// Where the next page starts, while the engine holds more.
    next: Option<u64>,
    /// A read of the next page on its way.
    more: Option<Task<()>>,
    /// Why the last read of the next page found nothing.
    more_failed: Option<&'static str>,
}

impl Paged {
    fn first(page: PageRows) -> Self {
        let next = evaluation::next_offset(page.offset, page.rows.len(), page.total);
        Self {
            rows: page.rows,
            total: page.total,
            next,
            more: None,
            more_failed: None,
        }
    }

    fn absorb(&mut self, page: PageRows) {
        self.next = evaluation::next_offset(page.offset, page.rows.len(), page.total);
        self.total = page.total;
        evaluation::append_new(&mut self.rows, page.rows);
        self.more_failed = None;
    }
}

/// Where a list or a check stands once read.
enum Listing<T> {
    Found(T),
    NotAllowed,
    NotOpen,
    Unreadable,
}

impl<T> Listing<T> {
    fn of<U>(listed: Listed<U>, found: impl FnOnce(U) -> T) -> Self {
        match listed {
            Listed::Found(value) => Self::Found(found(value)),
            Listed::NotAllowed => Self::NotAllowed,
            Listed::NotOpen => Self::NotOpen,
        }
    }
}

/// The lists and checks, read together with one link generation.
struct Lists {
    with: u64,
    runs: Listing<Paged>,
    adoptions: Listing<Paged>,
    retraining: Listing<(Vec<Row>, u64)>,
    model_files: Listing<(Vec<ModelFile>, u64)>,
    live: Listing<LiveQualification>,
}

impl Lists {
    fn of(with: u64, read: EvaluationLists) -> Self {
        Self {
            with,
            runs: Listing::of(read.runs, |p| Paged::first(PageRows::runs(p))),
            adoptions: Listing::of(read.adoptions, |p| Paged::first(PageRows::adoptions(p))),
            retraining: Listing::of(read.retraining, |p| {
                (
                    p.attempts.iter().map(evaluation::retraining_row).collect(),
                    p.total,
                )
            }),
            model_files: Listing::of(read.model_files, |p| (p.models, p.total)),
            live: Listing::of(read.live_qualification, |q| q),
        }
    }

    const fn unreadable(with: u64) -> Self {
        Self {
            with,
            runs: Listing::Unreadable,
            adoptions: Listing::Unreadable,
            retraining: Listing::Unreadable,
            model_files: Listing::Unreadable,
            live: Listing::Unreadable,
        }
    }

    fn paged(&mut self, kind: Kind) -> Option<&mut Paged> {
        match kind {
            Kind::Run => match &mut self.runs {
                Listing::Found(paged) => Some(paged),
                _ => None,
            },
            Kind::Adoption => match &mut self.adoptions {
                Listing::Found(paged) => Some(paged),
                _ => None,
            },
        }
    }
}

/// The Evaluation window's root view.
pub struct EvaluationView {
    desk: Entity<Desk>,
    focus: FocusHandle,
    /// The last ping, with the link generation and when it was read.
    ping: Option<(u64, Ping, IstDateTime)>,
    unreadable: bool,
    reading: Option<Task<()>>,
    _poll: Task<()>,
    run_box: Entity<InputState>,
    adoption_box: Entity<InputState>,
    run: ById<RunReading>,
    adoption: ById<Adoption>,
    /// The lists and checks, once read.
    lists: Option<Lists>,
    /// Their read on its way.
    listing: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EvaluationView {
    /// The window on the running desk. Reads the decision model's state at
    /// once when the engine link has a session, again every [`POLL`], and
    /// whenever the session changes.
    pub fn new(desk: Entity<Desk>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let engine = desk.read(cx).engine.clone();
        let appearance = desk.read(cx).appearance.clone();
        let run_box = cx.new(|cx| InputState::new(window, cx).placeholder(w::RUN_ID_HINT));
        let adoption_box =
            cx.new(|cx| InputState::new(window, cx).placeholder(w::ADOPTION_ID_HINT));
        let mut subs = vec![
            cx.observe(&engine, |this, _, cx| this.follow_link(cx)),
            cx.observe(&appearance, |_, _, cx| cx.notify()),
        ];
        for (input, kind) in [(&run_box, Kind::Run), (&adoption_box, Kind::Adoption)] {
            subs.push(cx.subscribe(input, move |this, _, ev: &InputEvent, cx| {
                if let InputEvent::PressEnter { .. } = ev {
                    this.show_typed(kind, cx);
                }
            }));
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                    break;
                }
            }
        });
        let mut this = Self {
            desk,
            focus,
            ping: None,
            unreadable: false,
            reading: None,
            _poll: poll,
            run_box,
            adoption_box,
            run: ById::new(),
            adoption: ById::new(),
            lists: None,
            listing: None,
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
                let current = self.ping.as_ref().map(|(g, _, _)| *g);
                if current != Some(reader.generation) && self.reading.is_none() {
                    self.read_ping(cx);
                }
                let listed = self.lists.as_ref().map(|l| l.with);
                if listed != Some(reader.generation) && self.listing.is_none() {
                    self.read_lists(cx);
                }
                if self.run.id.is_some() && self.run.with != Some(reader.generation) {
                    self.read_run(cx);
                }
                if self.adoption.id.is_some() && self.adoption.with != Some(reader.generation) {
                    self.read_adoption(cx);
                }
            }
            None => self.forget(),
        }
        cx.notify();
    }

    fn forget(&mut self) {
        self.ping = None;
        self.reading = None;
        self.unreadable = false;
        self.run.forget();
        self.adoption.forget();
        self.lists = None;
        self.listing = None;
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

    /// The poll's read: the decision model only, and only while signed in.
    fn poll(&mut self, cx: &mut Context<'_, Self>) {
        if self.reading.is_none() && self.link(cx).read(cx).reader().is_some() {
            self.read_ping(cx);
        }
    }

    fn read_ping(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            self.forget();
            cx.notify();
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.ping(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if this.current(generation, cx) {
                    match result {
                        Ok(ping) => {
                            this.unreadable = false;
                            this.ping = Some((generation, ping, now_ist()));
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

    /// Reads the lists and checks: the first page of runs and adoptions,
    /// the model files, retraining and the Live qualification record.
    fn read_lists(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            self.forget();
            cx.notify();
            return;
        };
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.evaluation_lists(&reader.session) });
        self.listing = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.listing = None;
                if this.current(generation, cx) {
                    match result {
                        Ok(read) => this.lists = Some(Lists::of(generation, read)),
                        Err(error) => {
                            this.lists = Some(Lists::unreadable(generation));
                            this.failed(generation, &error, cx);
                        }
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Reads the next page of a list and adds it under the rows shown.
    fn read_more(&mut self, kind: Kind, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let generation = reader.generation;
        let Some(offset) = self
            .lists
            .as_mut()
            .filter(|l| l.with == generation)
            .and_then(|l| l.paged(kind))
            .filter(|p| p.more.is_none())
            .and_then(|p| p.next)
        else {
            return;
        };
        let job = cx.background_executor().spawn(async move {
            let (client, session) = (&reader.client, &reader.session);
            match kind {
                Kind::Run => client
                    .experiments(session, offset)
                    .map(|l| Listing::of(l, PageRows::runs)),
                Kind::Adoption => client
                    .adoptions(session, offset)
                    .map(|l| Listing::of(l, PageRows::adoptions)),
            }
        });
        let task = cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(paged) = this
                    .lists
                    .as_mut()
                    .filter(|l| l.with == generation)
                    .and_then(|l| l.paged(kind))
                else {
                    return;
                };
                paged.more = None;
                match result {
                    Ok(Listing::Found(page)) => paged.absorb(page),
                    Ok(Listing::NotAllowed) => paged.more_failed = Some(w::LIST_NOT_ALLOWED),
                    Ok(Listing::NotOpen | Listing::Unreadable) => {
                        paged.more_failed = Some(w::NOT_OPEN);
                    }
                    Err(error) => {
                        paged.more_failed = Some(w::UNREADABLE);
                        if this.current(generation, cx) {
                            this.failed(generation, &error, cx);
                        }
                    }
                }
                cx.notify();
            });
        });
        if let Some(paged) = self.lists.as_mut().and_then(|l| l.paged(kind)) {
            paged.more = Some(task);
        }
        cx.notify();
    }

    /// Shows a row picked in a list in full, as if its id were typed.
    fn pick(&mut self, kind: Kind, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let input = match kind {
            Kind::Run => self.run_box.clone(),
            Kind::Adoption => self.adoption_box.clone(),
        };
        input.update(cx, |state, cx| state.set_value(id.to_owned(), window, cx));
        self.show_typed(kind, cx);
    }

    /// Reads the id typed in one of the boxes, when the engine could hold
    /// it.
    fn show_typed(&mut self, kind: Kind, cx: &mut Context<'_, Self>) {
        let input = match kind {
            Kind::Run => &self.run_box,
            Kind::Adoption => &self.adoption_box,
        };
        let typed = input.read(cx).value().to_string();
        let id = evaluation::valid_id(&typed).map(str::to_owned);
        match kind {
            Kind::Run => {
                self.run.id.clone_from(&id);
                if id.is_some() {
                    self.read_run(cx);
                } else {
                    self.run.task = None;
                    self.run.shown = Shown::BadId;
                }
            }
            Kind::Adoption => {
                self.adoption.id.clone_from(&id);
                if id.is_some() {
                    self.read_adoption(cx);
                } else {
                    self.adoption.task = None;
                    self.adoption.shown = Shown::BadId;
                }
            }
        }
        cx.notify();
    }

    fn read_run(&mut self, cx: &mut Context<'_, Self>) {
        let Some(id) = self.run.id.clone() else {
            return;
        };
        let Some(reader) = self.reader(cx) else {
            self.run.forget();
            cx.notify();
            return;
        };
        let generation = reader.generation;
        self.run.with = Some(generation);
        self.run.shown = Shown::Reading;
        let asked = id.clone();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.run(&reader.session, &asked) });
        self.run.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.run.id.as_deref() != Some(id.as_str()) || !this.current(generation, cx) {
                    return;
                }
                this.run.task = None;
                if let Err(error) = &result {
                    this.failed(generation, error, cx);
                }
                this.run.shown = Shown::of(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn read_adoption(&mut self, cx: &mut Context<'_, Self>) {
        let Some(id) = self.adoption.id.clone() else {
            return;
        };
        let Some(reader) = self.reader(cx) else {
            self.adoption.forget();
            cx.notify();
            return;
        };
        let generation = reader.generation;
        self.adoption.with = Some(generation);
        self.adoption.shown = Shown::Reading;
        let asked = id.clone();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.adoption(&reader.session, &asked) });
        self.adoption.task = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.adoption.id.as_deref() != Some(id.as_str()) || !this.current(generation, cx)
                {
                    return;
                }
                this.adoption.task = None;
                if let Err(error) = &result {
                    this.failed(generation, error, cx);
                }
                this.adoption.shown = Shown::of(result);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        self.read_ping(cx);
        self.read_lists(cx);
        if self.run.id.is_some() {
            self.read_run(cx);
        }
        if self.adoption.id.is_some() {
            self.read_adoption(cx);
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

fn section(title: &'static str, body: impl IntoElement, cx: &App) -> Div {
    v_flex().gap_1p5().child(heading(title, cx)).child(body)
}

/// Lines as a label column and a value column, with any detail under.
fn line_list(id: &'static str, lines: &[Line], cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    v_flex().id(id).children(lines.iter().map(|line| {
        h_flex()
            .py_1()
            .gap_3()
            .items_start()
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .w(px(200.))
                    .flex_none()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(line.label),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .text_color(tone_colour(line.tone, cx))
                            .child(line.value.clone()),
                    )
                    .when_some(line.detail.clone(), |this, detail| {
                        this.child(quiet(detail, cx))
                    }),
            )
    }))
}

/// The trials side by side: one column per trial, one row per figure.
fn comparison_table(table: &Comparison, cx: &App) -> impl IntoElement {
    let theme = cx.theme().clone();
    let label_width = px(180.);
    let cell_width = px(200.);
    let head = h_flex()
        .gap_3()
        .py_1()
        .border_b_1()
        .border_color(theme.border)
        .child(div().w(label_width).flex_none())
        .children(table.columns.iter().map(|column| {
            v_flex()
                .w(cell_width)
                .flex_none()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(column.kind.heading()),
                )
                .child(
                    div()
                        .text_xs()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(column.id.clone()),
                )
        }));
    v_flex()
        .id("evaluation-trials")
        .overflow_x_scroll()
        .child(head)
        .children(table.rows.iter().map(|row| {
            h_flex()
                .gap_3()
                .py_1()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    div()
                        .w(label_width)
                        .flex_none()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(row.label.clone()),
                )
                .children(row.cells.iter().map(|cell| {
                    div()
                        .w(cell_width)
                        .flex_none()
                        .text_sm()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(tone_colour(cell.tone, cx))
                        .child(cell.text.clone())
                }))
        }))
}

/// Why a list or a check shows no rows, in words; `None` once found.
fn listing_note<T>(listing: &Listing<T>, not_open: &'static str, cx: &App) -> Option<AnyElement> {
    match listing {
        Listing::Found(_) => None,
        Listing::NotAllowed => Some(quiet(w::LIST_NOT_ALLOWED, cx).into_any_element()),
        Listing::NotOpen => Some(quiet(not_open, cx).into_any_element()),
        Listing::Unreadable => Some(warning(w::UNREADABLE, cx).into_any_element()),
    }
}

/// What the engine does not answer, listed so nobody looks for it here.
fn later(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    section(
        w::LATER,
        v_flex()
            .id("evaluation-later")
            .children(w::LATER_ITEMS.into_iter().map(|item| {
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

/// A read that did not find its record, in words.
fn not_found<T>(
    shown: &Shown<T>,
    unknown: &'static str,
    refused: &'static str,
    cx: &App,
) -> AnyElement {
    match shown {
        Shown::Idle | Shown::Found(_) => div().into_any_element(),
        Shown::BadId => warning(w::BAD_ID, cx).into_any_element(),
        Shown::Reading => quiet(w::READING, cx).into_any_element(),
        Shown::Unknown => quiet(unknown, cx).into_any_element(),
        Shown::NotAllowed => quiet(refused, cx).into_any_element(),
        Shown::NotOpen => quiet(w::NOT_OPEN, cx).into_any_element(),
        Shown::Unreadable => warning(w::UNREADABLE, cx).into_any_element(),
    }
}

impl EvaluationView {
    /// What shows when there is no session.
    fn empty_state(&self, state: LinkState, cx: &mut Context<'_, Self>) -> AnyElement {
        let (headline, detail) = match state {
            LinkState::NotRunning => (w::NOT_RUNNING, w::NOT_RUNNING_DETAIL),
            LinkState::SessionEnded => (w::SESSION_ENDED, w::SESSION_ENDED_DETAIL),
            _ => (w::NEEDS_ENGINE, w::NEEDS_ENGINE_DETAIL),
        };
        v_flex()
            .id("evaluation-empty")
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
                    Button::new("evaluation-open-system")
                        .small()
                        .primary()
                        .label(w::OPEN_SYSTEM)
                        .on_click(cx.listener(|this, _, _, cx| this.open_system(cx))),
                ),
            )
            .into_any_element()
    }

    /// The title, Refresh, when it was read and the two notes.
    fn header(&self, read_at: Option<IstDateTime>, cx: &mut Context<'_, Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let busy = self.reading.is_some()
            || self.listing.is_some()
            || self.run.task.is_some()
            || self.adoption.task.is_some();
        let mut actions = h_flex().gap_2().items_center().child(
            Button::new("evaluation-refresh")
                .small()
                .outline()
                .label(w::REFRESH)
                .disabled(busy)
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
        );
        if let Some(at) = read_at {
            actions = actions.child(quiet(w::read_at(&en_in::clock(at)), cx));
        }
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
            .child(quiet(w::ADOPT_ELSEWHERE, cx))
            .when(self.unreadable, |this| {
                this.child(warning(w::UNREADABLE, cx))
            })
            .into_any_element()
    }

    /// The box an id is typed in, with its Show button.
    fn id_box(&self, kind: Kind, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let (input, id, busy) = match kind {
            Kind::Run => (
                &self.run_box,
                "evaluation-show-run",
                self.run.task.is_some(),
            ),
            Kind::Adoption => (
                &self.adoption_box,
                "evaluation-show-adoption",
                self.adoption.task.is_some(),
            ),
        };
        h_flex()
            .gap_2()
            .items_center()
            .child(div().w(px(360.)).child(Input::new(input).small()))
            .child(
                Button::new(id)
                    .small()
                    .outline()
                    .label(w::SHOW)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_typed(kind, cx))),
            )
    }

    fn decision_model(&self, ping: Option<&Ping>, cx: &App) -> AnyElement {
        let body = match ping {
            Some(ping) => {
                let lines = evaluation::decision_model(ping);
                line_list("evaluation-decision-model", &lines, cx).into_any_element()
            }
            None => quiet(w::READING, cx).into_any_element(),
        };
        let live = match self.lists.as_ref().map(|l| &l.live) {
            None => quiet(w::READING, cx).into_any_element(),
            Some(Listing::Found(record)) => line_list(
                "evaluation-live-qualification",
                &evaluation::live_qualification(record),
                cx,
            )
            .into_any_element(),
            Some(other) => listing_note(other, w::LIVE_RECORD_NOT_OPEN, cx)
                .unwrap_or_else(|| div().into_any_element()),
        };
        section(
            w::DECISION_MODEL,
            v_flex()
                .gap_3()
                .child(body)
                .child(heading(w::LIVE_RECORD, cx))
                .child(live),
            cx,
        )
        .into_any_element()
    }

    /// A list's rows: what each is, its details and where it stands, with
    /// a Show button when the row can be read in full.
    fn rows(
        &self,
        id: &'static str,
        rows: &[Row],
        pick: Option<Kind>,
        cx: &mut Context<'_, Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let mut shown = Vec::with_capacity(rows.len());
        for (ix, row) in rows.iter().enumerate() {
            let mut line = h_flex()
                .py_1p5()
                .gap_3()
                .items_start()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_0p5()
                        .child(div().text_sm().child(row.title.clone()))
                        .children(row.details.iter().map(|d| quiet(d.clone(), cx))),
                )
                .child(
                    div()
                        .w(px(200.))
                        .flex_none()
                        .text_sm()
                        .text_color(tone_colour(row.tone, cx))
                        .child(row.status.clone()),
                );
            if let Some(kind) = pick {
                let picked = row.id.clone();
                line = line.child(
                    Button::new((id, ix))
                        .small()
                        .outline()
                        .label(w::SHOW_ROW)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.pick(kind, &picked, window, cx);
                        })),
                );
            }
            shown.push(line);
        }
        v_flex().id(id).children(shown).into_any_element()
    }

    /// The runs or the adoptions, newest first, with More while the engine
    /// holds more.
    fn list(&self, kind: Kind, cx: &mut Context<'_, Self>) -> AnyElement {
        let lists = self.lists.as_ref();
        let (title, rows_id, more_id, empty, not_open, listing) = match kind {
            Kind::Run => (
                w::RUNS,
                "evaluation-run-row",
                "evaluation-more-runs",
                w::NO_RUNS,
                w::NOT_OPEN,
                lists.map(|l| &l.runs),
            ),
            Kind::Adoption => (
                w::ADOPTIONS,
                "evaluation-adoption-row",
                "evaluation-more-adoptions",
                w::NO_ADOPTIONS,
                w::ADOPTIONS_NOT_OPEN,
                lists.map(|l| &l.adoptions),
            ),
        };
        let body = match listing {
            None => quiet(w::READING, cx).into_any_element(),
            Some(Listing::Found(paged)) if paged.rows.is_empty() => {
                quiet(empty, cx).into_any_element()
            }
            Some(Listing::Found(paged)) => {
                let mut footer = h_flex()
                    .gap_3()
                    .items_center()
                    .child(quiet(w::shown_of(paged.rows.len(), paged.total), cx));
                if paged.next.is_some() {
                    footer = footer.child(
                        Button::new(more_id)
                            .small()
                            .outline()
                            .label(w::MORE)
                            .disabled(paged.more.is_some())
                            .on_click(cx.listener(move |this, _, _, cx| this.read_more(kind, cx))),
                    );
                }
                v_flex()
                    .gap_2()
                    .child(quiet(w::PICK_TO_SHOW, cx))
                    .child(self.rows(rows_id, &paged.rows, Some(kind), cx))
                    .child(footer)
                    .when_some(paged.more_failed, |this, why| this.child(warning(why, cx)))
                    .into_any_element()
            }
            Some(other) => {
                listing_note(other, not_open, cx).unwrap_or_else(|| div().into_any_element())
            }
        };
        section(title, body, cx).into_any_element()
    }

    /// Each saved model and whether its ONNX copy and manifest are ready.
    fn model_files(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let body = match self.lists.as_ref().map(|l| &l.model_files) {
            None => quiet(w::READING, cx).into_any_element(),
            Some(Listing::Found((files, _))) if files.is_empty() => {
                quiet(w::NO_MODEL_FILES, cx).into_any_element()
            }
            Some(Listing::Found((files, total))) => {
                let rows: Vec<Row> = files.iter().map(evaluation::model_file_row).collect();
                let shown = files.len();
                v_flex()
                    .gap_2()
                    .child(line_list(
                        "evaluation-model-files-summary",
                        &[evaluation::model_files_summary(files, *total)],
                        cx,
                    ))
                    .child(self.rows("evaluation-model-file", &rows, None, cx))
                    .when(u64::try_from(shown).is_ok_and(|n| n < *total), |this| {
                        this.child(quiet(w::shown_of(shown, *total), cx))
                    })
                    .into_any_element()
            }
            Some(other) => {
                listing_note(other, w::NOT_OPEN, cx).unwrap_or_else(|| div().into_any_element())
            }
        };
        section(
            w::MODEL_FILES,
            v_flex()
                .gap_2()
                .child(quiet(w::MODEL_FILES_NOTE, cx))
                .child(body),
            cx,
        )
        .into_any_element()
    }

    /// The signal retraining attempts the engine holds.
    fn retraining(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let body = match self.lists.as_ref().map(|l| &l.retraining) {
            None => quiet(w::READING, cx).into_any_element(),
            Some(Listing::Found((rows, _))) if rows.is_empty() => {
                quiet(w::NO_RETRAINING, cx).into_any_element()
            }
            Some(Listing::Found((rows, total))) => {
                let shown = rows.len();
                v_flex()
                    .gap_2()
                    .child(self.rows("evaluation-retraining", rows, None, cx))
                    .when(u64::try_from(shown).is_ok_and(|n| n < *total), |this| {
                        this.child(quiet(w::shown_of(shown, *total), cx))
                    })
                    .into_any_element()
            }
            Some(other) => listing_note(other, w::RETRAINING_NOT_OPEN, cx)
                .unwrap_or_else(|| div().into_any_element()),
        };
        section(
            w::RETRAINING,
            v_flex()
                .gap_2()
                .child(quiet(w::RETRAINING_NOTE, cx))
                .child(body),
            cx,
        )
        .into_any_element()
    }

    fn model_run(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let result = match &self.run.shown {
            Shown::Found(reading) => {
                let lines = evaluation::run_lines(&reading.run);
                let table = evaluation::side_by_side(&reading.trials);
                let total = reading.run.trials.len();
                let asked = evaluation::trials_to_read(&reading.run).len();
                v_flex()
                    .gap_3()
                    .child(line_list("evaluation-run", &lines, cx))
                    .child(heading(w::SIDE_BY_SIDE, cx))
                    .child(if reading.trials.is_empty() {
                        quiet(w::NO_TRIALS, cx).into_any_element()
                    } else {
                        comparison_table(&table, cx).into_any_element()
                    })
                    .when(asked < total, |this| {
                        this.child(quiet(w::trials_shown(asked, total), cx))
                    })
                    .when(reading.unread > 0, |this| {
                        this.child(warning(w::trials_unread(reading.unread), cx))
                    })
                    .child(quiet(w::WALK_FORWARD_NOTE, cx))
                    .into_any_element()
            }
            shown => not_found(shown, w::NO_RUN, w::RUN_NOT_ALLOWED, cx),
        };
        section(
            w::MODEL_RUN,
            v_flex()
                .gap_2()
                .child(quiet(w::BY_ID, cx))
                .child(self.id_box(Kind::Run, cx))
                .child(result),
            cx,
        )
        .into_any_element()
    }

    fn adoption(&self, cx: &mut Context<'_, Self>) -> AnyElement {
        let result = match &self.adoption.shown {
            Shown::Found(adoption) => {
                let practice = evaluation::adopted_for_practice(adoption);
                let qualification = evaluation::qualification_lines(adoption);
                v_flex()
                    .gap_3()
                    .when_some(practice, |this, model| {
                        this.child(line_list(
                            "evaluation-adopted",
                            &[Line {
                                label: w::ADOPTED_FOR_PRACTICE,
                                value: model.to_owned(),
                                detail: None,
                                tone: Tone::Good,
                            }],
                            cx,
                        ))
                    })
                    .child(line_list(
                        "evaluation-adoption",
                        &evaluation::adoption_lines(adoption),
                        cx,
                    ))
                    .child(heading(w::QUALIFICATION, cx))
                    .child(if qualification.is_empty() {
                        quiet(w::NO_QUALIFICATION, cx).into_any_element()
                    } else {
                        line_list("evaluation-qualification", &qualification, cx).into_any_element()
                    })
                    .into_any_element()
            }
            Shown::NotOpen => quiet(w::ADOPTIONS_NOT_OPEN, cx).into_any_element(),
            shown => not_found(shown, w::NO_ADOPTION, w::ADOPTION_NOT_ALLOWED, cx),
        };
        section(
            w::ADOPTION,
            v_flex()
                .gap_2()
                .child(self.id_box(Kind::Adoption, cx))
                .child(result),
            cx,
        )
        .into_any_element()
    }
}

impl Focusable for EvaluationView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EvaluationView {
    /// The window's contents, which [`Render::render`] frames in Practice.
    fn content(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = *self.desk.read(cx).appearance.read(cx);
        let page = flinttrade_ui::colour::background(appearance.palette().page);
        let theme = cx.theme().clone();
        let link = self.link(cx);
        let state = link.read(cx).state();
        let reader = link.read(cx).reader();
        let root = v_flex()
            .id("evaluation")
            .key_context(EVALUATION_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseEvaluation, window, _| window.remove_window())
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
        let ping = self
            .ping
            .as_ref()
            .filter(|(g, _, _)| *g == reader.generation)
            .map(|(_, ping, at)| (ping.clone(), *at));
        let header = self.header(ping.as_ref().map(|(_, at)| *at), cx);
        let decision_model = self.decision_model(ping.as_ref().map(|(p, _)| p), cx);
        let runs = self.list(Kind::Run, cx);
        let run = self.model_run(cx);
        let adoptions = self.list(Kind::Adoption, cx);
        let adoption = self.adoption(cx);
        let model_files = self.model_files(cx);
        let retraining = self.retraining(cx);
        root.child(header).child(
            v_flex()
                .id("evaluation-body")
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_y_scroll()
                .p_4()
                .gap_6()
                .child(decision_model)
                .child(div().border_t_1().border_color(theme.border))
                .child(runs)
                .child(run)
                .child(div().border_t_1().border_color(theme.border))
                .child(adoptions)
                .child(adoption)
                .child(div().border_t_1().border_color(theme.border))
                .child(model_files)
                .child(div().border_t_1().border_color(theme.border))
                .child(retraining)
                .child(later(cx)),
        )
    }
}

impl Render for EvaluationView {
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
    fn a_failed_read_is_never_shown_as_found() {
        let shown: Shown<()> = Shown::of(Err(LinkError::NotRunning));
        assert!(matches!(shown, Shown::Unreadable));
        assert!(matches!(
            Shown::<()>::of(Ok(Lookup::Unknown)),
            Shown::Unknown
        ));
        assert!(matches!(
            Shown::<()>::of(Ok(Lookup::NotAllowed)),
            Shown::NotAllowed
        ));
        assert!(matches!(
            Shown::<()>::of(Ok(Lookup::NotOpen)),
            Shown::NotOpen
        ));
        assert!(matches!(Shown::of(Ok(Lookup::Found(7))), Shown::Found(7)));
    }

    #[::core::prelude::v1::test]
    fn forgetting_keeps_a_bad_id_said() {
        let mut by_id: ById<()> = ById::new();
        by_id.shown = Shown::BadId;
        by_id.forget();
        assert!(matches!(by_id.shown, Shown::BadId));
        by_id.shown = Shown::Found(());
        by_id.forget();
        assert!(matches!(by_id.shown, Shown::Idle));
    }

    fn row(id: &str) -> Row {
        Row {
            id: id.to_owned(),
            title: String::new(),
            details: Vec::new(),
            status: String::new(),
            tone: Tone::Plain,
        }
    }

    #[::core::prelude::v1::test]
    fn more_adds_the_next_page_and_stops_at_the_end() {
        let mut paged = Paged::first(PageRows {
            rows: vec![row("a"), row("b")],
            offset: 0,
            total: 4,
        });
        assert_eq!(paged.next, Some(2));
        paged.more_failed = Some(w::NOT_OPEN);
        // A record added meanwhile pushes "b" onto the next page as well.
        paged.absorb(PageRows {
            rows: vec![row("b"), row("c")],
            offset: 2,
            total: 5,
        });
        let ids: Vec<&str> = paged.rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        assert_eq!((paged.total, paged.next), (5, Some(4)));
        assert!(paged.more_failed.is_none());
        paged.absorb(PageRows {
            rows: vec![row("d")],
            offset: 4,
            total: 5,
        });
        assert_eq!(paged.next, None, "no More once the engine has given all");
    }

    #[::core::prelude::v1::test]
    fn a_refused_list_is_never_shown_as_found() {
        assert!(matches!(
            Listing::<()>::of(Listed::<()>::NotAllowed, |()| ()),
            Listing::NotAllowed
        ));
        assert!(matches!(
            Listing::<()>::of(Listed::<()>::NotOpen, |()| ()),
            Listing::NotOpen
        ));
        assert!(matches!(
            Listing::of(Listed::Found(3), |n: i32| n * 2),
            Listing::Found(6)
        ));
        let mut lists = Lists::unreadable(7);
        assert!(lists.paged(Kind::Run).is_none());
        assert!(lists.paged(Kind::Adoption).is_none());
    }
}
