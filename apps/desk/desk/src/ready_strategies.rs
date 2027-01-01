//! The Strategies window's Ready strategies page: trading rules to read and
//! copy, each with what came of its test. One that failed says so in the
//! list, where it is read and where a copy is saved.
//!
//! Nothing here starts one. A copy is saved once: when the answer is lost
//! the page says so and never sends it again by itself.

use flinttrade_desk_core::ready::{Kept as Shown, file, listed, rules, rupees, sentence};
use flinttrade_screens::tracking::{
    Action, Tone,
    board::{Cell, Column, Table},
    page::{Control, Look, Part},
};
use flinttrade_strategy::StrategyFile;
use flinttrade_view::en_in;
use flinttrade_view::engine::StrategySaved;
use flinttrade_view::evaluation::day_words;
use flinttrade_view::ready::{Ready, ReadyStrategies};
use flinttrade_view::system::{Line, Tone as Mark};
use flinttrade_view::words::{ready as w, strategies as sw};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        EngineLink, Reader,
        client::{Kept, LinkError, Tested},
    },
    page::{Builder, button, column, note, tab},
    strategies_window::new_body,
};

/// What the page's presses start with.
pub const PREFIX: &str = "ready:";

/// What the page posts, after [`PREFIX`].
mod press {
    pub const KEPT: &str = "kept:";
    pub const HIDE: &str = "hide-failed";
    pub const READ: &str = "read:";
    pub const BACK: &str = "back";
    pub const SAVE: &str = "save";
    pub const TEST: &str = "test";
    pub const AGAIN: &str = "again";
}

/// What the page asks of its window.
#[derive(Debug)]
pub enum Wants {
    /// Test this one.
    Test(Box<StrategyFile>),
    /// A copy of this name was saved: show the saved ones.
    Saved(String),
}

/// The list, as last read.
#[derive(Debug, Default)]
enum List {
    #[default]
    Reading,
    Read(ReadyStrategies),
    NotThere,
    Lost,
}

/// Where a save stands.
#[derive(Debug, Default, PartialEq, Eq)]
enum Save {
    #[default]
    Ready,
    Saving,
    /// Not saved, and why.
    Refused(Vec<String>),
    /// Whether it was saved is not known.
    Unknown,
}

/// What it draws, apart from the desk so it can be tried without one.
#[derive(Debug, Default)]
struct View {
    list: List,
    shown: Shown,
    hide_failed: bool,
    /// The code of the one that is read.
    open: Option<String>,
    save: Save,
}

/// The page's state.
pub struct ReadyPage {
    desk: Entity<Desk>,
    view: View,
    reading: Option<Task<()>>,
    /// A save on its way: never dropped for another.
    saving: Option<Task<()>>,
}

impl EventEmitter<Wants> for ReadyPage {}

fn id(id: &str) -> String {
    format!("{PREFIX}{id}")
}

impl ReadyPage {
    /// The page on the running desk.
    pub fn new(desk: Entity<Desk>) -> Self {
        Self {
            desk,
            view: View::default(),
            reading: None,
            saving: None,
        }
    }

    /// The page came up: the list is read once, for it never changes while
    /// the engine runs.
    pub fn show(&mut self, cx: &mut Context<'_, Self>) {
        if self.reading.is_none() && !matches!(self.view.list, List::Read(_)) {
            self.read(cx);
        }
    }

