//! The Strategies window's Running page: saved strategies at work on the
//! Practice account, each started, shown and stopped by the user's press.
//!
//! What is asked and what the answers mean is
//! [`flinttrade_desk_core::strategy_run`]. The engine runs them, with no way
//! to a Live account. A start and a stop are sent once: when the answer is
//! lost the page says so, and only the engine's list says what became of
//! it.

use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_desk_core::instrument::Instrument;
use flinttrade_desk_core::ready::before_start;
use flinttrade_desk_core::share_find;
use flinttrade_desk_core::strategy_run::{
    Asked, Traded, at_work, ended, indices, is_holding, on_screen, went_wrong, why,
};
use flinttrade_desk_core::underlying::INDICES;
use flinttrade_screens::tracking::{
    Action, Tone,
    board::{Cell, Column, Table},
    page::{Field, Look, NotedField},
};
use flinttrade_view::en_in;
use flinttrade_view::engine::{
    PriceShare, RunLeg, RunPosition, StartWarning, StrategyRun, StrategyRuns,
};
use flinttrade_view::system::{Line, Tone as Mark};
use flinttrade_view::words::{strategies as sw, strategy_run as w, strategy_test as tw};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        EngineLink, Reader,
        client::{BrokerRead, Kept, LinkError, Tested},
    },
    page::{Builder, button, column, noted, tab},
};

/// What the page's presses and boxes start with.
pub const PREFIX: &str = "run:";
/// Goes to the saved strategies: the window's own press.
pub const SAVED: &str = "part:saved";
/// How long after the last keystroke a share is looked up.
const TYPING_PAUSE: Duration = Duration::from_millis(250);
/// How often one at work is read, while the page shows.
const BEAT: Duration = Duration::from_secs(1);
/// The same when none is at work.
const SLOW_BEAT: Duration = Duration::from_secs(5);

/// What the page posts, after [`PREFIX`].
mod press {
    pub const ON_SCREEN: &str = "screen:";
    pub const INDEX: &str = "index:";
    pub const SHARE: &str = "share:";
    pub const FIND: &str = "find";
    pub const PRODUCT: &str = "product:";
    pub const MONEY: &str = "money";
    pub const START: &str = "start";
    pub const ANYWAY: &str = "start-anyway";
    pub const CANCEL: &str = "cancel";
    pub const SHOW: &str = "show:";
    pub const BACK: &str = "back";
    pub const STOP: &str = "stop";
    pub const STOP_CLOSE: &str = "stop-close";
}

/// The strategy to start, and what was filled in.
#[derive(Debug, Default)]
struct Form {
    id: i64,
    name: String,
    /// What the desk's charts and tickets show, first the index futures.
    on_screen: Vec<Traded>,
    found: Vec<PriceShare>,
    asked: Asked,
    /// What the engine says to know first.
    warned: Vec<StartWarning>,
    /// That it is a ready strategy that failed its test, or began as one.
    failed_test: Option<String>,
}

/// What the page knows of the engine's list.
#[derive(Debug, Default, PartialEq, Eq)]
enum List {
    #[default]
    Reading,
    Read(Vec<StrategyRun>),
    NotThere,
}

/// The page's state.
pub struct StrategyRunner {
    desk: Entity<Desk>,
    page: Shown,
    showing: bool,
    finding: Option<Task<()>>,
    /// What became of the form's strategy in its test, being looked up.
    knowing: Option<Task<()>>,
    /// The page's own reads, while it shows.
    follow: Option<Task<()>>,
    /// A start or a stop on its way: never dropped for another.
    act: Option<Task<()>>,
}

/// What it draws, apart from the desk so it can be tried without one.
#[derive(Debug, Default)]
struct Shown {
    form: Option<Form>,
    list: List,
    /// The one that is open.
    open: Option<u64>,
    detail: Option<StrategyRun>,
    /// Why the last press was not done.
    fault: Vec<String>,
    /// The last read was not answered.
    lost: bool,
    /// A start or a stop is on its way.
    busy: bool,
}

fn id(id: &str) -> String {
    format!("{PREFIX}{id}")
}

/// What a strategy can be started on without a search: what the desk's
/// tickets, chains and charts are on, and the index futures.
pub fn offered(desk: &Entity<Desk>, cx: &App) -> Vec<Traded> {
    let desk = desk.read(cx);
    let bus = desk.links.read(cx);
    let links: Vec<Instrument> = bus
        .links
        .all()
        .into_iter()
        .chain(bus.charted.all())
        .collect();
    let futures = INDICES.into_iter().map(Instrument::future);
    let market = desk.market.read(cx);
    market
        .live
        .book()
        .map(|book| on_screen(book, links.into_iter().chain(futures)))
        .unwrap_or_default()
}

