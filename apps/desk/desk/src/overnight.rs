//! The Strategies window's Overnight page: what is tested while the markets
//! are closed, what the run does now, and its reports.
//!
//! What is asked and what the reports mean is
//! [`flinttrade_desk_core::overnight`]. The engine does the testing. A
//! version that passed is not in use, and nothing here puts one to use: the
//! page only opens the strategy.

use std::collections::BTreeMap;
use std::time::Duration;

use flinttrade_desk_core::overnight::{
    Chosen, Form, Mark, brokers, count, ending, isin, name, strategy_of, why,
};
use flinttrade_desk_core::share_find;
use flinttrade_screens::tracking::{
    Action, Tone,
    board::{Cell, Column, Table},
    page::{Control, Field, Look, NotedField},
};
use flinttrade_view::company::day;
use flinttrade_view::en_in;
use flinttrade_view::engine::{
    Overnight, OvernightReport, OvernightReports, OvernightSettings, OvernightState, PriceShare,
};
use flinttrade_view::words::overnight as w;
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        EngineLink, Reader,
        client::{BrokerRead, LinkError, Tested},
    },
    page::{Builder, button, column, tab},
};

/// What the page's presses and boxes start with.
pub const PREFIX: &str = "night:";
/// Opens a saved strategy: the window's own press.
const OPEN_SAVED: &str = "change:";
/// How long after the last keystroke a share is looked up.
const TYPING_PAUSE: Duration = Duration::from_millis(250);
/// How often a run is read, while the page shows.
const BEAT: Duration = Duration::from_secs(2);
/// The same while none goes on.
const SLOW_BEAT: Duration = Duration::from_secs(30);

/// What the page posts, after [`PREFIX`].
mod press {
    pub const EDIT: &str = "edit";
    pub const CANCEL: &str = "cancel";
    pub const SAVE: &str = "save";
    pub const OFF: &str = "off";
    pub const STOP: &str = "stop";
    pub const EARLIER: &str = "earlier";
    pub const NEWEST: &str = "newest";
    pub const REPORT: &str = "report:";
    pub const STRATEGY: &str = "strategy:";
    pub const FORECAST: &str = "forecast";
    pub const TAKE_OFF: &str = "take-off:";
    pub const SHARE: &str = "share:";
    pub const FIND: &str = "find";
    pub const BROKER: &str = "broker:";
    pub const MONEY: &str = "money";
    pub const OWN: &str = "own";
    pub const START: &str = "start";
}

/// What the page knows of the run.
#[derive(Debug, Default)]
enum Run {
    #[default]
    Reading,
    Read(Box<Overnight>),
    NotThere,
}

/// Which report is on the page.
#[derive(Debug, Default)]
enum Shown {
    #[default]
    Newest,
    /// The list of those kept.
    List(Vec<OvernightReport>),
    One(Box<OvernightReport>),
}

/// The page's state.
pub struct OvernightPage {
    desk: Entity<Desk>,
    /// The saved strategies: their numbers and names.
    pub saved: Vec<(i64, String)>,
    view: View,
    showing: bool,
    finding: Option<Task<()>>,
    follow: Option<Task<()>>,
    naming: Option<Task<()>>,
    listing: Option<Task<()>>,
    /// A change on its way: never dropped for another.
    act: Option<Task<()>>,
}

/// What it draws, apart from the desk so it can be tried without one.
#[derive(Debug, Default)]
struct View {
    run: Run,
    shown: Shown,
    form: Option<Form>,
    found: Vec<PriceShare>,
    /// The codes of the shares, by FlintTrade's id.
    names: BTreeMap<String, String>,
    fault: Option<String>,
    lost: bool,
    busy: bool,
    /// Moves when a new form's boxes should take their text.
    reset: u64,
}

fn id(id: &str) -> String {
    format!("{PREFIX}{id}")
}

