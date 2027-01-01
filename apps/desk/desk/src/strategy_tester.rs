//! The Strategies window's test page: a strategy, or a script as it is, run
//! on past prices by the engine, and its trades laid beside TradingView's.
//!
//! What is asked and what the answers mean is
//! [`flinttrade_desk_core::strategy_test`]. The engine runs the test in the
//! background; the page asks how far it is until it ends. Nothing here
//! starts a strategy or sends an order.

use std::time::Duration;

use flinttrade_core::ist::IstDateTime;
use flinttrade_desk_core::share_find;
use flinttrade_desk_core::strategy_test::{
    Asked, INDIA, SPANS, Target, Traded, indices, points, span, why,
};
use flinttrade_screens::tracking::{
    Action, Tone,
    board::{Cell, Column, Table},
    page::{BarRow, Field, Look, NotedField, Part},
};
use flinttrade_view::en_in;
use flinttrade_view::engine::{
    DownloadState, PriceShare, ScriptDownload, ScriptEnd, StrategyTest, TestComparison, TestLabel,
    TestResult, TestSide, TestState, TestTrade,
};
use flinttrade_view::evaluation::day_words;
use flinttrade_view::words::strategy_test as w;
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        EngineLink, Reader,
        client::{BrokerRead, LinkError, Tested},
    },
    page::{Builder, button, column, note, noted, tab},
    strategies_window::read_file,
};

/// What the page's presses and boxes start with.
pub const PREFIX: &str = "test:";
/// How long after the last keystroke a share is looked up.
const TYPING_PAUSE: Duration = Duration::from_millis(250);
/// How often a running test is asked how far it is.
const BEAT: Duration = Duration::from_millis(500);
/// The answers in a row that may be lost before the page gives up.
const MOST_LOST: u32 = 5;
/// The most trades listed.
const MOST_LISTED: usize = 200;
/// The most of a script's own words shown.
const MOST_PRINTED: usize = 4_000;

/// What the page posts, after [`PREFIX`].
mod press {
    pub const INDEX: &str = "index:";
    pub const SHARE: &str = "share:";
    pub const FIND: &str = "find";
    pub const SPAN: &str = "span:";
    pub const FROM: &str = "from";
    pub const TO: &str = "to";
    pub const MONEY: &str = "money";
    pub const LIST: &str = "list";
    pub const NO_LIST: &str = "no-list";
    pub const ZONE: &str = "zone:";
    pub const RUN: &str = "run";
    pub const STOP: &str = "stop";
    pub const CHANGE: &str = "change";
    pub const DOWNLOAD: &str = "download";
}

/// Where the test is.
#[derive(Debug, Default)]
enum Stage {
    /// The form is filled in.
    #[default]
    Asking,
    Starting,
    Going(StrategyTest),
    Done(Box<TestResult>),
    /// No result, and why.
    Ended(Vec<String>),
}

/// The page's state.
pub struct Tester {
    desk: Entity<Desk>,
    /// What is tested, by its name.
    target: Option<(String, Target)>,
    /// The lines that affect orders and are not in it: they were not
    /// converted.
    pub missing: usize,
    asked: Asked,
    /// The list's file.
    list_name: String,
    /// When the boxes should take their text again.
    reset: u64,
    found: Vec<PriceShare>,
    /// What is wrong with the form.
    fault: Option<String>,
    stage: Stage,
    /// The download a script needs, as last read.
    download: Option<ScriptDownload>,
    finding: Option<Task<()>>,
    picking: Option<Task<()>>,
    /// The test being started and followed.
    work: Option<Task<()>>,
    fetching: Option<Task<()>>,
}

fn id(id: &str) -> String {
    format!("{PREFIX}{id}")
}

fn no_words(words: Option<String>, tone: Tone, b: &mut Builder, at: &str) {
    if let Some(words) = words {
        b.small(at, words, tone);
    }
}