impl StrategyRunner {
    /// The page on the running desk.
    pub fn new(desk: Entity<Desk>) -> Self {
        Self {
            desk,
            page: Shown::default(),
            showing: false,
            finding: None,
            knowing: None,
            follow: None,
            act: None,
        }
    }

    /// Shows the form that starts saved strategy `id`.
    pub fn open(&mut self, id: i64, name: String, cx: &mut Context<'_, Self>) {
        let on_screen = offered(&self.desk, cx);
        self.page.form = Some(Form {
            id,
            name,
            on_screen,
            ..Form::default()
        });
        self.page.fault.clear();
        self.know(id, cx);
        cx.notify();
    }

    /// Looks up whether saved strategy `id` is a ready one that failed its
    /// test.
    fn know(&mut self, id: i64, cx: &mut Context<'_, Self>) {
        self.knowing = None;
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let job = cx.background_executor().spawn(async move {
            let Ok(Tested::Told(all)) = reader.client.ready_strategies(&reader.session) else {
                return None;
            };
            let Ok(Kept::Done(saved)) = reader.client.strategy_file(&reader.session, id, None)
            else {
                return None;
            };
            before_start(&all, &saved.strategy)
        });
        self.knowing = Some(cx.spawn(async move |this, cx| {
            let said = job.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.page.form.as_mut().filter(|form| form.id == id) {
                    form.failed_test = said;
                }
                cx.notify();
            });
        }));
    }

    /// Back to the list, from the form or the one that is open.
    pub fn home(&mut self) {
        self.page.press(press::CANCEL);
        self.page.press(press::BACK);
    }

    /// The page came up or went away: it reads the engine only while it
    /// shows.
    pub fn show(&mut self, showing: bool, cx: &mut Context<'_, Self>) {
        if showing && !self.showing {
            self.read(cx);
        } else if !showing {
            self.follow = None;
        }
        self.showing = showing;
    }

    /// The session changed: what was read was another's.
    pub fn session_changed(&mut self, cx: &mut Context<'_, Self>) {
        self.page.list = List::default();
        self.page.detail = None;
        self.page.open = None;
        self.page.lost = false;
        self.follow = None;
        if self.showing {
            self.read(cx);
        }
    }

    fn link(&self, cx: &App) -> Entity<EngineLink> {
        self.desk.read(cx).engine.clone()
    }

    fn reader(&self, cx: &App) -> Option<Reader> {
        self.link(cx).read(cx).reader()
    }

    fn failed(&self, generation: u64, error: &LinkError, cx: &mut Context<'_, Self>) {
        self.link(cx)
            .update(cx, |link, cx| link.read_failed(generation, error, cx));
    }

    /// Reads the list and the one that is open, now and then again.
    fn read(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let generation = reader.generation;
        self.follow = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(open) = this.update(cx, |this, _| this.page.open) else {
                    return;
                };
                let reader = reader.clone();
                let (list, detail) = cx
                    .background_executor()
                    .spawn(async move {
                        let list = reader.client.strategy_runs(&reader.session);
                        let detail = open.map(|id| reader.client.strategy_run(&reader.session, id));
                        (list, detail)
                    })
                    .await;
                let going = this.update(cx, |this, cx| {
                    if let Err(error) = &list
                        && !this.page.lost
                    {
                        this.failed(generation, error, cx);
                    }
                    this.page.take(list, open, detail);
                    cx.notify();
                    this.page.going()
                });
                let Ok(going) = going else { return };
                cx.background_executor()
                    .timer(if going { BEAT } else { SLOW_BEAT })
                    .await;
            }
        }));
    }

    fn find(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        self.finding = None;
        let Some(form) = &mut self.page.form else {
            return;
        };
        let Some(text) = share_find::query(text) else {
            form.found.clear();
            return;
        };
        let Some(reader) = self.reader(cx) else {
            return;
        };
        self.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let answer = cx
                .background_executor()
                .spawn(async move { reader.client.find_shares(&reader.session, &text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = &mut this.page.form {
                    form.found = match answer {
                        Ok(BrokerRead::Read(shares)) => shares
                            .shares
                            .into_iter()
                            .take(share_find::MOST_FOUND)
                            .collect(),
                        _ => Vec::new(),
                    };
                }
                cx.notify();
            });
        }));
    }

    /// Sends the form's start, once.
    fn start(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(form), Some(reader)) = (&self.page.form, self.reader(cx)) else {
            return;
        };
        if self.act.is_some() {
            return;
        }
        let body = match form.asked.body(form.id) {
            Ok(body) => body,
            Err(words) => {
                self.page.fault = vec![words.to_owned()];
                return;
            }
        };
        self.send(
            reader,
            true,
            move |reader| reader.client.start_strategy_run(&reader.session, &body),
            cx,
        );
    }

    /// Stops the one that is open, once.
    fn stop(&mut self, close: bool, cx: &mut Context<'_, Self>) {
        let (Some(run), Some(reader)) = (self.page.open, self.reader(cx)) else {
            return;
        };
        if self.act.is_some() {
            return;
        }
        self.send(
            reader,
            false,
            move |reader| reader.client.stop_strategy_run(&reader.session, run, close),
            cx,
        );
    }

    fn send(
        &mut self,
        reader: Reader,
        starting: bool,
        press: impl FnOnce(&Reader) -> Result<Tested<StrategyRun>, LinkError> + Send + 'static,
        cx: &mut Context<'_, Self>,
    ) {
        self.page.fault.clear();
        self.page.busy = true;
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { press(&reader) });
        self.act = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.act = None;
                if let Err(error) = &answer {
                    this.failed(generation, error, cx);
                }
                this.page.answered(answer, starting);
                // What it became, straight away.
                if this.showing {
                    this.read(cx);
                }
                cx.notify();
            });
        }));
    }

    /// Takes a press or typing, its id without [`PREFIX`].
    pub fn act(&mut self, action: Action, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } => {
                self.page.fault.clear();
                match id.as_str() {
                    press::FIND => self.find(&text, cx),
                    press::MONEY => {
                        if let Some(form) = &mut self.page.form {
                            form.asked.money = text;
                        }
                    }
                    _ => {}
                }
            }
            Action::Press { id } => match id.as_str() {
                press::START | press::ANYWAY => {
                    if let Some(form) = &mut self.page.form {
                        form.read(id == press::ANYWAY);
                    }
                    self.start(cx);
                }
                press::STOP => self.stop(false, cx),
                press::STOP_CLOSE => self.stop(true, cx),
                id => {
                    if self.page.press(id) {
                        self.read(cx);
                    }
                }
            },
            _ => {}
        }
        cx.notify();
    }

    /// The page. The caller has said that a session is needed when there is
    /// none.
    pub fn page(&self, b: &mut Builder) {
        self.page.draw(b);
    }
}