impl OvernightPage {
    /// The page on the running desk.
    pub fn new(desk: Entity<Desk>) -> Self {
        Self {
            desk,
            saved: Vec::new(),
            view: View::default(),
            showing: false,
            finding: None,
            follow: None,
            naming: None,
            listing: None,
            act: None,
        }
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
        self.view = View::default();
        self.follow = None;
        self.listing = None;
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

    /// Reads the run, now and then again.
    fn read(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let generation = reader.generation;
        self.follow = Some(cx.spawn(async move |this, cx| {
            loop {
                let reader = reader.clone();
                let answer = cx
                    .background_executor()
                    .spawn(async move { reader.client.overnight(&reader.session) })
                    .await;
                let going = this.update(cx, |this, cx| {
                    if let Err(error) = &answer
                        && !this.view.lost
                    {
                        this.failed(generation, error, cx);
                    }
                    this.view.take(answer);
                    this.name_shares(cx);
                    cx.notify();
                    this.view.going()
                });
                let Ok(going) = going else { return };
                cx.background_executor()
                    .timer(if going { BEAT } else { SLOW_BEAT })
                    .await;
            }
        }));
    }

    /// Looks up the codes of the chosen shares, once: the settings hold only
    /// their ids.
    fn name_shares(&mut self, cx: &mut Context<'_, Self>) {
        let unnamed = self.view.unnamed();
        if self.naming.is_some() || unnamed.is_empty() {
            return;
        }
        let Some(reader) = self.reader(cx) else {
            return;
        };
        self.naming = Some(cx.spawn(async move |this, cx| {
            let named = cx
                .background_executor()
                .spawn(async move {
                    let named = |id: String| {
                        let answer = reader.client.find_shares(&reader.session, isin(&id));
                        let symbol = match answer {
                            Ok(BrokerRead::Read(shares)) => shares
                                .shares
                                .into_iter()
                                .find(|share| share.instrument == id)
                                .map(|share| share.symbol),
                            _ => None,
                        };
                        // Not asked again while the desk is open.
                        let symbol = symbol.unwrap_or_else(|| isin(&id).to_owned());
                        (id, symbol)
                    };
                    unnamed.into_iter().map(named).collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.naming = None;
                this.view.name(named);
                cx.notify();
            });
        }));
    }

    fn find(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        self.finding = None;
        let (Some(text), Some(reader)) = (share_find::query(text), self.reader(cx)) else {
            self.view.found.clear();
            return;
        };
        self.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let answer = cx
                .background_executor()
                .spawn(async move { reader.client.find_shares(&reader.session, &text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.view.found = match answer {
                    Ok(BrokerRead::Read(shares)) => shares
                        .shares
                        .into_iter()
                        .take(share_find::MOST_FOUND)
                        .collect(),
                    _ => Vec::new(),
                };
                cx.notify();
            });
        }));
    }

    /// Reads the reports kept.
    fn list(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        self.listing = Some(cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { reader.client.overnight_reports(&reader.session) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    Ok(Tested::Told(OvernightReports { reports })) => {
                        this.view.shown = Shown::List(reports);
                    }
                    _ => this.view.fault = Some(w::UNKNOWN.to_owned()),
                }
                cx.notify();
            });
        }));
    }

    /// Sends new settings, once.
    fn set(&mut self, settings: OvernightSettings, cx: &mut Context<'_, Self>) {
        self.send(
            move |reader| reader.client.set_overnight(&reader.session, &settings),
            cx,
        );
    }

    fn send(
        &mut self,
        press: impl FnOnce(&Reader) -> Result<Tested<Overnight>, LinkError> + Send + 'static,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        if self.act.is_some() {
            return;
        }
        self.view.fault = None;
        self.view.busy = true;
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
                this.view.answered(answer);
                // What it became, and at the pace of what goes on now.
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
                self.view.fault = None;
                match id.as_str() {
                    press::FIND => self.find(&text, cx),
                    press::MONEY | press::OWN | press::START => self.view.typed(&id, text),
                    _ => {}
                }
            }
            Action::Check { id, on } if id == press::FORECAST => {
                self.view.fault = None;
                if let Some(form) = &mut self.view.form {
                    form.forecaster = on;
                }
            }
            Action::Press { id } => match id.as_str() {
                press::SAVE => match self.view.form.as_ref().map(Form::settings) {
                    Some(Ok(settings)) => self.set(settings, cx),
                    Some(Err(words)) => self.view.fault = Some(words.to_owned()),
                    None => {}
                },
                press::OFF => {
                    if let Run::Read(run) = &self.view.run {
                        let settings = OvernightSettings {
                            on: false,
                            ..run.settings.clone()
                        };
                        self.set(settings, cx);
                    }
                }
                press::STOP => {
                    self.send(|reader| reader.client.stop_overnight(&reader.session), cx);
                }
                press::EARLIER => self.list(cx),
                id => self.view.press(id, &self.saved),
            },
            _ => {}
        }
        cx.notify();
    }

    /// The page. The caller has said that a session is needed when there is
    /// none.
    pub fn page(&self, b: &mut Builder) {
        self.view.draw(b, &self.saved);
    }
}