impl Tester {
    /// The page on the running desk.
    pub fn new(desk: Entity<Desk>) -> Self {
        let (from, to) = span(365, flinttrade_desk_core::engine::now_ist().date());
        Self {
            desk,
            target: None,
            missing: 0,
            asked: Asked {
                traded: indices().into_iter().next(),
                from,
                to,
                ..Asked::default()
            },
            list_name: String::new(),
            reset: 0,
            found: Vec::new(),
            fault: None,
            stage: Stage::default(),
            download: None,
            finding: None,
            picking: None,
            work: None,
            fetching: None,
        }
    }

    /// Whether anything was given to test.
    pub const fn is_open(&self) -> bool {
        self.target.is_some()
    }

    /// Shows the form for `target`; a test of another one is stopped. What
    /// was filled in stays, but for the list, which is one strategy's.
    pub fn open(&mut self, name: String, target: Target, cx: &mut Context<'_, Self>) {
        if self.target.as_ref().is_some_and(|(_, old)| *old == target) {
            return;
        }
        self.stop(cx);
        self.work = None;
        self.stage = Stage::Asking;
        self.fault = None;
        self.asked.list = None;
        self.missing = 0;
        let script = matches!(target, Target::Script(..));
        self.target = Some((name, target));
        if script {
            self.read_download(false, cx);
        }
        cx.notify();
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

    fn find(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        self.finding = None;
        let (Some(text), Some(reader)) = (share_find::query(text), self.reader(cx)) else {
            self.found.clear();
            return;
        };
        self.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let answer = cx
                .background_executor()
                .spawn(async move { reader.client.find_shares(&reader.session, &text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.found = match answer {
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

    /// Asks which file holds the list, and reads it.
    fn pick_list(&mut self, cx: &mut Context<'_, Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(w::OPEN_LIST.into()),
        });
        self.picking = Some(cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = cx
                .background_executor()
                .spawn(async move { read_file(&path) })
                .await;
            let _ = this.update(cx, |this, cx| {
                match read {
                    Ok((name, found)) => {
                        this.list_name = name;
                        this.asked.list = Some((found.text, INDIA));
                        this.fault = None;
                    }
                    Err(words) => this.fault = Some(words.to_owned()),
                }
                cx.notify();
            });
        }));
    }

    /// Reads where the download is, after asking for it when `fetch`, and
    /// follows it until it is there.
    fn read_download(&mut self, fetch: bool, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        self.fetching = Some(cx.spawn(async move |this, cx| {
            let mut fetch = fetch;
            loop {
                let reader = reader.clone();
                let answer = cx
                    .background_executor()
                    .spawn(async move { reader.client.script_download(&reader.session, fetch) })
                    .await;
                fetch = false;
                let going = this.update(cx, |this, cx| {
                    this.download = match answer {
                        Ok(Tested::Told(download)) => Some(download),
                        _ => None,
                    };
                    cx.notify();
                    this.download
                        .as_ref()
                        .is_some_and(|d| d.state == DownloadState::Downloading)
                });
                if !going.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(BEAT).await;
            }
        }));
    }

    fn run(&mut self, cx: &mut Context<'_, Self>) {
        let (Some((_, target)), Some(reader)) = (&self.target, self.reader(cx)) else {
            return;
        };
        let body = match self.asked.body(target) {
            Ok(body) => body,
            Err(words) => {
                self.fault = Some(words.to_owned());
                return;
            }
        };
        self.fault = None;
        self.stage = Stage::Starting;
        let generation = reader.generation;
        self.work = Some(cx.spawn(async move |this, cx| {
            let mut answer = {
                let reader = reader.clone();
                cx.background_executor()
                    .spawn(async move { reader.client.start_strategy_test(&reader.session, &body) })
                    .await
            };
            let mut lost = 0;
            loop {
                // One lost answer is not the end of a test that goes on.
                let may_ask_again =
                    matches!(answer, Err(LinkError::Unreadable(_))) && lost > 0 && lost < MOST_LOST;
                let going = this.update(cx, |this, cx| {
                    if !may_ask_again {
                        if let Err(error) = &answer {
                            this.failed(generation, error, cx);
                        }
                        this.stage = stage_of(answer);
                        cx.notify();
                    }
                    match &this.stage {
                        Stage::Going(test) => Some(test.id),
                        _ => None,
                    }
                });
                let Ok(Some(test)) = going else { return };
                cx.background_executor().timer(BEAT).await;
                let reader = reader.clone();
                answer = cx
                    .background_executor()
                    .spawn(async move { reader.client.strategy_test(&reader.session, test) })
                    .await;
                lost = if answer.is_err() { lost + 1 } else { 0 };
            }
        }));
    }

    /// Asks the engine to stop the test that runs, if one does. The page
    /// hears of it as it hears of any end.
    fn stop(&self, cx: &mut Context<'_, Self>) {
        let (Stage::Going(test), Some(reader)) = (&self.stage, self.reader(cx)) else {
            return;
        };
        let test = test.id;
        cx.background_executor()
            .spawn(async move { reader.client.stop_strategy_test(&reader.session, test) })
            .detach();
    }

    /// Takes a press or typing, its id without [`PREFIX`].
    pub fn act(&mut self, action: Action, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } => {
                match id.as_str() {
                    press::FIND => self.find(&text, cx),
                    press::FROM => self.asked.from = text,
                    press::TO => self.asked.to = text,
                    press::MONEY => self.asked.money = text,
                    _ => {}
                }
                // The words under a box go once it changes.
                self.fault = None;
            }
            Action::Press { id } => self.press(&id, cx),
            _ => {}
        }
        cx.notify();
    }