impl Shown {
    /// Whether any is at work.
    fn going(&self) -> bool {
        matches!(&self.list, List::Read(runs) if runs.iter().any(at_work))
    }

    /// Takes one round of reads: the list, and the one that was open.
    fn take(
        &mut self,
        list: Result<Tested<StrategyRuns>, LinkError>,
        open: Option<u64>,
        detail: Option<Result<Tested<StrategyRun>, LinkError>>,
    ) {
        self.lost = false;
        match list {
            Ok(Tested::Told(list)) => self.list = List::Read(list.runs),
            Ok(Tested::NotThere) => self.list = List::NotThere,
            // What was read last stays, said to be old.
            Ok(Tested::Refused(_)) | Err(_) => self.lost = true,
        }
        if open != self.open {
            return;
        }
        match detail {
            Some(Ok(Tested::Told(run))) => self.detail = Some(run),
            Some(Ok(Tested::Refused(refusal))) => {
                self.fault = why(&refusal);
                self.open = None;
                self.detail = None;
            }
            Some(_) => self.lost = true,
            None => {}
        }
    }

    /// Takes the answer to a start, or to a stop.
    fn answered(&mut self, answer: Result<Tested<StrategyRun>, LinkError>, starting: bool) {
        self.busy = false;
        let unknown = if starting {
            w::START_UNKNOWN
        } else {
            w::STOP_UNKNOWN
        };
        self.fault = match answer {
            Ok(Tested::Told(run)) => {
                self.form = None;
                self.open = Some(run.id);
                self.detail = Some(run);
                return;
            }
            Ok(Tested::Refused(refusal)) => {
                if let Some(form) = &mut self.form
                    && !refusal.warnings.is_empty()
                {
                    form.warned = refusal.warnings;
                    return;
                }
                why(&refusal)
            }
            Ok(Tested::NotThere) => vec![w::NOT_THERE.to_owned()],
            Err(LinkError::NotRunning | LinkError::SessionEnded) => vec![tw::LOST.to_owned()],
            Err(_) => {
                // It may have started: the list tells, not the form.
                self.form = None;
                vec![unknown.to_owned()]
            }
        };
    }