    /// The session changed: another engine may know others.
    pub fn session_changed(&mut self) {
        self.reading = None;
        self.view.list = List::Reading;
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

    fn read(&mut self, cx: &mut Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        self.view.list = List::Reading;
        let generation = reader.generation;
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.ready_strategies(&reader.session) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if let Err(error) = &answer {
                    this.failed(generation, error, cx);
                }
                this.view.list = match answer {
                    Ok(Tested::Told(all)) => List::Read(all),
                    Ok(Tested::NotThere) => List::NotThere,
                    _ => List::Lost,
                };
                cx.notify();
            });
        }));
    }

    /// Saves a copy of the one that is read, once.
    fn save(&mut self, cx: &mut Context<'_, Self>) {
        let (Some(copy), Some(reader)) = (self.view.copy(), self.reader(cx)) else {
            return;
        };
        if self.saving.is_some() {
            return;
        }
        self.view.save = Save::Saving;
        let (generation, body) = (reader.generation, new_body(&copy));
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.save_strategy(&reader.session, &body) });
        self.saving = Some(cx.spawn(async move |this, cx| {
            let answer = job.await;
            let _ = this.update(cx, |this, cx| {
                this.saving = None;
                if let Err(error) = &answer {
                    this.failed(generation, error, cx);
                }
                this.view.save = saved(answer);
                if this.view.save == Save::Ready {
                    this.view.open = None;
                    cx.emit(Wants::Saved(copy.name));
                }
                cx.notify();
            });
        }));
    }

    /// Takes a press, its id without [`PREFIX`].
    pub fn act(&mut self, action: Action, cx: &mut Context<'_, Self>) {
        match action {
            Action::Check { id, on } if id == press::HIDE => self.view.hide_failed = on,
            Action::Press { id } => match id.as_str() {
                press::SAVE => self.save(cx),
                press::AGAIN => self.read(cx),
                press::TEST => {
                    if let Some(file) = self.view.copy() {
                        cx.emit(Wants::Test(Box::new(file)));
                    }
                }
                id => self.view.press(id),
            },
            _ => {}
        }
        cx.notify();
    }

    /// The page. The caller has said that a session is needed when there is
    /// none.
    pub fn page(&self, b: &mut Builder) {
        self.view.draw(b);
    }
}

/// What the answer to a save comes to; [`Save::Ready`] when it is done.
fn saved(answer: Result<Kept<StrategySaved>, LinkError>) -> Save {
    match answer {
        Ok(Kept::Done(_)) => Save::Ready,
        Ok(Kept::Refused(why)) => Save::Refused(why.into_iter().collect()),
        Ok(Kept::NotKept) => Save::Refused(vec![
            sw::NOT_KEPT.to_owned(),
            sw::NOT_KEPT_DETAIL.to_owned(),
        ]),
        Ok(Kept::Unknown) => Save::Unknown,
        Err(_) => Save::Refused(Vec::new()),
    }
}

/// Green for money made, red for money lost.
const fn sign(value: i64) -> Tone {
    match value {
        0 => Tone::Plain,
        1.. => Tone::Good,
        _ => Tone::Bad,
    }
}

impl View {
    fn open(&self) -> Option<&Ready> {
        let (List::Read(all), Some(code)) = (&self.list, &self.open) else {
            return None;
        };
        all.strategies.iter().find(|ready| ready.code == *code)
    }

    /// The one that is read, as a file to save or test.
    fn copy(&self) -> Option<StrategyFile> {
        self.open().and_then(file)
    }

    fn press(&mut self, id: &str) {
        if let Some(code) = id.strip_prefix(press::KEPT) {
            if let Some((kept, _)) = Shown::EVERY.iter().find(|(_, words)| *words == code) {
                self.shown = *kept;
            }
        } else if let Some(code) = id.strip_prefix(press::READ) {
            self.open = Some(code.to_owned());
            self.save = Save::Ready;
        } else if id == press::BACK && self.save != Save::Saving {
            self.open = None;
        }
    }

    fn draw(&self, b: &mut Builder) {
        if let Some(ready) = self.open() {
            return self.one(b, ready);
        }
        b.place("ready").title("title", w::TITLE);
        let trouble = match &self.list {
            List::Read(all) => return self.list(b, all),
            List::Reading => {
                b.quiet("reading", w::READING);
                return;
            }
            List::NotThere => w::NOT_THERE,
            List::Lost => w::LOST,
        };
        b.warning("trouble", trouble).controls(
            "again",
            vec![button(
                &id(press::AGAIN),
                sw::TRY_AGAIN,
                Look::Outline,
                false,
            )],
        );
    }