    fn press(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        if let Some(code) = id.strip_prefix(press::INDEX) {
            self.asked.traded = indices().into_iter().find(|t| t.symbol == code);
        } else if let Some(at) = id.strip_prefix(press::SHARE) {
            if let Some(share) = at.parse::<usize>().ok().and_then(|at| self.found.get(at)) {
                self.asked.traded = Some(Traded {
                    exchange: share.exchange.clone(),
                    symbol: share.symbol.clone(),
                    instrument: share.instrument.clone(),
                });
            }
        } else if let Some(days) = id.strip_prefix(press::SPAN) {
            if let Ok(days) = days.parse() {
                let today = flinttrade_desk_core::engine::now_ist().date();
                (self.asked.from, self.asked.to) = span(days, today);
                self.reset += 1;
            }
        } else if let Some(minutes) = id.strip_prefix(press::ZONE) {
            if let (Some((_, zone)), Ok(minutes)) = (&mut self.asked.list, minutes.parse()) {
                *zone = minutes;
            }
        } else {
            match id {
                press::LIST => self.pick_list(cx),
                press::NO_LIST => self.asked.list = None,
                press::RUN => self.run(cx),
                press::STOP => self.stop(cx),
                press::CHANGE => {
                    self.reset += 1;
                    self.stage = Stage::Asking;
                }
                press::DOWNLOAD => self.read_download(true, cx),
                _ => {}
            }
        }
    }

    /// The page. The caller has said that a session is needed when there is
    /// none.
    pub fn page(&self, b: &mut Builder) {
        let Some((name, target)) = &self.target else {
            return;
        };
        b.place(match &self.stage {
            Stage::Done(_) => "test-result",
            _ => "test",
        })
        .title("title", &w::title(name));
        if self.missing > 0 {
            b.warning("missing", w::missing(self.missing));
        }
        match &self.stage {
            Stage::Asking | Stage::Starting => self.form(b, target),
            Stage::Going(test) => going(b, test),
            Stage::Done(result) => found(b, result),
            Stage::Ended(why) => {
                b.heading("ended", w::NO_RESULT, None);
                for (i, words) in why.iter().enumerate() {
                    b.small(&format!("ended-{i}"), words, Tone::Warn);
                }
                b.controls(
                    "again",
                    vec![button(&id(press::CHANGE), w::CHANGE, Look::Outline, false)],
                );
            }
        }
    }