    /// Takes a press that sends nothing. Whether the engine is to be read.
    fn press(&mut self, id: &str) -> bool {
        self.fault.clear();
        if let Some(code) = id.strip_prefix(press::ON_SCREEN) {
            if let Some(form) = &mut self.form
                && let Some(traded) = form.on_screen.iter().find(|t| t.symbol == code)
            {
                form.asked.trade(traded.clone());
                form.warned.clear();
            }
        } else if let Some(code) = id.strip_prefix(press::INDEX) {
            if let Some(form) = &mut self.form
                && let Some(index) = indices().into_iter().find(|t| t.symbol == code)
            {
                form.asked.trade(index);
                form.warned.clear();
            }
        } else if let Some(at) = id.strip_prefix(press::SHARE) {
            if let Some(form) = &mut self.form
                && let Some(share) = at.parse::<usize>().ok().and_then(|at| form.found.get(at))
            {
                form.asked.trade(Traded {
                    exchange: share.exchange.clone(),
                    symbol: share.symbol.clone(),
                });
                form.warned.clear();
            }
        } else if let Some(code) = id.strip_prefix(press::PRODUCT) {
            if let Some(form) = &mut self.form {
                form.asked.hold(code);
                form.warned.clear();
            }
        } else if let Some(run) = id.strip_prefix(press::SHOW) {
            self.open = run.parse().ok();
            self.detail = None;
            return true;
        } else if id == press::CANCEL {
            self.form = None;
        } else if id == press::BACK {
            self.open = None;
            self.detail = None;
        }
        false
    }

    fn draw(&self, b: &mut Builder) {
        match (&self.form, self.open, &self.detail) {
            (Some(form), ..) => form.draw(b, &self.fault, self.busy),
            (None, Some(_), Some(run)) => {
                b.place("running-one");
                self.one(b, run);
            }
            _ => {
                b.place("running").title("title", w::TITLE);
                faults(b, &self.fault);
                self.list(b);
            }
        }
    }

    fn list(&self, b: &mut Builder) {
        if self.lost {
            b.warning("lost", w::LOST);
        }
        match &self.list {
            List::Reading => {
                b.quiet("reading", sw::READING);
            }
            List::NotThere => {
                b.warning("not-there", w::NOT_THERE);
            }
            List::Read(runs) if runs.is_empty() => {
                b.empty("none", w::NONE, w::NONE_DETAIL).controls(
                    "go-saved",
                    vec![button(SAVED, w::OPEN_SAVED, Look::Primary, false)],
                );
            }
            List::Read(runs) => {
                b.table("runs", table(runs))
                    .quiet("list-detail", w::LIST_DETAIL);
            }
        }
    }

    fn one(&self, b: &mut Builder, run: &StrategyRun) {
        let working = at_work(run);
        b.controls(
            "back",
            vec![button(&id(press::BACK), w::BACK, Look::Ghost, false)],
        )
        .title("title", &run.name)
        .quiet("trades", trades(run));
        if self.lost {
            b.warning("lost", w::LOST);
        }
        faults(b, &self.fault);
        for (i, words) in ended(run).into_iter().enumerate() {
            b.warning(&format!("ended-{i}"), words);
        }
        if let Some(problem) = run.problem.as_deref().filter(|_| working) {
            b.warning("problem", w::problem(problem));
        }
        b.tiles("figures", &figures(run));
        if working {
            let mut stops = Vec::new();
            if self.busy {
                stops.push(button(&id(press::STOP), w::STOPPING, Look::Outline, true));
            } else {
                if is_holding(run) {
                    stops.push(button(
                        &id(press::STOP_CLOSE),
                        w::STOP_CLOSE,
                        Look::Primary,
                        false,
                    ));
                }
                stops.push(button(&id(press::STOP), w::STOP, Look::Outline, false));
            }
            b.controls("stop", stops);
            if is_holding(run) {
                b.quiet("stop-detail", w::STOP_DETAIL);
            }
        } else if is_holding(run) {
            b.warning("left-open", w::LEFT_OPEN);
        }
        if let Some(held) = run.legs.as_ref().filter(|legs| !legs.is_empty()) {
            b.heading("legs", w::LEGS, None)
                .table("legs-table", legs(held));
        }
        b.heading("orders", w::ORDERS, None);
        if run.orders.is_empty() {
            b.quiet("no-orders", w::NO_ORDERS);
        } else {
            b.table("orders-table", orders(run));
        }
    }
}

impl Form {
    /// Takes what is warned of as read, or asks for it again.
    fn read(&mut self, is_read: bool) {
        if is_read {
            let codes = self.warned.iter().map(|warning| warning.code.clone());
            self.asked.understood.extend(codes);
        } else {
            self.asked.understood.clear();
        }
        self.warned.clear();
    }

    fn products(&self, b: &mut Builder, traded: &Traded) {
        let chosen = self.asked.product;
        let offered = traded
            .products()
            .map(|(code, words)| (code, words, chosen == Some(code)));
        let choices = std::iter::once(("", w::PRODUCT_OWN, chosen.is_none())).chain(offered);
        b.heading("product", w::PRODUCT, None)
            .controls(
                "products",
                choices
                    .map(|(code, words, on)| {
                        tab(&id(&format!("{}{code}", press::PRODUCT)), words, on)
                    })
                    .collect(),
            )
            .quiet("product-detail", traded.products_detail());
    }