impl View {
    /// Whether a run goes on.
    fn going(&self) -> bool {
        matches!(&self.run, Run::Read(run) if run.state != OvernightState::Waiting)
    }

    fn take(&mut self, answer: Result<Tested<Overnight>, LinkError>) {
        self.lost = false;
        match answer {
            Ok(Tested::Told(run)) => self.run = Run::Read(Box::new(run)),
            Ok(Tested::NotThere) => self.run = Run::NotThere,
            // What was read last stays, said to be old.
            Ok(Tested::Refused(_)) | Err(_) => self.lost = true,
        }
    }

    /// Takes the answer to a change.
    fn answered(&mut self, answer: Result<Tested<Overnight>, LinkError>) {
        self.busy = false;
        match answer {
            Ok(Tested::Told(run)) => {
                self.run = Run::Read(Box::new(run));
                self.form = None;
            }
            Ok(Tested::Refused(refusal)) => self.fault = Some(why(&refusal)),
            Ok(Tested::NotThere) => self.run = Run::NotThere,
            Err(_) => self.fault = Some(w::UNKNOWN.to_owned()),
        }
    }

    /// The chosen shares whose codes are not known yet.
    fn unnamed(&self) -> Vec<String> {
        let Run::Read(run) = &self.run else {
            return Vec::new();
        };
        let unknown = |id: &&String| !self.names.contains_key(*id);
        run.settings
            .shares
            .iter()
            .filter(unknown)
            .cloned()
            .collect()
    }

    fn name(&mut self, named: Vec<(String, String)>) {
        self.names.extend(named);
        if let Some(form) = &mut self.form {
            for share in &mut form.shares {
                if let Some(symbol) = self.names.get(&share.instrument) {
                    share.symbol.clone_from(symbol);
                }
            }
        }
    }

    fn share_name(&self, id: &str) -> String {
        self.names
            .get(id)
            .cloned()
            .unwrap_or_else(|| isin(id).to_owned())
    }

    fn typed(&mut self, id: &str, text: String) {
        if let Some(form) = &mut self.form {
            match id {
                press::MONEY => form.money = text,
                press::OWN => form.own = text,
                press::START => form.start = text,
                _ => {}
            }
        }
    }