    fn form(&self, b: &mut Builder, target: &Target) {
        let starting = matches!(self.stage, Stage::Starting);
        b.quiet("detail", w::DETAIL);
        let ready = match (target, &self.download) {
            (Target::Script(..), Some(download)) => download_page(b, download),
            (Target::Script(..), None) => false,
            _ => true,
        };
        let chosen = self.asked.traded.as_ref();
        let mut traded: Vec<_> = indices()
            .iter()
            .map(|index| {
                tab(
                    &id(&format!("{}{}", press::INDEX, index.symbol)),
                    &index.symbol,
                    chosen == Some(index),
                )
            })
            .collect();
        if let Some(share) = chosen.filter(|t| !indices().contains(t)) {
            traded.push(tab(&id("chosen"), &share.symbol, true));
        }
        b.heading("trades", w::TRADES, None)
            .controls("indices", traded)
            .field(
                &id(press::FIND),
                Field {
                    hint: w::FIND_SHARE.to_owned(),
                    width: Some(420.0),
                    ..Field::default()
                },
            );
        if !self.found.is_empty() {
            let shares = self.found.iter().enumerate().map(|(i, share)| {
                tab(
                    &id(&format!("{}{i}", press::SHARE)),
                    &format!("{} {}", share.symbol, share.exchange),
                    chosen.is_some_and(|t| t.instrument == share.instrument),
                )
            });
            b.controls("found", shares.collect());
        }
        let today = flinttrade_desk_core::engine::now_ist().date();
        let spans = SPANS.iter().map(|(days, words)| {
            let (from, to) = span(*days, today);
            tab(
                &id(&format!("{}{days}", press::SPAN)),
                words,
                (from, to) == (self.asked.from.clone(), self.asked.to.clone()),
            )
        });
        let day = |label: &str, at: &str, value: &str| NotedField {
            id: id(at),
            field: Field {
                label: Some(label.to_owned()),
                hint: w::DAY_HINT.to_owned(),
                value: Some(value.to_owned()),
                reset: self.reset,
                ..Field::default()
            },
            note: None,
        };
        b.heading("days", w::DAYS, None)
            .controls("spans", spans.collect())
            .pair(
                "range",
                vec![
                    day(w::FROM, press::FROM, &self.asked.from),
                    day(w::TO, press::TO, &self.asked.to),
                    NotedField {
                        id: id(press::MONEY),
                        field: Field {
                            label: Some(w::MONEY.to_owned()),
                            value: Some(self.asked.money.clone()),
                            reset: self.reset,
                            numeric: true,
                            ..Field::default()
                        },
                        note: Some(w::MONEY_DETAIL.to_owned()),
                    },
                ],
            );
        b.heading("compare", w::COMPARE, None)
            .quiet("compare-detail", w::COMPARE_DETAIL);
        let mut list = vec![button(&id(press::LIST), w::OPEN_LIST, Look::Outline, false)];
        if let Some((_, zone)) = &self.asked.list {
            list.push(note(self.list_name.clone(), Tone::Plain));
            list.push(button(&id(press::NO_LIST), w::NO_LIST, Look::Ghost, false));
            list.push(note(w::ZONE, Tone::Muted));
            for (minutes, words) in [(INDIA, w::INDIA), (0, w::UTC)] {
                list.push(tab(
                    &id(&format!("{}{minutes}", press::ZONE)),
                    words,
                    *zone == minutes,
                ));
            }
        }
        b.controls("list", list);
        no_words(self.fault.clone(), Tone::Bad, b, "fault");
        b.controls(
            "go",
            vec![button(
                &id(press::RUN),
                if starting { w::STARTING } else { w::RUN },
                Look::Primary,
                starting || !ready,
            )],
        );
    }
}

/// Where a test is, by the engine's answer.
fn stage_of(answer: Result<Tested<StrategyTest>, LinkError>) -> Stage {
    let test = match answer {
        Ok(Tested::Told(test)) => test,
        Ok(Tested::Refused(refusal)) => return Stage::Ended(why(&refusal)),
        Ok(Tested::NotThere) => return Stage::Ended(vec![w::NOT_THERE.to_owned()]),
        Err(_) => return Stage::Ended(vec![w::LOST.to_owned()]),
    };
    match (test.state, test.result) {
        (TestState::Prices | TestState::Running, result) => {
            Stage::Going(StrategyTest { result, ..test })
        }
        (TestState::Done, Some(result)) => Stage::Done(result),
        (TestState::Done, None) => Stage::Ended(vec![w::LOST.to_owned()]),
        (TestState::Stopped, _) => Stage::Ended(vec![w::STOPPED.to_owned()]),
        (TestState::Failed, _) => {
            let mut words = vec![w::failed(test.error.as_deref().unwrap_or_default()).to_owned()];
            words.extend(test.message);
            Stage::Ended(words)
        }
    }
}