    fn warnings(&self, b: &mut Builder) {
        b.heading("before", w::BEFORE, None);
        for (i, warning) in self.warned.iter().enumerate() {
            let held = warning
                .side
                .zip(warning.units)
                .map(|(side, held)| w::holds(side, &units(held)))
                .unwrap_or_default();
            b.warning(&format!("before-{i}"), w::warning(&warning.code, &held));
        }
    }

    fn draw(&self, b: &mut Builder, fault: &[String], busy: bool) {
        let chosen = self.asked.traded.as_ref();
        b.place("start-one")
            .title("title", &w::start(&self.name))
            .text("practice-only", w::PRACTICE_ONLY, Tone::Plain)
            .heading("trades", tw::TRADES, None);
        let mut offered: Vec<_> = self
            .on_screen
            .iter()
            .map(|t| {
                tab(
                    &id(&format!("{}{}", press::ON_SCREEN, t.symbol)),
                    &t.symbol,
                    chosen == Some(t),
                )
            })
            .collect();
        let indices = indices();
        if let Some(share) = chosen.filter(|t| !self.on_screen.contains(t) && !indices.contains(t))
        {
            offered.push(tab(&id("chosen"), &share.symbol, true));
        }
        if !offered.is_empty() {
            b.controls("on-screen", offered);
        }
        b.field(
            &id(press::FIND),
            Field {
                hint: w::FIND.to_owned(),
                width: Some(420.0),
                ..Field::default()
            },
        );
        if !self.found.is_empty() {
            let shares = self.found.iter().enumerate().map(|(i, share)| {
                tab(
                    &id(&format!("{}{i}", press::SHARE)),
                    &format!("{} {}", share.symbol, share.exchange),
                    chosen
                        .is_some_and(|t| t.symbol == share.symbol && t.exchange == share.exchange),
                )
            });
            b.controls("found", shares.collect());
        }
        b.quiet("contract-detail", w::CONTRACT_DETAIL);
        let indices = indices.iter().map(|index| {
            tab(
                &id(&format!("{}{}", press::INDEX, index.symbol)),
                &index.symbol,
                chosen == Some(index),
            )
        });
        b.controls("indices", indices.collect())
            .quiet("index-detail", w::INDEX_DETAIL);
        if let Some(traded) = chosen {
            self.products(b, traded);
        }
        b.pair(
            "money-row",
            vec![NotedField {
                id: id(press::MONEY),
                field: Field {
                    label: Some(w::MONEY.to_owned()),
                    numeric: true,
                    width: Some(260.0),
                    ..Field::default()
                },
                note: Some(w::MONEY_DETAIL.to_owned()),
            }],
        )
        .warning("while-open", w::WHILE_OPEN)
        .quiet("checked", w::CHECKED);
        if let Some(said) = &self.failed_test {
            b.warning("failed-test", said);
        }
        faults(b, fault);
        let start = button(
            &id(press::START),
            if busy { w::STARTING } else { w::START },
            Look::Primary,
            busy,
        );
        if self.warned.is_empty() {
            let cancel = button(&id(press::CANCEL), w::CANCEL, Look::Ghost, busy);
            b.controls("go", vec![start, cancel]);
            return;
        }
        self.warnings(b);
        // Not where Start was: a second press there must not start it.
        b.controls(
            "go-anyway",
            vec![
                button(&id(press::CANCEL), w::CANCEL, Look::Outline, false),
                button(&id(press::ANYWAY), w::START_ANYWAY, Look::Outline, false),
            ],
        );
    }
}

fn faults(b: &mut Builder, fault: &[String]) {
    for (i, words) in fault.iter().enumerate() {
        b.small(&format!("fault-{i}"), words, Tone::Bad);
    }
}

/// What one trades: `ITC NSE, MIS`.
fn trades(run: &StrategyRun) -> String {
    format!("{} {}, {}", run.symbol, run.exchange, run.product)
}

fn price(value: Decimal) -> String {
    en_in::number(value, value.normalize().scale().max(2))
}

pub fn units(value: Decimal) -> String {
    en_in::number(value, value.normalize().scale())
}

pub const fn sign(value: Decimal) -> Tone {
    if value.is_zero() {
        Tone::Plain
    } else if value.is_sign_negative() {
        Tone::Bad
    } else {
        Tone::Good
    }
}

fn state_tone(run: &StrategyRun) -> Tone {
    use flinttrade_view::engine::AtWork;
    match run.state {
        AtWork::Preparing => Tone::Muted,
        AtWork::Running if run.problem.is_some() || w::last_refused(run) => Tone::Warn,
        AtWork::Running => Tone::Good,
        AtWork::Stopped => Tone::Plain,
        AtWork::Failed => Tone::Bad,
    }
}

fn holds(held: &RunPosition) -> (String, String) {
    (
        w::holds(held.side, &units(held.units)),
        w::at(&price(held.average_price)),
    )
}