    fn list(&self, b: &mut Builder, all: &ReadyStrategies) {
        let on = &all.tested_on;
        let passed = all.strategies.iter().filter(|r| r.result.passed).count();
        b.quiet(
            "detail",
            w::detail(
                all.strategies.len(),
                on.shares.len(),
                &day_words(&on.from),
                &day_words(&on.to),
                &rupees(on.money_each),
            ),
        )
        .text(
            "verdict",
            w::verdict(passed, all.strategies.len()),
            if passed == 0 { Tone::Warn } else { Tone::Plain },
        );
        let tabs = Shown::EVERY.iter().map(|(kept, words)| {
            tab(
                &id(&format!("{}{words}", press::KEPT)),
                words,
                *kept == self.shown,
            )
        });
        let hide = Control::Switch {
            id: id(press::HIDE),
            label: w::HIDE_FAILED.to_owned(),
            on: self.hide_failed,
        };
        b.controls("shown", tabs.chain([hide]).collect());
        let shown = listed(all, self.shown, self.hide_failed);
        if shown.is_empty() {
            b.empty("none", w::NONE_LEFT, w::NONE_LEFT_DETAIL);
            return;
        }
        b.table("list", table(&shown))
            .quiet("list-detail", w::LIST_DETAIL);
    }

    fn one(&self, b: &mut Builder, ready: &Ready) {
        let (result, file) = (&ready.result, file(ready));
        let verdict = |b: &mut Builder, at: &str| {
            if result.passed {
                b.quiet(at, w::PASSED_DETAIL);
            } else {
                b.warning(at, w::why_failed(&result.failed));
            }
        };
        b.place("ready-one")
            .controls(
                "back",
                vec![button(&id(press::BACK), w::BACK, Look::Ghost, false)],
            )
            .title("title", &ready.name);
        verdict(b, "verdict");
        b.tiles("figures", &figures(ready))
            .heading("works", w::WORKS, None)
            .text("works-text", sentence(&ready.works), Tone::Plain)
            .heading("loses", w::LOSES, None)
            .text("loses-text", sentence(&ready.loses), Tone::Plain)
            .heading("rules", w::RULES, None)
            .add(
                "rules-text",
                Part::Text {
                    text: rules(ready).to_owned(),
                    tone: Tone::Plain,
                    small: true,
                    mono: true,
                },
            );
        if file.is_none() {
            b.warning("too-new", w::TOO_NEW);
            return;
        }
        match &self.save {
            Save::Refused(why) => {
                b.small("not-saved", sw::NOT_SAVED, Tone::Bad);
                for (i, words) in why.iter().enumerate() {
                    b.small(&format!("not-saved-{i}"), words, Tone::Bad);
                }
            }
            Save::Unknown => {
                b.warning("save-unknown", sw::SAVE_UNKNOWN);
            }
            Save::Ready | Save::Saving => {}
        }
        // Again beside the buttons: the rules are long.
        verdict(b, "before-save");
        let saving = self.save == Save::Saving;
        b.controls(
            "go",
            vec![
                button(
                    &id(press::SAVE),
                    if saving { w::SAVING } else { w::SAVE },
                    Look::Outline,
                    saving,
                ),
                button(&id(press::TEST), w::TEST, Look::Outline, saving),
                note(w::SAVE_DETAIL, Tone::Muted),
            ],
        );
    }
}

fn figures(ready: &Ready) -> Vec<Line> {
    let result = &ready.result;
    let line = |label, value, tone| Line {
        label,
        value,
        tone,
        detail: None,
    };
    let money = |value| match sign(value) {
        Tone::Good => Mark::Good,
        Tone::Bad => Mark::Bad,
        _ => Mark::Plain,
    };
    vec![
        line(w::NET, rupees(result.net), money(result.net)),
        line(
            if ready.closes_each_day {
                w::EACH_DAY
            } else {
                w::HOLDING
            },
            rupees(result.simple),
            money(result.simple),
        ),
        line(w::RANDOM, w::part(result.random_did_better), Mark::Plain),
        line(
            w::TRADES,
            en_in::number(result.trades.into(), 0),
            Mark::Plain,
        ),
    ]
}