/// How long a bar is: `done` of `of`.
#[expect(clippy::cast_precision_loss, reason = "a bar's length")]
fn share(done: u64, of: u64) -> f32 {
    done as f32 / of.max(1) as f32
}

/// The download a script needs. Whether it is there.
fn download_page(b: &mut Builder, download: &ScriptDownload) -> bool {
    const MEGABYTE: u64 = 1_000_000;
    let of = download.bytes.div_ceil(MEGABYTE);
    match download.state {
        DownloadState::Installed => return true,
        DownloadState::Downloading => {
            b.add(
                "download",
                Part::Bars {
                    rows: vec![BarRow {
                        label: w::DOWNLOADING.to_owned(),
                        share: share(download.done, download.bytes),
                        value: w::arrived(download.done / MEGABYTE, of),
                        ..BarRow::default()
                    }],
                },
            );
        }
        DownloadState::Absent => {
            b.heading("download", &w::needs_python(of), None)
                .quiet("download-detail", w::NEEDS_PYTHON_DETAIL);
            let failed = download.error.as_deref().map(w::download_failed);
            no_words(failed.map(str::to_owned), Tone::Bad, b, "download-failed");
            b.controls(
                "download-go",
                vec![button(
                    &id(press::DOWNLOAD),
                    w::DOWNLOAD,
                    Look::Primary,
                    false,
                )],
            );
        }
    }
    false
}

fn going(b: &mut Builder, test: &StrategyTest) {
    let prices = test.state == TestState::Prices;
    let far = test.done.zip(test.of);
    b.add(
        "far",
        Part::Bars {
            rows: vec![BarRow {
                label: if prices { w::PRICES } else { w::RUNNING }.to_owned(),
                share: far.map_or(0.0, |(done, of)| share(done, of)),
                value: far
                    .map(|(done, of)| format!("{}%", done * 100 / of.max(1)))
                    .unwrap_or_default(),
                ..BarRow::default()
            }],
        },
    );
    if prices {
        b.quiet("prices", w::PRICES_DETAIL);
    } else if test.done.unwrap_or(0) == 0 {
        b.quiet("starting", w::STARTING_DETAIL);
    }
    b.controls(
        "stop",
        vec![button(&id(press::STOP), w::STOP, Look::Outline, false)],
    );
}

/// A share's price, or an index's points: two places, or more where it has
/// them.
fn price(value: flinttrade_core::Decimal) -> String {
    en_in::number(value, value.normalize().scale().max(2))
}

fn units(value: flinttrade_core::Decimal) -> String {
    en_in::number(value, value.normalize().scale())
}

fn when(time: IstDateTime) -> String {
    let shown = en_in::date_time(time);
    // Candles open on the minute.
    shown.strip_suffix(":00").unwrap_or(&shown).to_owned()
}

fn figures(title: &str, width: f32) -> Column {
    Column {
        numbers: true,
        ..column(title, width, false)
    }
}

fn side(trade: &TestTrade) -> Cell {
    let (way, tone) = match trade.side {
        TestSide::Buy => (w::LONG, Tone::Good),
        TestSide::Sell => (w::SHORT, Tone::Bad),
    };
    match &trade.symbol {
        Some(symbol) => Cell::toned(format!("{symbol} · {way}"), tone),
        None => Cell::toned(way, tone),
    }
}