/// What one holds, and at what price when it is one thing.
fn held(run: &StrategyRun) -> Option<(String, Option<String>)> {
    if let Some(held) = &run.position {
        let (held, at) = holds(held);
        return Some((held, Some(at)));
    }
    let legs = run.legs.as_ref().filter(|legs| !legs.is_empty())?;
    Some((w::options(legs.len()), None))
}

fn legs(held: &[RunLeg]) -> Table {
    Table {
        columns: vec![
            column(w::COL_OPTION, 230.0, true),
            column(w::COL_HOLDS, 160.0, false),
            column(w::COL_ENTERED, 160.0, false),
        ],
        rows: held
            .iter()
            .map(|leg| {
                let (held, at) = holds(&leg.held);
                vec![Cell::plain(&leg.symbol), Cell::plain(held), Cell::plain(at)]
            })
            .collect(),
    }
}

fn figures(run: &StrategyRun) -> Vec<Line> {
    let line = |label, value: String, tone, detail| Line {
        label,
        value,
        tone,
        detail,
    };
    let mark = |tone| match tone {
        Tone::Good => Mark::Good,
        Tone::Warn => Mark::Warn,
        Tone::Bad => Mark::Bad,
        _ => Mark::Plain,
    };
    let (held, average) = held(run).unwrap_or_else(|| (w::NOTHING.to_owned(), None));
    vec![
        line(
            w::COL_STATE,
            w::state(run).to_owned(),
            mark(state_tone(run)),
            w::waiting(run.waiting_entries).filter(|_| at_work(run)),
        ),
        line(w::COL_HOLDS, held, Mark::Plain, average),
        line(
            w::PRICE,
            run.price.map_or_else(|| w::NO_PRICE.to_owned(), price),
            Mark::Plain,
            None,
        ),
        line(
            w::COL_PROFIT,
            run.profit
                .map_or_else(|| w::NOT_KNOWN.to_owned(), |p| en_in::signed(p, 2)),
            run.profit.map_or(Mark::Plain, |p| mark(sign(p))),
            None,
        ),
        line(
            w::LAST_CANDLE,
            run.last_candle
                .map_or_else(|| w::NO_CANDLE.to_owned(), |at| en_in::time_hm(at.time())),
            Mark::Plain,
            run.last_candle.map(|at| en_in::date(at.date())),
        ),
    ]
}

fn table(runs: &[StrategyRun]) -> Table {
    Table {
        columns: vec![
            column(w::COL_NAME, 180.0, true),
            column(w::COL_TRADES, 200.0, false),
            column(w::COL_STATE, 190.0, false),
            column(w::COL_HOLDS, 130.0, false),
            Column {
                numbers: true,
                end: true,
                ..column(w::COL_PROFIT, 160.0, false)
            },
            Column {
                end: true,
                ..column("", 70.0, false)
            },
        ],
        rows: runs
            .iter()
            .map(|run| {
                vec![
                    noted(
                        run.name.clone(),
                        Some(en_in::date_time(run.started)),
                        Tone::Plain,
                    ),
                    noted(
                        run.symbol.clone(),
                        Some(format!("{}, {}", run.exchange, run.product)),
                        Tone::Plain,
                    ),
                    Cell::toned(w::state(run), state_tone(run)),
                    held(run).map_or_else(
                        || Cell::toned(w::NOTHING, Tone::Muted),
                        |(held, at)| noted(held, at, Tone::Plain),
                    ),
                    run.profit
                        .map_or_else(Cell::default, |p| Cell::toned(en_in::signed(p, 2), sign(p))),
                    Cell {
                        text: w::SHOW.to_owned(),
                        press: Some(id(&format!("{}{}", press::SHOW, run.id))),
                        ..Cell::default()
                    },
                ]
            })
            .collect(),
    }
}