    /// Takes a press that sends nothing.
    fn press(&mut self, id: &str, saved: &[(i64, String)]) {
        self.fault = None;
        if id == press::EDIT {
            if let Run::Read(run) = &self.run {
                let saved: Vec<i64> = saved.iter().map(|(id, _)| *id).collect();
                self.form = Some(Form::over(&run.settings, &saved));
                self.found.clear();
                self.reset += 1;
                self.name(Vec::new());
            }
        } else if id == press::CANCEL {
            self.form = None;
        } else if id == press::NEWEST {
            self.shown = Shown::Newest;
        } else if let Some(at) = id.strip_prefix(press::REPORT) {
            if let Shown::List(reports) = &self.shown
                && let Some(report) = at.parse::<usize>().ok().and_then(|at| reports.get(at))
            {
                self.shown = Shown::One(Box::new(report.clone()));
            }
        } else if let Some(form) = &mut self.form {
            let mut done = Ok(());
            if let Some(id) = id.strip_prefix(press::STRATEGY) {
                if let Ok(id) = id.parse() {
                    done = form.strategy(id);
                }
            } else if let Some(at) = id.strip_prefix(press::TAKE_OFF) {
                if let Some(share) = at.parse().ok().and_then(|at: usize| form.shares.get(at)) {
                    done = form.share(share.clone());
                }
            } else if let Some(at) = id.strip_prefix(press::SHARE) {
                if let Some(share) = at.parse().ok().and_then(|at: usize| self.found.get(at)) {
                    self.names
                        .insert(share.instrument.clone(), share.symbol.clone());
                    done = form.share(Chosen {
                        instrument: share.instrument.clone(),
                        symbol: share.symbol.clone(),
                    });
                    // The box is ready for the next one.
                    self.found.clear();
                    self.reset += 1;
                }
            } else if let Some(code) = id.strip_prefix(press::BROKER) {
                form.broker = Some(code.to_owned());
            }
            self.fault = done.err().map(str::to_owned);
        }
    }

    fn draw(&self, b: &mut Builder, saved: &[(i64, String)]) {
        b.place(if self.form.is_some() {
            "overnight-form"
        } else {
            "overnight"
        })
        .title("title", w::TITLE);
        let run = match &self.run {
            Run::Reading if self.lost => {
                b.warning("lost", w::LOST);
                return;
            }
            Run::Reading => {
                b.quiet("reading", flinttrade_view::words::strategies::READING);
                return;
            }
            Run::NotThere => {
                b.warning("not-there", w::NOT_THERE);
                return;
            }
            Run::Read(run) => run,
        };
        if let Some(form) = &self.form {
            self.form(b, form, run.settings.on, saved);
            return;
        }
        b.quiet("detail", w::DETAIL);
        if self.lost {
            b.warning("lost", w::LOST);
        }
        self.now(b, run);
        match &self.shown {
            Shown::Newest => {
                if let Some(report) = &run.latest {
                    self.report(b, report, self.going(), saved);
                    b.controls(
                        "earlier",
                        vec![button(&id(press::EARLIER), w::EARLIER, Look::Ghost, false)],
                    );
                } else if run.settings.on && !self.going() {
                    b.rule("report-rule").quiet("no-report", w::NO_REPORT);
                }
            }
            Shown::List(reports) => {
                back(b);
                b.heading("earlier-title", w::EARLIER_TITLE, None)
                    .table("reports", kept(reports));
            }
            Shown::One(report) => {
                back(b);
                self.report(b, report, false, saved);
            }
        }
    }

    /// What the run does, and the presses on it.
    fn now(&self, b: &mut Builder, run: &Overnight) {
        let on = run.settings.on;
        let going = self.going();
        let (words, tone) = match run.state {
            _ if going && run.stopping => (w::STOPPING.to_owned(), Tone::Warn),
            OvernightState::Prices => (w::PRICES.to_owned(), Tone::Good),
            OvernightState::Testing => (w::TESTING.to_owned(), Tone::Good),
            OvernightState::Waiting if on => (w::starts(&run.settings.start), Tone::Good),
            OvernightState::Waiting => (w::OFF.to_owned(), Tone::Plain),
        };
        b.text("now", words, tone);
        if on {
            let of = &run.settings;
            let tests = w::tests(of.strategies.len(), of.forecaster, of.shares.len());
            b.quiet("tests", format!("{tests} {}", w::LEAVE_OPEN));
        }
        if let Some(fault) = &self.fault {
            b.small("fault", fault, Tone::Bad);
        }
        let mut presses = Vec::new();
        if going && !run.stopping {
            presses.push(button(&id(press::STOP), w::STOP, Look::Primary, self.busy));
        }
        if on {
            presses.push(button(
                &id(press::EDIT),
                w::CHANGE,
                Look::Outline,
                self.busy,
            ));
            presses.push(button(&id(press::OFF), w::TURN_OFF, Look::Ghost, self.busy));
        } else {
            presses.push(button(
                &id(press::EDIT),
                w::SET_UP,
                Look::Primary,
                self.busy,
            ));
        }
        b.controls("presses", presses);
    }

