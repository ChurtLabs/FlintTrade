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
//! Every word and figure comes from [`flinttrade_view::evaluation`]. The
//! window's contents are an NSH page ([`crate::screen_host`]) inside the
//! GPUI Kit window, which keeps its Practice frame and its Close shortcut;
//! the view keeps every read and the two id boxes' text, works out the
//! page, and a press on the page comes back here.

use flinttrade_core::ist::IstDateTime;
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{Field, Look, Page},
};
use flinttrade_view::en_in;
use flinttrade_view::engine::{
    Adoption, AdoptionPage, ExperimentPage, LiveQualification, ModelFile, Ping,
};
use flinttrade_view::evaluation::{self, Comparison, Row};
use flinttrade_view::system::{Line, Tone as StateTone};
use flinttrade_view::words::evaluation as w;
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        EngineLink, LinkState, POLL, Reader,
        client::{EvaluationLists, LinkError, Listed, Lookup, RunReading},
        now_ist,
    },
    page::{Builder, button, column, note, noted, state_tone},
    screen_host::{self, Mount, ScreenPanel},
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
    /// What is in the run id's box, and how many times the box was set.
    run_typed: String,
    run_reset: u64,
    /// What is in the adoption id's box, and how many times it was set.
    adoption_typed: String,
    adoption_reset: u64,
    run: ById<RunReading>,
    adoption: ById<Adoption>,
    /// The lists and checks, once read.
    lists: Option<Lists>,
    /// Their read on its way.
    listing: Option<Task<()>>,
    /// Its NSH surface, made on the first draw.
    mount: Option<Mount>,
    _subs: Vec<Subscription>,
}

impl EvaluationView {
    /// The window on the running desk. Reads the decision model's state at
    /// once when the engine link has a session, again every [`POLL`], and
    /// whenever the session changes.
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
            run_typed: String::new(),
            run_reset: 0,
            adoption_typed: String::new(),
            adoption_reset: 0,
            run: ById::new(),
            adoption: ById::new(),
            lists: None,
            listing: None,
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

    /// Shows a row picked in a list in full, as if its id were typed: the
    /// box takes the id.
    fn pick(&mut self, kind: Kind, id: &str, cx: &mut Context<'_, Self>) {
        match kind {
            Kind::Run => {
                id.clone_into(&mut self.run_typed);
                self.run_reset += 1;
            }
            Kind::Adoption => {
                id.clone_into(&mut self.adoption_typed);
                self.adoption_reset += 1;
            }
        }
        self.show_typed(kind, cx);
    }