fn orders(run: &StrategyRun) -> Table {
    Table {
        columns: vec![
            column(w::COL_TIME, 90.0, false),
            column(w::COL_WHAT, 230.0, false),
            column(w::COL_WHY, 300.0, true),
        ],
        rows: run
            .orders
            .iter()
            .map(|order| {
                let what = w::did(
                    order,
                    &order.units.map(units).unwrap_or_default(),
                    &order.price.map(price).unwrap_or_default(),
                );
                vec![
                    Cell::toned(en_in::time(order.at.time()), Tone::Muted),
                    noted(
                        what,
                        order.symbol.clone(),
                        if went_wrong(order) {
                            Tone::Warn
                        } else {
                            Tone::Plain
                        },
                    ),
                    Cell::toned(w::because(order), Tone::Muted),
                ]
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::{Control, Page, Part};
    use flinttrade_view::engine::TestRefusal;

    const HELD: &str = r#","position":{"side":"buy","units":"3","average_price":"410.5","since":"2026-12-30T10:05:00+05:30"},"profit":"-12.5""#;

    fn run(id: u64, state: &str, more: &str) -> StrategyRun {
        serde_json::from_str(&format!(
            r#"{{"id":{id},"strategy":3,"name":"Cross","exchange":"NSE","symbol":"ITC","product":"MIS","started":"2026-12-30T10:00:00+05:30","state":"{state}","waiting_entries":0{more}}}"#
        ))
        .expect("reads")
    }

    fn drawn(shown: &Shown) -> (Page, String) {
        let mut b = Builder::window();
        shown.draw(&mut b);
        let page = b.finish();
        let text = serde_json::to_string(&page).expect("json");
        (page, text)
    }

    fn buttons(page: &Page) -> Vec<String> {
        page.blocks
            .iter()
            .filter_map(|b| match &b.part {
                Part::Controls { controls } => Some(controls),
                _ => None,
            })
            .flatten()
            .filter_map(|c| match c {
                Control::Button { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    }

    fn form() -> Shown {
        Shown {
            form: Some(Form {
                id: 3,
                name: "Cross".into(),
                on_screen: vec![Traded {
                    exchange: "NFO".into(),
                    symbol: "NIFTY29DEC26FUT".into(),
                }],
                ..Form::default()
            }),
            ..Shown::default()
        }
    }

    #[::core::prelude::v1::test]
    fn the_form_says_it_is_practice_and_what_ends_with_the_app() {
        let mut shown = form();
        let (page, text) = drawn(&shown);
        for words in [w::PRACTICE_ONLY, w::WHILE_OPEN, w::CHECKED] {
            assert!(text.contains(words), "{words}");
        }
        assert_eq!(buttons(&page), ["run:start", "run:cancel"]);
        // Nothing is chosen for the person.
        assert_eq!(
            shown.form.as_ref().and_then(|f| f.asked.traded.clone()),
            None
        );
        assert!(!shown.press("screen:NIFTY29DEC26FUT"));
        let form = shown.form.expect("the form");
        assert_eq!(form.asked.traded, Some(form.on_screen[0].clone()));
    }

    #[::core::prelude::v1::test]
    fn one_that_holds_can_be_stopped_with_or_without_closing() {
        let mut shown = Shown {
            open: Some(1),
            detail: Some(run(1, "running", HELD)),
            ..Shown::default()
        };
        let (page, text) = drawn(&shown);
        assert_eq!(buttons(&page), ["run:back", "run:stop-close", "run:stop"]);
        assert!(text.contains(w::STOP_DETAIL) && text.contains("3 bought"));
        // With nothing in hand there is nothing to close.
        shown.detail = Some(run(1, "running", ""));
        assert_eq!(buttons(&drawn(&shown).0), ["run:back", "run:stop"]);
        // Over, it can't be stopped again, and what it left is said.
        shown.detail = Some(run(
            1,
            "stopped",
            &format!(r#","reason":"kill_switch"{HELD}"#),
        ));
        let (page, text) = drawn(&shown);
        assert_eq!(buttons(&page), ["run:back"]);
        assert!(text.contains(w::LEFT_OPEN) && text.contains(w::ended("kill_switch")));
    }

    #[::core::prelude::v1::test]
    fn options_it_picked_are_shown_each_and_can_be_closed() {
        let legs = r#","legs":[{"symbol":"NIFTY29DEC2626000CE","side":"sell","units":"65","average_price":"120","since":"2026-12-30T10:05:00+05:30"},{"symbol":"NIFTY29DEC2626000PE","side":"sell","units":"65","average_price":"95.5","since":"2026-12-30T10:05:00+05:30"}],"orders":[{"at":"2026-12-30T10:05:00+05:30","state":"filled","side":"sell","units":"65","price":"120","reason":"entry","symbol":"NIFTY29DEC2626000CE"}]"#;
        let shown = Shown {
            open: Some(1),
            detail: Some(run(1, "running", legs)),
            ..Shown::default()
        };
        let (page, text) = drawn(&shown);
        assert_eq!(buttons(&page), ["run:back", "run:stop-close", "run:stop"]);
        for words in ["2 options", "NIFTY29DEC2626000PE", "at 95.50", "65 sold"] {
            assert!(text.contains(words), "{words}");
        }
    }

    #[::core::prelude::v1::test]
    fn an_index_is_offered_for_a_strategy_that_picks_its_options() {
        let mut shown = form();
        assert!(drawn(&shown).1.contains(w::INDEX_DETAIL));
        shown.press("index:SENSEX");
        let asked = shown.form.as_ref().expect("the form").asked.traded.clone();
        assert_eq!(asked.expect("an index").exchange, "BSE_INDEX");
        assert!(drawn(&shown).1.contains(w::CARRY));
    }

    #[::core::prelude::v1::test]
    fn a_start_with_no_answer_is_never_called_started_or_not() {
        let mut shown = form();
        shown.answered(Err(LinkError::Unreadable("cut off".into())), true);
        assert!(shown.form.is_none());
        assert!(drawn(&shown).1.contains(w::START_UNKNOWN));
        // Nothing answered at all: nothing started, and the form stays.
        let mut shown = form();
        shown.answered(Err(LinkError::NotRunning), true);
        assert!(shown.form.is_some());
        assert!(drawn(&shown).1.contains(tw::LOST));
    }

    #[::core::prelude::v1::test]
    fn a_refused_start_keeps_the_form_and_says_why() {
        let mut shown = form();
        let refusal: TestRefusal =
            serde_json::from_str(r#"{"error":"kill_switch_active"}"#).expect("reads");
        shown.answered(Ok(Tested::Refused(refusal)), true);
        assert!(shown.form.is_some() && !shown.busy);
        assert!(drawn(&shown).1.contains(w::refused("kill_switch_active")));
    }

    #[::core::prelude::v1::test]
    fn what_to_know_first_is_shown_and_started_only_when_read() {
        let mut shown = form();
        shown.press("screen:NIFTY29DEC26FUT");
        let refusal = || -> TestRefusal {
            serde_json::from_str(
                r#"{"error":"start_warnings","warnings":[{"code":"decision_model_down"},{"code":"position_held","side":"sell","units":"75"}]}"#,
            )
            .expect("reads")
        };
        shown.answered(Ok(Tested::Refused(refusal())), true);
        let (page, text) = drawn(&shown);
        assert!(text.contains("Unsloth Studio") && text.contains("75 sold"));
        let ids = buttons(&page);
        assert_eq!(ids, ["run:cancel", "run:start-anyway"]);
        // Another choice asks again.
        shown.press("product:MIS");
        assert_eq!(buttons(&drawn(&shown).0), ["run:start", "run:cancel"]);
        shown.answered(Ok(Tested::Refused(refusal())), true);
        let form = shown.form.as_mut().expect("the form");
        assert!(form.asked.understood.is_empty());
        form.read(true);
        assert_eq!(
            form.asked.understood,
            ["decision_model_down", "position_held"]
        );
        form.read(false);
        assert!(form.asked.understood.is_empty());
    }

    #[::core::prelude::v1::test]
    fn how_it_holds_is_offered_for_what_it_trades() {
        let mut shown = form();
        assert!(!drawn(&shown).1.contains(w::PRODUCT));
        shown.press("screen:NIFTY29DEC26FUT");
        let text = drawn(&shown).1;
        assert!(text.contains(w::CARRY) && !text.contains(w::DELIVERY));
        shown.press("product:NRML");
        let asked = |shown: &Shown| shown.form.as_ref().and_then(|f| f.asked.product);
        assert_eq!(asked(&shown), Some("NRML"));
        shown.press("product:");
        assert_eq!(asked(&shown), None);
    }

    #[::core::prelude::v1::test]
    fn the_list_says_when_orders_are_refused() {
        let mut refused = run(1, "running", "");
        refused.last_order = serde_json::from_str(
            r#"{"at":"2026-12-30T10:05:00+05:30","state":"refused","code":"cooldown"}"#,
        )
        .expect("reads");
        assert_eq!(w::state(&refused), "Running, last order refused");
        assert_eq!(state_tone(&refused), Tone::Warn);
        refused.problem = Some("decision_model_down".into());
        assert_eq!(w::state(&refused), "Can't open positions");
        assert!(
            drawn(&Shown {
                open: Some(1),
                detail: Some(refused),
                ..Shown::default()
            })
            .1
            .contains(w::problem("decision_model_down"))
        );
    }

    #[::core::prelude::v1::test]
    fn a_started_one_opens_and_a_late_read_of_another_does_not_replace_it() {
        let mut shown = form();
        shown.answered(Ok(Tested::Told(run(2, "preparing", ""))), true);
        assert_eq!((shown.open, shown.form.is_none()), (Some(2), true));
        let list = StrategyRuns {
            runs: vec![run(2, "running", ""), run(1, "stopped", "")],
        };
        shown.take(
            Ok(Tested::Told(list)),
            Some(1),
            Some(Ok(Tested::Told(run(1, "stopped", "")))),
        );
        assert_eq!(shown.detail.as_ref().map(|r| r.id), Some(2));
        assert!(shown.going());
    }

    #[::core::prelude::v1::test]
    fn a_read_that_is_not_answered_keeps_the_last_and_says_it_is_old() {
        let mut shown = Shown {
            list: List::Read(vec![run(1, "running", HELD)]),
            ..Shown::default()
        };
        shown.take(Err(LinkError::NotRunning), None, None);
        let (_, text) = drawn(&shown);
        assert!(text.contains(w::LOST) && text.contains("Cross"));
        assert!(text.contains("-12.50") || text.contains("\u{2212}12.50"));
    }
}