    fn report(
        &self,
        b: &mut Builder,
        report: &OvernightReport,
        going: bool,
        saved: &[(i64, String)],
    ) {
        b.rule("report-rule").heading(
            "report",
            &w::report(&en_in::date(report.began.date())),
            None,
        );
        if going {
            b.quiet("growing", w::GROWING);
        } else if !report.finished {
            b.warning("cut-short", w::CUT_SHORT);
        }
        if report.finished && report.tested.is_empty() && report.left.is_empty() {
            b.quiet("nothing", w::NOTHING);
        }
        for (i, tested) in report.tested.iter().enumerate() {
            let (mark, short, more) = ending(&tested.ending, |id| self.share_name(id));
            b.heading(&format!("idea-{i}"), &name(report, &tested.idea), None)
                .text(
                    &format!("ending-{i}"),
                    short,
                    match mark {
                        Mark::Passed => Tone::Good,
                        Mark::Missed => Tone::Plain,
                        Mark::Broken => Tone::Warn,
                    },
                );
            for (n, words) in more.into_iter().enumerate() {
                b.quiet(&format!("more-{i}-{n}"), words);
            }
            let strategy = strategy_of(&tested.idea)
                .filter(|id| mark == Mark::Passed && saved.iter().any(|(had, _)| had == id));
            if let Some(strategy) = strategy {
                b.controls(
                    &format!("open-{i}"),
                    vec![button(
                        &format!("{OPEN_SAVED}{strategy}"),
                        w::OPEN,
                        Look::Outline,
                        false,
                    )],
                );
            }
        }
        if !report.left.is_empty() {
            b.heading("left", w::LEFT, None);
            for (i, (idea, code)) in report.left.iter().enumerate() {
                b.quiet(
                    &format!("left-{i}"),
                    format!("{}: {}", name(report, idea), w::left(code)),
                );
            }
        }
        if let Some(day) = day(&report.sealed_from) {
            b.quiet("sealed", w::sealed(&en_in::date(day)));
        }
    }