    /// Reads the id typed in one of the boxes, when the engine could hold
    /// it.
    fn show_typed(&mut self, kind: Kind, cx: &mut Context<'_, Self>) {
        let typed = match kind {
            Kind::Run => &self.run_typed,
            Kind::Adoption => &self.adoption_typed,
        };
        let id = evaluation::valid_id(typed).map(str::to_owned);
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

/// What the window's buttons and cells press.
mod press {
    pub const OPEN_SYSTEM: &str = "open-system";
    pub const REFRESH: &str = "refresh";
    pub const SHOW_RUN: &str = "show-run";
    pub const SHOW_ADOPTION: &str = "show-adoption";
    pub const MORE_RUNS: &str = "more-runs";
    pub const MORE_ADOPTIONS: &str = "more-adoptions";
    pub const PICK_RUN: &str = "pick-run:";
    pub const PICK_ADOPTION: &str = "pick-adoption:";
}

/// The id boxes' blocks.
const RUN_BOX: &str = "run-box";
const ADOPTION_BOX: &str = "adoption-box";

/// Why a list or a check shows no rows, in words; nothing once found.
fn listing_note<T>(b: &mut Builder, id: &str, listing: &Listing<T>, not_open: &'static str) {
    match listing {
        Listing::Found(_) => {}
        Listing::NotAllowed => {
            b.quiet(id, w::LIST_NOT_ALLOWED);
        }
        Listing::NotOpen => {
            b.quiet(id, not_open);
        }
        Listing::Unreadable => {
            b.warning(id, w::UNREADABLE);
        }
    }
}

/// A read that did not find its record, in words.
fn not_found<T>(
    b: &mut Builder,
    id: &str,
    shown: &Shown<T>,
    unknown: &'static str,
    refused: &'static str,
) {
    match shown {
        Shown::Idle | Shown::Found(_) => {}
        Shown::BadId => {
            b.warning(id, w::BAD_ID);
        }
        Shown::Reading => {
            b.quiet(id, w::READING);
        }
        Shown::Unknown => {
            b.quiet(id, unknown);
        }
        Shown::NotAllowed => {
            b.quiet(id, refused);
        }
        Shown::NotOpen => {
            b.quiet(id, w::NOT_OPEN);
        }
        Shown::Unreadable => {
            b.warning(id, w::UNREADABLE);
        }
    }
}

/// A list's rows: what each is, its details and where it stands, with a
/// Show button when the row can be read in full (`pick`, the press's
/// prefix).
fn rows(b: &mut Builder, id: &str, rows: &[Row], pick: Option<&str>) {
    let cells = rows
        .iter()
        .map(|row| {
            let details = (!row.details.is_empty()).then(|| row.details.join(" · "));
            let mut cells = vec![
                noted(row.title.clone(), details, Tone::Plain),
                Cell::toned(row.status.clone(), state_tone(row.tone)),
            ];
            if let Some(prefix) = pick {
                cells.push(Cell::press(w::SHOW_ROW, format!("{prefix}{}", row.id)));
            }
            cells
        })
        .collect();
    let mut columns = vec![column("", 300.0, true), column("", 200.0, false)];
    if pick.is_some() {
        columns.push(column("", 80.0, false));
    }
    b.table(
        id,
        Table {
            columns,
            rows: cells,
        },
    );
}

/// The trials side by side: one column per trial, one row per figure.
fn comparison(table: &Comparison) -> Table {
    let mut columns = vec![column("", 180.0, false)];
    columns.extend(table.columns.iter().map(|c| Column {
        numbers: true,
        ..column(&format!("{} · {}", c.kind.heading(), c.id), 200.0, false)
    }));
    let rows = table
        .rows
        .iter()
        .map(|row| {
            std::iter::once(Cell::toned(row.label.clone(), Tone::Muted))
                .chain(
                    row.cells
                        .iter()
                        .map(|c| Cell::toned(c.text.clone(), state_tone(c.tone))),
                )
                .collect()
        })
        .collect();
    Table { columns, rows }
}

/// What the engine does not answer, listed so nobody looks for it here.
fn later(b: &mut Builder) {
    b.rule("later-rule").heading("later", w::LATER, None).table(
        "later-rows",
        Table {
            columns: vec![column("", 300.0, true)],
            rows: w::LATER_ITEMS
                .into_iter()
                .map(|i| vec![Cell::plain(i)])
                .collect(),
        },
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

impl EvaluationView {
    /// The title, Refresh, when it was read and the two notes.
    fn header(&self, b: &mut Builder, read_at: Option<IstDateTime>) {
        let busy = self.reading.is_some()
            || self.listing.is_some()
            || self.run.task.is_some()
            || self.adoption.task.is_some();
        let mut actions = vec![button(press::REFRESH, w::REFRESH, Look::Outline, busy)];
        if let Some(at) = read_at {
            actions.push(note(w::read_at(&en_in::clock(at)), Tone::Muted));
        }
        b.title("title", w::TITLE)
            .controls("actions", actions)
            .quiet("read-only", w::READ_ONLY_NOTE)
            .quiet("adopt-elsewhere", w::ADOPT_ELSEWHERE);
        if self.unreadable {
            b.warning("unreadable", w::UNREADABLE);
        }
    }

    /// The box an id is typed in, with its Show button.
    fn id_box(&self, b: &mut Builder, kind: Kind) {
        let (id, typed, reset, hint, show, busy) = match kind {
            Kind::Run => (
                RUN_BOX,
                &self.run_typed,
                self.run_reset,
                w::RUN_ID_HINT,
                press::SHOW_RUN,
                self.run.task.is_some(),
            ),
            Kind::Adoption => (
                ADOPTION_BOX,
                &self.adoption_typed,
                self.adoption_reset,
                w::ADOPTION_ID_HINT,
                press::SHOW_ADOPTION,
                self.adoption.task.is_some(),
            ),
        };
        b.field(
            id,
            Field {
                hint: hint.to_owned(),
                value: Some(typed.clone()),
                submit: Some(show.to_owned()),
                reset,
                width: Some(360.0),
                ..Field::default()
            },
        )
        .controls(
            &format!("{id}-show"),
            vec![button(show, w::SHOW, Look::Outline, busy)],
        );
    }

    fn decision_model(&self, b: &mut Builder, ping: Option<&Ping>) {
        b.heading("decision-model", w::DECISION_MODEL, None);
        match ping {
            Some(ping) => {
                b.line_list("decision-model-lines", &evaluation::decision_model(ping));
            }
            None => {
                b.quiet("decision-model-reading", w::READING);
            }
        }
        b.heading("live-record", w::LIVE_RECORD, None);
        match self.lists.as_ref().map(|l| &l.live) {
            None => {
                b.quiet("live-record-reading", w::READING);
            }
            Some(Listing::Found(record)) => {
                b.line_list("live-record-lines", &evaluation::live_qualification(record));
            }
            Some(other) => listing_note(b, "live-record-note", other, w::LIVE_RECORD_NOT_OPEN),
        }
    }

    /// The runs or the adoptions, newest first, with More while the engine
    /// holds more.
    fn list(&self, b: &mut Builder, kind: Kind) {
        let lists = self.lists.as_ref();
        let (id, title, more, pick, empty, not_open, listing) = match kind {
            Kind::Run => (
                "runs",
                w::RUNS,
                press::MORE_RUNS,
                press::PICK_RUN,
                w::NO_RUNS,
                w::NOT_OPEN,
                lists.map(|l| &l.runs),
            ),
            Kind::Adoption => (
                "adoptions",
                w::ADOPTIONS,
                press::MORE_ADOPTIONS,
                press::PICK_ADOPTION,
                w::NO_ADOPTIONS,
                w::ADOPTIONS_NOT_OPEN,
                lists.map(|l| &l.adoptions),
            ),
        };
        b.heading(id, title, None);
        match listing {
            None => {
                b.quiet(&format!("{id}-reading"), w::READING);
            }
            Some(Listing::Found(paged)) if paged.rows.is_empty() => {
                b.quiet(&format!("{id}-none"), empty);
            }
            Some(Listing::Found(paged)) => {
                b.quiet(&format!("{id}-pick"), w::PICK_TO_SHOW);
                rows(b, &format!("{id}-rows"), &paged.rows, Some(pick));
                let mut footer = vec![note(
                    w::shown_of(paged.rows.len(), paged.total),
                    Tone::Muted,
                )];
                if paged.next.is_some() {
                    footer.push(button(more, w::MORE, Look::Outline, paged.more.is_some()));
                }
                b.controls(&format!("{id}-footer"), footer);
                if let Some(why) = paged.more_failed {
                    b.warning(&format!("{id}-more-failed"), why);
                }
            }
            Some(other) => listing_note(b, &format!("{id}-note"), other, not_open),
        }
    }

    /// Each saved model and whether its ONNX copy and manifest are ready.
    fn model_files(&self, b: &mut Builder) {
        b.heading("model-files", w::MODEL_FILES, None)
            .quiet("model-files-note", w::MODEL_FILES_NOTE);
        match self.lists.as_ref().map(|l| &l.model_files) {
            None => {
                b.quiet("model-files-reading", w::READING);
            }
            Some(Listing::Found((files, _))) if files.is_empty() => {
                b.quiet("model-files-none", w::NO_MODEL_FILES);
            }
            Some(Listing::Found((files, total))) => {
                b.line_list(
                    "model-files-summary",
                    &[evaluation::model_files_summary(files, *total)],
                );
                let list: Vec<Row> = files.iter().map(evaluation::model_file_row).collect();
                rows(b, "model-files-rows", &list, None);
                if u64::try_from(files.len()).is_ok_and(|n| n < *total) {
                    b.quiet("model-files-shown", w::shown_of(files.len(), *total));
                }
            }
            Some(other) => listing_note(b, "model-files-refused", other, w::NOT_OPEN),
        }
    }

    /// The signal retraining attempts the engine holds.
    fn retraining(&self, b: &mut Builder) {
        b.heading("retraining", w::RETRAINING, None)
            .quiet("retraining-note", w::RETRAINING_NOTE);
        match self.lists.as_ref().map(|l| &l.retraining) {
            None => {
                b.quiet("retraining-reading", w::READING);
            }
            Some(Listing::Found((list, _))) if list.is_empty() => {
                b.quiet("retraining-none", w::NO_RETRAINING);
            }
            Some(Listing::Found((list, total))) => {
                rows(b, "retraining-rows", list, None);
                if u64::try_from(list.len()).is_ok_and(|n| n < *total) {
                    b.quiet("retraining-shown", w::shown_of(list.len(), *total));
                }
            }
            Some(other) => listing_note(b, "retraining-refused", other, w::RETRAINING_NOT_OPEN),
        }
    }

    fn model_run(&self, b: &mut Builder) {
        b.heading("model-run", w::MODEL_RUN, None)
            .quiet("model-run-by-id", w::BY_ID);
        self.id_box(b, Kind::Run);
        match &self.run.shown {
            Shown::Found(reading) => {
                b.line_list("run-lines", &evaluation::run_lines(&reading.run))
                    .heading("side-by-side", w::SIDE_BY_SIDE, None);
                if reading.trials.is_empty() {
                    b.quiet("trials-none", w::NO_TRIALS);
                } else {
                    b.table(
                        "trials",
                        comparison(&evaluation::side_by_side(&reading.trials)),
                    );
                }
                let total = reading.run.trials.len();
                let asked = evaluation::trials_to_read(&reading.run).len();
                if asked < total {
                    b.quiet("trials-shown", w::trials_shown(asked, total));
                }
                if reading.unread > 0 {
                    b.warning("trials-unread", w::trials_unread(reading.unread));
                }
                b.quiet("walk-forward", w::WALK_FORWARD_NOTE);
            }
            shown => not_found(b, "run-result", shown, w::NO_RUN, w::RUN_NOT_ALLOWED),
        }
    }

    fn adoption(&self, b: &mut Builder) {
        b.heading("adoption", w::ADOPTION, None);
        self.id_box(b, Kind::Adoption);
        match &self.adoption.shown {
            Shown::Found(adoption) => {
                if let Some(model) = evaluation::adopted_for_practice(adoption) {
                    b.line_list(
                        "adopted",
                        &[Line {
                            label: w::ADOPTED_FOR_PRACTICE,
                            value: model.to_owned(),
                            detail: None,
                            tone: StateTone::Good,
                        }],
                    );
                }
                b.line_list("adoption-lines", &evaluation::adoption_lines(adoption))
                    .heading("qualification", w::QUALIFICATION, None);
                let qualification = evaluation::qualification_lines(adoption);
                if qualification.is_empty() {
                    b.quiet("qualification-none", w::NO_QUALIFICATION);
                } else {
                    b.line_list("qualification-lines", &qualification);
                }
            }
            Shown::NotOpen => {
                b.quiet("adoption-result", w::ADOPTIONS_NOT_OPEN);
            }
            shown => not_found(
                b,
                "adoption-result",
                shown,
                w::NO_ADOPTION,
                w::ADOPTION_NOT_ALLOWED,
            ),
        }
    }

    /// The window's page: signed out, what is wrong; else every section.
    fn page(&self, cx: &App) -> Page {
        let link = self.link(cx);
        let Some(reader) = link.read(cx).reader() else {
            return signed_out(link.read(cx).state());
        };
        let ping = self
            .ping
            .as_ref()
            .filter(|(g, _, _)| *g == reader.generation);
        let mut b = Builder::window();
        self.header(&mut b, ping.map(|(_, _, at)| *at));
        b.rule("header-rule");
        self.decision_model(&mut b, ping.map(|(_, p, _)| p));
        b.rule("runs-rule");
        self.list(&mut b, Kind::Run);
        self.model_run(&mut b);
        b.rule("adoptions-rule");
        self.list(&mut b, Kind::Adoption);
        self.adoption(&mut b);
        b.rule("model-files-rule");
        self.model_files(&mut b);
        b.rule("retraining-rule");
        self.retraining(&mut b);
        later(&mut b);
        b.finish()
    }
}

impl ScreenPanel for EvaluationView {
    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(self.page(cx)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } if id == RUN_BOX => self.run_typed = text,
            Action::Field { id, text } if id == ADOPTION_BOX => self.adoption_typed = text,
            Action::Press { id } => {
                if let Some(run) = id.strip_prefix(press::PICK_RUN) {
                    self.pick(Kind::Run, run, cx);
                } else if let Some(adoption) = id.strip_prefix(press::PICK_ADOPTION) {
                    self.pick(Kind::Adoption, adoption, cx);
                } else {
                    match id.as_str() {
                        press::OPEN_SYSTEM => self.open_system(cx),
                        press::REFRESH => self.refresh(cx),
                        press::SHOW_RUN if self.run.task.is_none() => {
                            self.show_typed(Kind::Run, cx);
                        }
                        press::SHOW_ADOPTION if self.adoption.task.is_none() => {
                            self.show_typed(Kind::Adoption, cx);
                        }
                        press::MORE_RUNS => self.read_more(Kind::Run, cx),
                        press::MORE_ADOPTIONS => self.read_more(Kind::Adoption, cx),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

impl Focusable for EvaluationView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}

impl Render for EvaluationView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let appearance = self.desk.read(cx).appearance.clone();
        let theme = appearance.read(cx).look.theme;
        let look = crate::practice_frame::current(theme, cx);
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(self, &mut mount, &appearance, w::TITLE, window, cx);
        self.mount = mount;
        let content = div()
            .id("evaluation")
            .key_context(EVALUATION_CONTEXT)
            .track_focus(&self.focus)
            .on_action(|_: &CloseEvaluation, window, _| window.remove_window())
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
            tone: StateTone::Plain,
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

    use flinttrade_screens::tracking::page::Part;
    use flinttrade_view::evaluation::{Column as TrialColumn, ComparisonRow, TrialKind};

    fn find<'a>(page: &'a Page, id: &str) -> Option<&'a Part> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    #[::core::prelude::v1::test]
    fn signed_out_says_why_and_offers_the_system_section() {
        let page = signed_out(LinkState::SessionEnded);
        assert!(matches!(
            find(&page, "headline"),
            Some(Part::Heading { text, .. }) if text == w::SESSION_ENDED
        ));
        assert!(find(&page, "open-system").is_some());
    }

    #[::core::prelude::v1::test]
    fn a_listed_row_shows_by_its_id_and_other_lists_have_no_show() {
        let mut b = Builder::window();
        let mut first = row("run-7");
        first.details = vec!["2 trials".to_owned(), "Backtest".to_owned()];
        rows(&mut b, "runs-rows", &[first], Some(press::PICK_RUN));
        rows(&mut b, "files-rows", &[row("m1")], None);
        let page = b.finish();
        let Some(Part::Table { table }) = find(&page, "runs-rows") else {
            panic!("the runs");
        };
        assert_eq!(
            table.rows[0][0].note.as_deref(),
            Some("2 trials · Backtest")
        );
        assert_eq!(table.rows[0][2].text, w::SHOW_ROW);
        assert_eq!(table.rows[0][2].press.as_deref(), Some("pick-run:run-7"));
        let Some(Part::Table { table }) = find(&page, "files-rows") else {
            panic!("the files");
        };
        assert!(table.rows[0].iter().all(|c| c.press.is_none()));
        assert_eq!(table.columns.len(), 2);
    }

    #[::core::prelude::v1::test]
    fn the_trials_stand_side_by_side_with_a_column_each() {
        let table = Comparison {
            columns: vec![
                TrialColumn {
                    kind: TrialKind::Backtest,
                    id: "t1".to_owned(),
                },
                TrialColumn {
                    kind: TrialKind::ForwardTest,
                    id: "t2".to_owned(),
                },
            ],
            rows: vec![ComparisonRow {
                label: "Sharpe".to_owned(),
                cells: vec![
                    evaluation::Cell {
                        text: "1.20".to_owned(),
                        tone: StateTone::Good,
                    },
                    evaluation::Cell {
                        text: "0.40".to_owned(),
                        tone: StateTone::Warn,
                    },
                ],
            }],
        };
        let shown = comparison(&table);
        assert_eq!(shown.columns.len(), 3);
        assert!(shown.columns[1].title.ends_with("t1"));
        assert_eq!(shown.rows[0][0].text, "Sharpe");
        assert_eq!(shown.rows[0][2].tone, Tone::Warn);
    }

    #[::core::prelude::v1::test]
    fn a_bad_id_and_a_refusal_say_so() {
        let mut b = Builder::window();
        not_found::<()>(&mut b, "a", &Shown::BadId, w::NO_RUN, w::RUN_NOT_ALLOWED);
        not_found::<()>(
            &mut b,
            "b",
            &Shown::NotAllowed,
            w::NO_RUN,
            w::RUN_NOT_ALLOWED,
        );
        not_found::<()>(&mut b, "c", &Shown::Idle, w::NO_RUN, w::RUN_NOT_ALLOWED);
        let page = b.finish();
        assert!(matches!(
            find(&page, "a"),
            Some(Part::Text { text, tone: Tone::Warn, .. }) if text == w::BAD_ID
        ));
        assert!(matches!(
            find(&page, "b"),
            Some(Part::Text { text, .. }) if text == w::RUN_NOT_ALLOWED
        ));
        assert!(find(&page, "c").is_none());
    }
}