fn found(b: &mut Builder, result: &TestResult) {
    b.controls(
        "again",
        vec![
            button(&id(press::CHANGE), w::CHANGE, Look::Outline, false),
            note(
                w::on(
                    result.candles,
                    &result.first.map(when).unwrap_or_default(),
                    &result.last.map(when).unwrap_or_default(),
                ),
                Tone::Muted,
            ),
        ],
    );
    let ended = match &result.ended {
        None | Some(ScriptEnd::Finished) => None,
        Some(ScriptEnd::NotPossible(what)) => Some(w::not_possible(what)),
        Some(ScriptEnd::Failed) => Some(w::SCRIPT_FAILED.to_owned()),
        Some(ScriptEnd::TooSlow) => Some(w::SCRIPT_SLOW.to_owned()),
        Some(ScriptEnd::Stopped(why)) => Some(w::script_stopped(why)),
    };
    no_words(ended, Tone::Bad, b, "ended");
    if let Some(comparison) = &result.comparison {
        compared(b, comparison);
    }
    let made = result.trades.len();
    b.heading("made", &w::trades(made as u64), None)
        .quiet("no-charges", w::NO_CHARGES);
    if !result.open_units.is_zero() {
        b.small(
            "still-open",
            w::still_open(&units(result.open_units.abs())),
            Tone::Warn,
        );
    }
    if let Some(breaks) = &result.prices.breaks {
        for (i, found) in breaks.found.iter().enumerate() {
            b.small(
                &format!("break-{i}"),
                w::price_break(&day_words(&found.day), &found.causes),
                Tone::Warn,
            );
        }
        if !breaks.not_checked.is_empty() {
            b.quiet(
                "breaks-not-checked",
                w::breaks_not_checked(breaks.not_checked.len()),
            );
        }
    }
    if result.prices.without_trading > 0 {
        b.small(
            "without-trading",
            w::without_trading(result.prices.without_trading),
            Tone::Warn,
        );
    }
    for (i, (why, n)) in result.skipped.iter().chain(&result.refused).enumerate() {
        b.small(
            &format!("left-out-{i}"),
            w::not_made(*n, w::why_not(why)),
            Tone::Warn,
        );
    }
    if made > 0 {
        b.table("trades", trades(&result.trades));
    }
    if made > MOST_LISTED {
        b.quiet("last", w::last_shown(MOST_LISTED as u64, made as u64));
    }
    if !result.notes.is_empty() {
        b.heading("notes", w::NOTES, None);
        for (i, words) in result.notes.iter().enumerate() {
            b.quiet(&format!("note-{i}"), words);
        }
    }
    for (at, words) in [("errors", &result.errors), ("printed", &result.printed)] {
        if !words.trim().is_empty() {
            b.heading(&format!("{at}-title"), w::PRINTED, None).add(
                at,
                Part::Text {
                    text: words.chars().take(MOST_PRINTED).collect(),
                    tone: Tone::Muted,
                    small: true,
                    mono: true,
                },
            );
        }
    }
}

fn compared(b: &mut Builder, found: &TestComparison) {
    let tone = match found.label {
        TestLabel::Matches => Tone::Good,
        TestLabel::MatchesExcept => Tone::Warn,
        TestLabel::DoesNotMatch => Tone::Bad,
        TestLabel::NotCompared => Tone::Muted,
    };
    b.text(
        "verdict",
        w::verdict(found.label, found.same, found.theirs),
        tone,
    );
    if let Some(reason) = &found.reason {
        b.text("reason", w::likely(reason), Tone::Plain);
    }
    let figure = |words: &str, n: u64| {
        note(
            format!("{words} {}", en_in::number(n.into(), 0)),
            Tone::Muted,
        )
    };
    b.controls(
        "counts",
        vec![
            figure(w::SAME, found.same),
            figure(w::THEIRS, found.theirs),
            figure(w::OURS, found.ours),
        ],
    );
    if let Some(words) = w::outside(found.outside, found.still_open) {
        b.quiet("outside", words);
    }
    if found.differences.is_empty() {
        return;
    }
    let of = |trade: &Option<TestTrade>| {
        trade.as_ref().map_or_else(Cell::default, |t| {
            let side = match t.side {
                TestSide::Buy => w::LONG,
                TestSide::Sell => w::SHORT,
            };
            Cell {
                text: format!(
                    "{side} {} {}",
                    units(t.units),
                    w::at(&when(t.entry_time), &price(t.entry_price))
                ),
                note: Some(format!(
                    "{} {}",
                    w::COL_EXIT,
                    w::at(&when(t.exit_time), &price(t.exit_price))
                )),
                ..Cell::default()
            }
        })
    };
    b.heading(
        "differences",
        w::DIFFERENCES,
        Some(found.differences.len().to_string()),
    )
    .table(
        "differences-table",
        Table {
            columns: vec![
                column(w::COL_DIFFERS, 160.0, false),
                column(w::THEIRS, 320.0, true),
                column(w::OURS, 320.0, false),
            ],
            rows: found
                .differences
                .iter()
                .take(MOST_LISTED)
                .map(|d| vec![Cell::plain(w::differs(&d.kind)), of(&d.theirs), of(&d.ours)])
                .collect(),
        },
    );
}