    fn form(&self, b: &mut Builder, form: &Form, on: bool, saved: &[(i64, String)]) {
        b.heading("strategies", w::STRATEGIES, None)
            .quiet("strategies-detail", w::STRATEGIES_DETAIL);
        if saved.is_empty() {
            b.quiet("no-strategies", w::NO_STRATEGIES);
        } else {
            let tabs = saved.iter().map(|(strategy, name)| {
                tab(
                    &id(&format!("{}{strategy}", press::STRATEGY)),
                    name,
                    form.strategies.contains(strategy),
                )
            });
            b.controls("strategy-tabs", tabs.collect());
        }
        b.controls(
            "forecast",
            vec![Control::Switch {
                id: id(press::FORECAST),
                label: w::FORECAST_TOO.to_owned(),
                on: form.forecaster,
            }],
        )
        .heading("shares", w::SHARES, None)
        .quiet("shares-detail", w::SHARES_DETAIL);
        if !form.shares.is_empty() {
            let shares = form.shares.iter().enumerate().map(|(i, share)| {
                tab(&id(&format!("{}{i}", press::TAKE_OFF)), &share.symbol, true)
            });
            b.controls("chosen", shares.collect());
        }
        b.field(
            &id(press::FIND),
            Field {
                hint: w::FIND.to_owned(),
                width: Some(420.0),
                reset: self.reset,
                ..Field::default()
            },
        );
        if !self.found.is_empty() {
            let shares = self.found.iter().enumerate().map(|(i, share)| {
                tab(
                    &id(&format!("{}{i}", press::SHARE)),
                    &format!("{} {}", share.symbol, share.exchange),
                    form.shares
                        .iter()
                        .any(|had| had.instrument == share.instrument),
                )
            });
            b.controls("found", shares.collect());
        }
        let brokers = brokers().into_iter().map(|(code, name)| {
            tab(
                &id(&format!("{}{code}", press::BROKER)),
                name,
                form.broker.as_deref() == Some(code),
            )
        });
        let typed = |at: &str, label: &str, value: &str, note: Option<&str>| NotedField {
            id: id(at),
            field: Field {
                label: Some(label.to_owned()),
                value: Some(value.to_owned()),
                reset: self.reset,
                numeric: at != press::START,
                ..Field::default()
            },
            note: note.map(str::to_owned),
        };
        b.heading("broker", w::BROKER, None)
            .controls("brokers", brokers.collect())
            .pair(
                "money-and-start",
                vec![
                    typed(press::MONEY, w::MONEY, &form.money, None),
                    typed(press::START, w::START, &form.start, Some(w::START_DETAIL)),
                ],
            )
            .pair(
                "own-part",
                vec![typed(press::OWN, w::OWN, &form.own, Some(w::OWN_DETAIL))],
            )
            .quiet("load", format!("{} {}", w::LEAVE_OPEN, w::LOAD));
        if let Some(fault) = &self.fault {
            b.small("fault", fault, Tone::Bad);
        }
        let go = match (self.busy, on) {
            (true, _) => w::SAVING,
            (false, true) => w::SAVE,
            (false, false) => w::TURN_ON,
        };
        b.controls(
            "go",
            vec![
                button(&id(press::SAVE), go, Look::Primary, self.busy),
                button(&id(press::CANCEL), w::CANCEL, Look::Ghost, self.busy),
            ],
        );
    }
}

fn back(b: &mut Builder) {
    b.rule("back-rule").controls(
        "back",
        vec![button(&id(press::NEWEST), w::NEWEST, Look::Ghost, false)],
    );
}