fn table(shown: &[&Ready]) -> Table {
    let figures = |title: &str, width: f32| Column {
        numbers: true,
        end: true,
        ..column(title, width, false)
    };
    Table {
        columns: vec![
            column(w::COL_NAME, 220.0, true),
            column(w::COL_CHECKS, 150.0, false),
            figures(w::COL_NET, 130.0),
            figures(w::COL_SIMPLE, 140.0),
            figures(w::COL_TRADES, 80.0),
            Column {
                end: true,
                ..column("", 70.0, false)
            },
        ],
        rows: shown
            .iter()
            .map(|ready| {
                let result = &ready.result;
                vec![
                    Cell::plain(ready.name.clone()),
                    if result.passed {
                        Cell::toned(w::PASSED, Tone::Good)
                    } else {
                        Cell::toned(w::failed(result.failed.len()), Tone::Bad)
                    },
                    Cell::toned(rupees(result.net), sign(result.net)),
                    Cell::toned(rupees(result.simple), Tone::Muted),
                    Cell::plain(en_in::number(result.trades.into(), 0)),
                    Cell {
                        text: w::OPEN.to_owned(),
                        press: Some(id(&format!("{}{}", press::READ, ready.code))),
                        ..Cell::default()
                    },
                ]
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests::{buttons, drawn, words};

    fn view() -> View {
        let ready = |code: &str, passed: bool, text: &str| {
            serde_json::json!({
                "code": code, "name": code, "works": "It waits.", "loses": "In a flat market.",
                "candle": "1d", "closes_each_day": false, "text": text,
                "result": {"passed": passed,
                           "failed": if passed { vec![] } else { vec!["random_entries", "many_tries"] },
                           "trades": 1_180, "net": -329_820, "simple": 508_879,
                           "beats_simple": false, "random_did_better": 0.994}
            })
        };
        let text = "strategy(\"Up\", candle=\"1d\", holding=\"overnight\")\n\n\
                    def on_candle():\n    if position == 0 and close > open:\n        \
                    buy(equity_percent=95)\n";
        let all = serde_json::json!({
            "tested_on": {"from": "2023-01-11", "to": "2025-12-31", "shares": ["ITC", "TCS"],
                          "money_each": 100_000},
            "strategies": [ready("up", false, text), ready("newer", true, "from a newer one")]
        });
        View {
            list: List::Read(serde_json::from_value(all).expect("reads")),
            ..View::default()
        }
    }

    #[::core::prelude::v1::test]
    fn a_failed_strategy_says_so_in_the_list_and_beside_save() {
        let mut view = view();
        let said = words(&drawn(|b| view.draw(b)));
        assert!(said.contains(&w::failed(2)), "{said:?}");
        assert!(said.contains(&"-₹3,29,820".to_owned()), "{said:?}");
        assert!(said.contains(&w::verdict(1, 2)));

        view.press("read:up");
        let page = drawn(|b| view.draw(b));
        let why = w::why_failed(&["random_entries".into(), "many_tries".into()]);
        let said = words(&page);
        assert_eq!(said.iter().filter(|s| **s == why).count(), 2);
        let save = said.iter().position(|s| s == w::SAVE).expect("a button");
        assert_eq!(said[save - 1], why, "directly above it");
        assert!(said.contains(&"99.4%".to_owned()));
    }

    #[::core::prelude::v1::test]
    fn the_switch_hides_the_failed_ones_and_says_how_to_see_them() {
        let mut view = view();
        view.hide_failed = true;
        let said = words(&drawn(|b| view.draw(b)));
        assert!(!said.contains(&"up".to_owned()) && said.contains(&"newer".to_owned()));
        view.press(&format!("kept:{}", w::SAME_DAY));
        let said = words(&drawn(|b| view.draw(b)));
        assert!(said.contains(&w::NONE_LEFT_DETAIL.to_owned()));
    }

    #[::core::prelude::v1::test]
    fn rules_this_desk_cannot_read_offer_no_copy() {
        let mut view = view();
        view.press("read:newer");
        assert!(view.copy().is_none());
        assert_eq!(buttons(&drawn(|b| view.draw(b))), [id(press::BACK)]);
        view.press("read:up");
        assert_eq!(view.copy().expect("reads").name, "Up");
    }

    #[::core::prelude::v1::test]
    fn a_lost_answer_to_a_save_is_said_and_not_sent_again() {
        let mut view = view();
        view.press("read:up");
        view.save = saved(Ok(Kept::Unknown));
        assert!(words(&drawn(|b| view.draw(b))).contains(&sw::SAVE_UNKNOWN.to_owned()));
        view.save = Save::Saving;
        view.press(press::BACK);
        assert!(view.open.is_some(), "the page waits for the answer");
    }
}