/// The last trades, the newest first.
fn trades(trades: &[TestTrade]) -> Table {
    Table {
        columns: vec![
            column(
                w::COL_SIDE,
                if trades.iter().any(|t| t.symbol.is_some()) {
                    150.0
                } else {
                    60.0
                },
                false,
            ),
            figures(w::COL_UNITS, 80.0),
            Column {
                grow: true,
                ..figures(w::COL_ENTRY, 230.0)
            },
            figures(w::COL_EXIT, 250.0),
            column(w::COL_CLOSED, 170.0, false),
            Column {
                end: true,
                ..figures(w::COL_POINTS, 90.0)
            },
        ],
        rows: trades
            .iter()
            .rev()
            .take(MOST_LISTED)
            .map(|trade| {
                let made = points(trade);
                vec![
                    side(trade),
                    Cell::plain(units(trade.units)),
                    Cell::plain(w::at(&when(trade.entry_time), &price(trade.entry_price))),
                    Cell::plain(w::at(&when(trade.exit_time), &price(trade.exit_price))),
                    noted(
                        w::closed_by(trade.exit_reason.as_deref().unwrap_or_default()).to_owned(),
                        trade.without_trading.then(|| w::NOBODY_TRADED.to_owned()),
                        Tone::Muted,
                    ),
                    Cell::toned(
                        price(made),
                        if made.is_sign_negative() {
                            Tone::Bad
                        } else {
                            Tone::Good
                        },
                    ),
                ]
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_screens::tracking::page::{Control, Page};

    const TRADE: &str = r#"{"side":"sell","units":"3","entry_time":"2026-12-24T10:05:00+05:30","entry_price":"410.5","exit_time":"2026-12-24T10:10:00+05:30","exit_price":"408","exit_reason":"target"}"#;

    fn test(state: &str) -> StrategyTest {
        serde_json::from_str(&format!(r#"{{"id":4,{state}}}"#)).expect("reads")
    }

    fn result(more: &str) -> TestResult {
        serde_json::from_str(&format!(
            r#"{{"candles":75,"trades":[{TRADE}],"open_units":"0"{more}}}"#
        ))
        .expect("reads")
    }

    fn page(draw: impl FnOnce(&mut Builder)) -> Page {
        let mut b = Builder::window();
        draw(&mut b);
        b.finish()
    }

    fn part<'a>(page: &'a Page, id: &str) -> Option<&'a Part> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    #[::core::prelude::v1::test]
    fn a_trade_when_nobody_traded_is_named_and_marked() {
        let text = |result: &TestResult| {
            let mut b = Builder::window();
            found(&mut b, result);
            serde_json::to_string(&b.finish()).expect("json")
        };
        let mut quiet = result(r#","prices":{"without_trading":1}"#);
        assert!(text(&quiet).contains("1 trade was opened or closed"));
        assert!(!text(&quiet).contains(w::NOBODY_TRADED));
        quiet.trades[0].without_trading = true;
        assert!(text(&quiet).contains(w::NOBODY_TRADED));
        assert!(!text(&result("")).contains("nobody traded"));
    }

    #[::core::prelude::v1::test]
    fn a_trade_says_its_symbol_when_a_script_traded_several() {
        let text = |result: &TestResult| {
            let mut b = Builder::window();
            found(&mut b, result);
            serde_json::to_string(&b.finish()).expect("json")
        };
        let mut several = result("");
        assert!(!text(&several).contains("TCS"));
        several.trades[0].symbol = Some("TCS".to_owned());
        assert!(text(&several).contains(&format!("TCS · {}", w::SHORT)));
    }

    #[::core::prelude::v1::test]
    fn each_answer_leads_to_its_stage() {
        let told = |state: &str| stage_of(Ok(Tested::Told(test(state))));
        assert!(matches!(told(r#""state":"prices""#), Stage::Going(_)));
        assert!(matches!(told(r#""state":"running""#), Stage::Going(_)));
        assert!(matches!(
            told(r#""state":"stopped""#),
            Stage::Ended(why) if why == [w::STOPPED]
        ));
        assert!(matches!(
            told(r#""state":"failed","error":"history_sign_in_needed""#),
            Stage::Ended(why) if why == [w::failed("history_sign_in_needed")]
        ));
        let done = format!(
            r#""state":"done","result":{{"candles":1,"trades":[{TRADE}],"open_units":"0"}}"#
        );
        assert!(matches!(told(&done), Stage::Done(found) if found.trades.len() == 1));
        assert!(matches!(
            stage_of(Ok(Tested::NotThere)),
            Stage::Ended(why) if why == [w::NOT_THERE]
        ));
        assert!(matches!(
            stage_of(Err(LinkError::NotRunning)),
            Stage::Ended(why) if why == [w::LOST]
        ));
    }

    #[::core::prelude::v1::test]
    fn a_result_always_says_it_has_no_charges_and_leads_with_the_comparison() {
        let plain = page(|b| found(b, &result("")));
        assert!(part(&plain, "no-charges").is_some() && part(&plain, "verdict").is_none());
        let Some(Part::Table { table }) = part(&plain, "trades") else {
            panic!("no trades");
        };
        assert_eq!(table.rows[0][5].text, "2.50");
        let compared = page(|b| {
            found(
                b,
                &result(&format!(
                    r#","comparison":{{"label":"does_not_match","same":0,"theirs":1,"ours":1,"outside":0,"differences":[{{"kind":"only_theirs","theirs":{TRADE},"ours":null}}],"reason":"A guess."}}"#
                )),
            );
        });
        let at = |id: &str| compared.blocks.iter().position(|b| b.id == id);
        assert!(at("verdict") < at("reason") && at("reason") < at("made"));
        let Some(Part::Table { table }) = part(&compared, "differences-table") else {
            panic!("no differences");
        };
        assert!(!table.rows[0][1].text.is_empty() && table.rows[0][2].text.is_empty());
    }

    #[::core::prelude::v1::test]
    fn a_fall_that_was_nobodys_loss_is_said_before_the_trades() {
        let shown = page(|b| {
            found(
                b,
                &result(
                    r#","prices":{"rescaled":0,"breaks":{"found":[{"day":"2026-12-11","causes":["DEMERGER"]}],"not_checked":["2026-12-14"]}}"#,
                ),
            );
        });
        let Some(Part::Text { text, .. }) = part(&shown, "break-0") else {
            panic!("no warning");
        };
        assert!(
            text.contains("11 Dec 2026") && text.contains("DEMERGER"),
            "{text}"
        );
        assert!(part(&shown, "breaks-not-checked").is_some());
        let at = |id: &str| shown.blocks.iter().position(|b| b.id == id);
        assert!(at("break-0") < at("trades"));
    }

    #[::core::prelude::v1::test]
    fn a_script_waits_for_its_download_and_says_what_a_test_cannot_give() {
        let read = |text: &str| serde_json::from_str::<ScriptDownload>(text).expect("reads");
        let mut b = Builder::window();
        assert!(!download_page(
            &mut b,
            &read(r#"{"state":"absent","bytes":128900000}"#)
        ));
        let Some(Part::Controls { controls }) = b.finish().blocks.pop().map(|b| b.part) else {
            panic!("no button");
        };
        assert!(matches!(&controls[0], Control::Button { label, .. } if label == w::DOWNLOAD));
        assert!(download_page(
            &mut Builder::window(),
            &read(r#"{"state":"installed","bytes":1}"#)
        ));
        let ended = page(|b| {
            found(
                b,
                &result(r#","ended":{"not_possible":"the option chain"},"notes":["One symbol."]"#),
            );
        });
        assert!(matches!(
            part(&ended, "ended"),
            Some(Part::Text { text, .. }) if *text == w::not_possible("the option chain")
        ));
        assert!(part(&ended, "note-0").is_some());
    }
}