/// The reports kept, a row each.
fn kept(reports: &[OvernightReport]) -> Table {
    let figures = |title| Column {
        end: true,
        ..column(title, 110.0, false)
    };
    let row = |(i, report): (usize, &OvernightReport)| {
        let (passed, failed, rest) = count(report);
        let tone = if passed > 0 { Tone::Good } else { Tone::Plain };
        vec![
            Cell::toned(en_in::date(report.began.date()), Tone::Plain),
            Cell::toned(passed.to_string(), tone),
            Cell::toned(failed.to_string(), Tone::Plain),
            Cell::toned(rest.to_string(), Tone::Plain),
            Cell {
                text: w::SHOW.to_owned(),
                press: Some(id(&format!("{}{i}", press::REPORT))),
                ..Cell::default()
            },
        ]
    };
    Table {
        columns: vec![
            column(w::COL_NIGHT, 160.0, true),
            figures(w::COL_PASSED),
            figures(w::COL_FAILED),
            figures(w::COL_REST),
            Column {
                end: true,
                ..column("", 70.0, false)
            },
        ],
        rows: reports.iter().enumerate().map(row).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::{Page, Part};

    const REPORT: &str = r#"{"sealed_from":"2026-04-01","names":{"saved strategy 3":"My trend"},
        "began":"2026-12-17T18:00:00+05:30","finished":true,"tested":[
          {"idea":"saved strategy 3","versions":["as saved (1a2b3c4d)"],
           "ending":{"ready":{"version":"as saved (1a2b3c4d)","checks":[["had enough trades",true]]}}}],
        "left":[["saved strategy 5","stopped"]]}"#;

    fn run(on: bool, state: &str, report: &str) -> View {
        let text = format!(
            r#"{{"settings":{{"on":{on},"start":"18:00","shares":["NSE:INE154A01025"],"strategies":[3],"forecaster":false,"broker":"upstox","money":"100000"}},"state":"{state}","stopping":false,"latest":{report}}}"#
        );
        View {
            run: Run::Read(serde_json::from_str(&text).expect("reads")),
            ..View::default()
        }
    }

    fn page(view: &View) -> Page {
        let mut b = Builder::window();
        view.draw(&mut b, &[(3, "My trend".to_owned())]);
        b.finish()
    }

    fn buttons(page: &Page) -> Vec<&str> {
        page.blocks
            .iter()
            .filter_map(|b| match &b.part {
                Part::Controls { controls } => Some(controls),
                _ => None,
            })
            .flatten()
            .filter_map(|c| match c {
                Control::Button { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect()
    }

    fn says(page: &Page, words: &str) -> bool {
        page.blocks
            .iter()
            .any(|b| matches!(&b.part, Part::Text { text, .. } if text == words))
    }

    #[::core::prelude::v1::test]
    fn off_offers_only_to_set_it_up() {
        let shown = page(&run(false, "waiting", "null"));
        assert!(says(&shown, w::OFF));
        assert_eq!(buttons(&shown), ["night:edit"]);
    }

    #[::core::prelude::v1::test]
    fn one_that_passed_is_only_opened_and_said_not_to_be_in_use() {
        let shown = page(&run(true, "waiting", REPORT));
        assert!(says(&shown, &w::passed(1)));
        assert!(says(&shown, &w::waits(w::AS_SAVED)));
        assert_eq!(
            buttons(&shown),
            ["night:edit", "night:off", "change:3", "night:earlier"]
        );
        // One no longer saved can't be opened.
        let mut b = Builder::window();
        run(true, "waiting", REPORT).draw(&mut b, &[]);
        assert!(!buttons(&b.finish()).contains(&"change:3"));
    }

    #[::core::prelude::v1::test]
    fn a_run_can_be_stopped_once() {
        let mut view = run(true, "testing", "null");
        assert!(view.going());
        assert!(buttons(&page(&view)).contains(&"night:stop"));
        let Run::Read(now) = &mut view.run else {
            panic!("read");
        };
        now.stopping = true;
        let shown = page(&view);
        assert!(!buttons(&shown).contains(&"night:stop"));
        assert!(says(&shown, w::STOPPING));
    }

    #[::core::prelude::v1::test]
    fn a_share_shows_its_code_once_that_is_known() {
        let mut view = run(true, "waiting", "null");
        view.press(press::EDIT, &[(3, "My trend".to_owned())]);
        assert_eq!(view.unnamed(), ["NSE:INE154A01025"]);
        view.name(vec![("NSE:INE154A01025".to_owned(), "ITC".to_owned())]);
        assert!(view.unnamed().is_empty());
        let form = view.form.as_ref().expect("open");
        assert_eq!(form.shares[0].symbol, "ITC");
        view.press("take-off:0", &[]);
        assert!(view.form.as_ref().is_some_and(|f| f.shares.is_empty()));
    }

    #[::core::prelude::v1::test]
    fn a_refused_change_keeps_what_was_filled_in() {
        let mut view = run(true, "waiting", "null");
        view.press(press::EDIT, &[]);
        view.busy = true;
        view.answered(Ok(Tested::Refused(
            serde_json::from_str(r#"{"error":"overnight_invalid","message":"Too much."}"#)
                .expect("reads"),
        )));
        assert!(view.form.is_some() && !view.busy);
        assert!(says(&page(&view), "Too much."));
        view.answered(Err(LinkError::NotRunning));
        assert!(view.form.is_some());
        assert!(says(&page(&view), w::UNKNOWN));
    }

    #[::core::prelude::v1::test]
    fn an_older_report_is_opened_from_the_list_and_left_again() {
        let mut view = run(true, "waiting", "null");
        let report: OvernightReport = serde_json::from_str(REPORT).expect("reads");
        view.shown = Shown::List(vec![report]);
        let shown = page(&view);
        assert!(shown.blocks.iter().any(|b| b.id == "reports"));
        view.press("report:0", &[]);
        assert!(says(&page(&view), &w::passed(1)));
        view.press(press::NEWEST, &[]);
        assert!(!says(&page(&view), &w::passed(1)));
    }
}
