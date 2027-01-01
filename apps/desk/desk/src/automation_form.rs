//! The Automation window's forms: a strategy's schedule and a scan alert,
//! each made, changed or removed. What a form asks of the engine is
//! [`flinttrade_desk_core::automate`]; the window sends it.

use std::time::Duration;

use flinttrade_core::scan::condition::Operator;
use flinttrade_desk_core::automate::{
    AlertForm, CANDLES, Change, Draft, KINDS, LISTS, Level, OWN, ScheduleForm, offered,
};
use flinttrade_desk_core::share_find;
use flinttrade_desk_core::strategy_run::Traded;
use flinttrade_screens::tracking::{
    Action, Tone,
    board::{Cell, Table},
    page::{Control, Field, Look, NotedField},
};
use flinttrade_view::automation::condition;
use flinttrade_view::engine::{PriceShare, ScanAlert, StrategySchedule};
use flinttrade_view::words::{self, automation as w, strategy_run as rw, strategy_test as tw};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        Reader,
        client::{BrokerRead, Kept},
    },
    page::{Builder, button, column, tab},
    strategy_runner,
};

/// What a form's presses and boxes start with.
pub const PREFIX: &str = "form:";
/// How long after the last keystroke a share is looked up.
const TYPING_PAUSE: Duration = Duration::from_millis(250);

/// What a form posts, after [`PREFIX`].
mod press {
    pub const SAVE: &str = "save";
    pub const CANCEL: &str = "cancel";
    pub const DELETE: &str = "delete";
    pub const SURE: &str = "delete-sure";
    pub const KEEP: &str = "keep";

    pub const STRATEGY: &str = "strategy:";
    pub const TRADED: &str = "traded:";
    pub const SHARE: &str = "share:";
    pub const FIND: &str = "find";
    pub const PRODUCT: &str = "product:";
    pub const MONEY: &str = "money";
    pub const START: &str = "start";
    pub const STOP: &str = "stop";
    pub const DAY: &str = "day:";
    pub const CLOSE: &str = "close";
    pub const ACCEPT: &str = "accept:";

    pub const NAME: &str = "name";
    pub const LIST: &str = "list:";
    pub const SYMBOLS: &str = "symbols";
    pub const EXCHANGE: &str = "exchange:";
    pub const CANDLES: &str = "candles:";
    pub const EVERY: &str = "every";
    pub const QUIET: &str = "quiet";
    pub const KIND: &str = "kind:";
    pub const OPERATOR: &str = "operator:";
    pub const LEVEL: &str = "level";
    pub const HIGH: &str = "high";
    pub const SETTING: &str = "setting:";
    pub const ADD: &str = "add";
    pub const TAKE_OFF: &str = "take-off:";
}

/// What a press asks the window to do.
#[derive(Debug, PartialEq)]
pub enum Asks {
    /// Nothing: only the form changed.
    Nothing,
    /// Send this.
    Send(Change),
    /// Leave the form.
    Leave,
}

/// The saved strategies to choose from.
#[derive(Debug, Default)]
enum Saved {
    #[default]
    Reading,
    Read(Vec<(i64, String)>),
    Unread,
}

/// Which form.
#[derive(Debug)]
enum What {
    Alert(AlertForm),
    Schedule(ScheduleForm),
}

/// An open form.
pub struct Form {
    shown: Shown,
    saved: Option<Task<()>>,
    finding: Option<Task<()>>,
}

/// What it draws, apart from the desk so it can be tried without one.
#[derive(Debug)]
struct Shown {
    what: What,
    saved: Saved,
    /// What the desk's charts and tickets show, and the index futures.
    on_screen: Vec<Traded>,
    found: Vec<PriceShare>,
    fault: Option<String>,
    /// Delete was pressed once.
    sure: bool,
    /// Moves when the condition's boxes should take their text.
    reset: u64,
}

fn id(id: &str) -> String {
    format!("{PREFIX}{id}")
}

impl Form {
    fn new(what: What) -> Self {
        Self {
            shown: Shown {
                what,
                saved: Saved::default(),
                on_screen: Vec::new(),
                found: Vec::new(),
                fault: None,
                sure: false,
                reset: 0,
            },
            saved: None,
            finding: None,
        }
    }

    /// The form of a scan alert: `alert`'s, or a new one's.
    pub fn alert(alert: Option<&ScanAlert>) -> Self {
        Self::new(What::Alert(alert.map(AlertForm::of).unwrap_or_default()))
    }

    /// The form of a schedule: `schedule`'s, or a new one's. Reads the saved
    /// strategies with `reader`.
    pub fn schedule<V: 'static>(
        schedule: Option<&StrategySchedule>,
        desk: &Entity<Desk>,
        reader: Reader,
        form_of: fn(&mut V) -> Option<&mut Self>,
        cx: &mut Context<'_, V>,
    ) -> Self {
        let form = schedule.map(ScheduleForm::of).unwrap_or_default();
        let mut new = Self::new(What::Schedule(form));
        new.shown.on_screen = strategy_runner::offered(desk, cx);
        new.saved = Some(cx.spawn(async move |this, cx| {
            let answer = cx
                .background_executor()
                .spawn(async move { reader.client.strategy_files(&reader.session) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = form_of(this) {
                    form.shown.saved = match answer {
                        Ok(Kept::Done(files)) => Saved::Read(
                            files
                                .strategies
                                .into_iter()
                                .map(|one| (one.id, one.name))
                                .collect(),
                        ),
                        _ => Saved::Unread,
                    };
                }
                cx.notify();
            });
        }));
        new
    }

    /// Takes the answer to what was sent, when it was not done.
    pub fn not_done(&mut self, why: String) {
        self.shown.fault = Some(why);
        self.shown.sure = false;
    }

    /// Takes a press or typing, its id without [`PREFIX`]. Shares are looked
    /// up with `reader`.
    pub fn act<V: 'static>(
        &mut self,
        action: &Action,
        reader: Option<Reader>,
        form_of: fn(&mut V) -> Option<&mut Self>,
        cx: &mut Context<'_, V>,
    ) -> Asks {
        if let Action::Field { id, text } = action
            && id == press::FIND
        {
            self.find(text, reader, form_of, cx);
        }
        self.shown.act(action)
    }

    fn find<V: 'static>(
        &mut self,
        text: &str,
        reader: Option<Reader>,
        form_of: fn(&mut V) -> Option<&mut Self>,
        cx: &mut Context<'_, V>,
    ) {
        self.finding = None;
        let (Some(text), Some(reader)) = (share_find::query(text), reader) else {
            self.shown.found.clear();
            return;
        };
        self.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let answer = cx
                .background_executor()
                .spawn(async move { reader.client.find_shares(&reader.session, &text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = form_of(this) {
                    form.shown.found = match answer {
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

    /// Draws it.
    pub fn page(&self, b: &mut Builder, busy: bool) {
        self.shown.draw(b, busy);
    }
}

impl Shown {
    fn act(&mut self, action: &Action) -> Asks {
        self.fault = None;
        match action {
            Action::Field { id, text } => self.typed(id, text),
            Action::Check { id, on } => {
                if let What::Schedule(form) = &mut self.what {
                    if id == press::CLOSE {
                        form.close = *on;
                    } else if let Some(code) = id.strip_prefix(press::ACCEPT)
                        && form.accepted.contains(code) != *on
                    {
                        form.accept(code);
                    }
                }
            }
            Action::Press { id } => return self.press(id),
            _ => {}
        }
        Asks::Nothing
    }

    fn typed(&mut self, id: &str, text: &str) {
        let into = match (&mut self.what, id) {
            (What::Schedule(form), press::MONEY) => &mut form.asked.money,
            (What::Schedule(form), press::START) => &mut form.start,
            (What::Schedule(form), press::STOP) => &mut form.stop,
            (What::Alert(form), press::NAME) => &mut form.name,
            (What::Alert(form), press::SYMBOLS) => &mut form.symbols,
            (What::Alert(form), press::EVERY) => &mut form.every,
            (What::Alert(form), press::QUIET) => &mut form.quiet,
            (What::Alert(form), id) => {
                let Some(draft) = &mut form.draft else { return };
                // The boxes' ids end with what the condition measures.
                let id = id.split('/').next().unwrap_or_default();
                match id {
                    press::LEVEL => &mut draft.level,
                    press::HIGH => &mut draft.high,
                    id => {
                        let setting = id.strip_prefix(press::SETTING);
                        let known = draft.kind().settings.iter();
                        let Some((key, ..)) =
                            known.into_iter().find(|(key, ..)| setting == Some(key))
                        else {
                            return;
                        };
                        draft.settings.entry(key).or_default()
                    }
                }
            }
            _ => return,
        };
        text.clone_into(into);
    }

    fn change(&mut self) -> Result<Change, String> {
        match &mut self.what {
            What::Alert(form) => form.change(),
            What::Schedule(form) => form.change(),
        }
    }

    fn removal(&self) -> Option<Change> {
        match &self.what {
            What::Alert(form) => form.id.map(Change::RemoveAlert),
            What::Schedule(form) => form.id.map(Change::RemoveSchedule),
        }
    }

    fn press(&mut self, id: &str) -> Asks {
        match id {
            press::SAVE => {
                self.sure = false;
                match self.change() {
                    Ok(change) => return Asks::Send(change),
                    Err(words) => self.fault = Some(words),
                }
            }
            press::CANCEL => return Asks::Leave,
            press::DELETE => self.sure = true,
            press::KEEP => self.sure = false,
            press::SURE => {
                if let Some(change) = self.removal().filter(|_| self.sure) {
                    return Asks::Send(change);
                }
            }
            id => match &mut self.what {
                What::Alert(form) => {
                    if let Err(words) = press_alert(form, id) {
                        self.fault = Some(words);
                    } else if id == press::ADD || id.starts_with(press::KIND) {
                        self.reset += 1;
                    }
                }
                What::Schedule(form) => {
                    if let Some(strategy) = id.strip_prefix(press::STRATEGY) {
                        if let Ok(strategy) = strategy.parse() {
                            form.choose(strategy);
                        }
                    } else if let Some(at) = id.strip_prefix(press::TRADED) {
                        let chosen = at
                            .parse::<usize>()
                            .ok()
                            .and_then(|at| self.on_screen.get(at));
                        if let Some(traded) = chosen {
                            form.asked.trade(traded.clone());
                        }
                    } else if let Some(at) = id.strip_prefix(press::SHARE) {
                        let chosen = at.parse::<usize>().ok().and_then(|at| self.found.get(at));
                        if let Some(share) = chosen {
                            form.asked.trade(Traded {
                                exchange: share.exchange.clone(),
                                symbol: share.symbol.clone(),
                            });
                        }
                    } else if let Some(code) = id.strip_prefix(press::PRODUCT) {
                        form.asked.hold(code);
                    } else if let Some(code) = id.strip_prefix(press::DAY) {
                        form.day(code);
                    }
                }
            },
        }
        Asks::Nothing
    }

    fn draw(&self, b: &mut Builder, busy: bool) {
        match &self.what {
            What::Alert(form) => self.alert(b, form),
            What::Schedule(form) => self.schedule(b, form),
        }
        if let Some(words) = &self.fault {
            b.small("form-fault", words, Tone::Bad);
        }
        if self.sure {
            b.controls(
                "form-sure",
                vec![
                    button(&id(press::KEEP), w::KEEP, Look::Outline, busy),
                    button(&id(press::SURE), w::DELETE_SURE, Look::Outline, busy),
                ],
            );
            return;
        }
        let save = if busy { w::SAVING } else { w::SAVE };
        let mut go = vec![
            button(&id(press::SAVE), save, Look::Primary, busy),
            button(&id(press::CANCEL), w::CANCEL, Look::Ghost, busy),
        ];
        if self.removal().is_some() {
            go.push(button(&id(press::DELETE), w::DELETE, Look::Ghost, busy));
        }
        b.controls("form-go", go);
    }

    fn schedule(&self, b: &mut Builder, form: &ScheduleForm) {
        let title = if form.id.is_some() {
            w::CHANGE_SCHEDULE
        } else {
            w::NEW_SCHEDULE
        };
        b.place("form-schedule")
            .title("title", title)
            .text("form-practice", rw::PRACTICE_ONLY, Tone::Plain)
            .heading("form-which", w::WHICH_STRATEGY, None);
        match &self.saved {
            Saved::Reading => {
                b.quiet("form-saved", w::READING_SAVED);
            }
            Saved::Unread => {
                b.warning("form-saved", w::SAVED_UNREAD);
            }
            Saved::Read(saved) if saved.is_empty() => {
                b.quiet("form-saved", w::NONE_SAVED);
            }
            Saved::Read(saved) => {
                let strategies = saved.iter().map(|(number, name)| {
                    tab(
                        &id(&format!("{}{number}", press::STRATEGY)),
                        name,
                        form.strategy == Some(*number),
                    )
                });
                b.controls("form-strategies", strategies.collect());
            }
        }
        self.traded(b, form);
        b.heading("form-times", w::COL_WHEN, None).pair(
            "form-time-boxes",
            vec![
                boxed(press::START, w::STARTS_AT, &form.start, w::TIME_NOTE, 0),
                boxed(press::STOP, w::STOPS_AT, &form.stop, w::TIME_NOTE, 0),
            ],
        );
        b.heading("form-days", w::ON_DAYS, None)
            .controls(
                "form-day-tabs",
                w::DAYS
                    .iter()
                    .map(|(code, day)| {
                        let at = id(&format!("{}{code}", press::DAY));
                        tab(&at, day, form.days.contains(code))
                    })
                    .collect(),
            )
            .quiet("form-days-note", w::DAYS_NOTE)
            .controls(
                "form-close",
                vec![Control::Switch {
                    id: id(press::CLOSE),
                    label: w::CLOSE_TOO.to_owned(),
                    on: form.close,
                }],
            )
            .quiet("form-close-note", w::CLOSE_NOTE)
            .heading("form-accept", w::START_ANYWAY, None);
        for (code, label) in w::ACCEPTED {
            b.controls(
                &format!("form-accept-{code}"),
                vec![Control::Switch {
                    id: id(&format!("{}{code}", press::ACCEPT)),
                    label: label.to_owned(),
                    on: form.accepted.contains(code),
                }],
            );
        }
        b.quiet("form-accept-note", w::START_ANYWAY_NOTE);
    }

    fn traded(&self, b: &mut Builder, form: &ScheduleForm) {
        let chosen = form.asked.traded.as_ref();
        b.heading("form-trades", tw::TRADES, None);
        let mut offered: Vec<Control> = self
            .on_screen
            .iter()
            .enumerate()
            .map(|(at, traded)| {
                tab(
                    &id(&format!("{}{at}", press::TRADED)),
                    &traded.symbol,
                    chosen == Some(traded),
                )
            })
            .collect();
        if let Some(traded) = chosen.filter(|traded| !self.on_screen.contains(traded)) {
            offered.push(tab(&id("chosen"), &traded.symbol, true));
        }
        if !offered.is_empty() {
            b.controls("form-on-screen", offered);
        }
        b.field(
            &id(press::FIND),
            Field {
                hint: rw::FIND.to_owned(),
                width: Some(420.0),
                ..Field::default()
            },
        );
        if !self.found.is_empty() {
            let shares = self.found.iter().enumerate().map(|(at, share)| {
                tab(
                    &id(&format!("{}{at}", press::SHARE)),
                    &format!("{} {}", share.symbol, share.exchange),
                    chosen
                        .is_some_and(|t| t.symbol == share.symbol && t.exchange == share.exchange),
                )
            });
            b.controls("form-found", shares.collect());
        }
        b.quiet("form-contract", rw::CONTRACT_DETAIL);
        if let Some(traded) = chosen {
            let held = form.asked.product;
            let own = std::iter::once(("", rw::PRODUCT_OWN, held.is_none()));
            let products = traded.products();
            let offered = products
                .iter()
                .map(|(code, words)| (*code, *words, held == Some(*code)));
            b.heading("form-product", rw::PRODUCT, None)
                .controls(
                    "form-products",
                    own.chain(offered)
                        .map(|(code, words, on)| {
                            tab(&id(&format!("{}{code}", press::PRODUCT)), words, on)
                        })
                        .collect(),
                )
                .quiet("form-product-note", traded.products_detail());
        }
        b.pair(
            "form-money",
            vec![boxed(
                press::MONEY,
                rw::MONEY,
                &form.asked.money,
                rw::MONEY_DETAIL,
                0,
            )],
        );
    }

    fn alert(&self, b: &mut Builder, form: &AlertForm) {
        let title = if form.id.is_some() {
            w::CHANGE_ALERT
        } else {
            w::NEW_ALERT
        };
        b.place("form-alert")
            .title("title", title)
            .pair(
                "form-name",
                vec![NotedField {
                    note: None,
                    ..boxed(press::NAME, w::NAME, &form.name, "", 0)
                }],
            )
            .heading("form-shares", w::WHICH_SHARES, None)
            .controls(
                "form-lists",
                LISTS
                    .iter()
                    .map(|(code, words)| {
                        tab(
                            &id(&format!("{}{code}", press::LIST)),
                            words,
                            form.list == *code,
                        )
                    })
                    .collect(),
            );
        if form.list == OWN {
            b.field(
                &id(press::SYMBOLS),
                Field {
                    label: Some(w::SYMBOLS.to_owned()),
                    value: Some(form.symbols.clone()),
                    lines: Some(2),
                    ..Field::default()
                },
            );
        }
        b.controls(
            "form-exchanges",
            ["NSE", "BSE"]
                .iter()
                .map(|code| {
                    let at = id(&format!("{}{code}", press::EXCHANGE));
                    tab(&at, code, form.exchange == *code)
                })
                .collect(),
        )
        .heading("form-candles", w::CANDLES, None)
        .controls(
            "form-candle-tabs",
            CANDLES
                .iter()
                .map(|code| {
                    let at = id(&format!("{}{code}", press::CANDLES));
                    tab(&at, &w::timeframe(code), form.candles == *code)
                })
                .collect(),
        )
        .quiet("form-candles-note", w::CANDLES_NOTE)
        .heading("form-conditions", w::ALL_OF, None);
        if form.conditions.is_empty() {
            b.quiet("form-no-condition", w::NO_CONDITION);
        } else {
            let rows = form.conditions.iter().enumerate().map(|(at, one)| {
                let take_off = id(&format!("{}{at}", press::TAKE_OFF));
                vec![
                    Cell::plain(condition(one)),
                    Cell::press(w::TAKE_OFF, take_off),
                ]
            });
            b.table(
                "form-condition-rows",
                Table {
                    columns: vec![column("", 320.0, true), column("", 100.0, false)],
                    rows: rows.collect(),
                },
            );
        }
        b.heading("form-add", w::ADD_CONDITION, None).controls(
            "form-kinds",
            KINDS
                .iter()
                .map(|kind| {
                    let drafted = form.draft.as_ref().map(|draft| draft.indicator);
                    tab(
                        &id(&format!("{}{}", press::KIND, kind.indicator.code())),
                        words::scan_indicator(kind.indicator),
                        drafted == Some(kind.indicator),
                    )
                })
                .collect(),
        );
        if let Some(draft) = &form.draft {
            self.draft(b, draft);
        }
        b.pair(
            "form-minutes",
            vec![
                boxed(press::EVERY, w::EVERY, &form.every, w::EVERY_NOTE, 0),
                boxed(press::QUIET, w::QUIET, &form.quiet, w::QUIET_NOTE, 0),
            ],
        );
    }

    fn draft(&self, b: &mut Builder, draft: &Draft) {
        let kind = draft.kind();
        let code = kind.indicator.code();
        b.controls(
            "form-operators",
            kind.operators
                .iter()
                .map(|&operator| {
                    tab(
                        &id(&format!("{}{}", press::OPERATOR, operator.code())),
                        offered(kind, operator),
                        operator == draft.operator,
                    )
                })
                .collect(),
        );
        // Each kind has boxes of its own, so none shows another's text.
        let own = |at: &str| format!("{at}/{code}");
        let between = draft.operator == Operator::Between;
        let mut boxes = Vec::new();
        match kind.level {
            Level::Own => {}
            Level::Written(label) if between => {
                boxes.push(boxed(
                    &own(press::LEVEL),
                    w::LOW,
                    &draft.level,
                    label,
                    self.reset,
                ));
                boxes.push(boxed(
                    &own(press::HIGH),
                    w::HIGH,
                    &draft.high,
                    label,
                    self.reset,
                ));
            }
            Level::Written(label) => {
                boxes.push(boxed(
                    &own(press::LEVEL),
                    label,
                    &draft.level,
                    "",
                    self.reset,
                ));
            }
            Level::Price => boxes.push(boxed(
                &own(press::LEVEL),
                w::LEVEL,
                &draft.level,
                w::PRICE_NOTE,
                self.reset,
            )),
        }
        for (key, label, usual) in kind.settings {
            let written = draft.settings.get(key).map_or(*usual, String::as_str);
            let at = own(&format!("{}{key}", press::SETTING));
            boxes.push(boxed(&at, label, written, "", self.reset));
        }
        if !boxes.is_empty() {
            let shape = if between { "between" } else { "one" };
            b.pair(&format!("form-draft-{code}-{shape}"), boxes);
        }
        b.controls(
            "form-add-it",
            vec![button(&id(press::ADD), w::ADD_IT, Look::Outline, false)],
        );
    }
}

/// Takes a press on a scan alert's form.
fn press_alert(form: &mut AlertForm, id: &str) -> Result<(), String> {
    if let Some(code) = id.strip_prefix(press::LIST) {
        code.clone_into(&mut form.list);
    } else if let Some(code) = id.strip_prefix(press::EXCHANGE) {
        code.clone_into(&mut form.exchange);
    } else if let Some(code) = id.strip_prefix(press::CANDLES) {
        code.clone_into(&mut form.candles);
    } else if let Some(code) = id.strip_prefix(press::KIND) {
        form.draft(code);
    } else if let Some(code) = id.strip_prefix(press::OPERATOR) {
        if let (Some(draft), Some(operator)) = (&mut form.draft, Operator::from_code(code)) {
            draft.operator = operator;
        }
    } else if let Some(at) = id.strip_prefix(press::TAKE_OFF) {
        if let Some(at) = at.parse().ok().filter(|at| *at < form.conditions.len()) {
            form.conditions.remove(at);
        }
    } else if id == press::ADD {
        return form.add();
    }
    Ok(())
}

/// A box with its text and a note under it.
fn boxed(at: &str, label: &str, value: &str, note: &str, reset: u64) -> NotedField {
    NotedField {
        id: id(at),
        field: Field {
            label: Some(label.to_owned()),
            value: Some(value.to_owned()),
            reset,
            width: Some(260.0),
            ..Field::default()
        },
        note: (!note.is_empty()).then(|| note.to_owned()),
    }
}

#[cfg(test)]
mod tests {
    use flinttrade_screens::tracking::page::{Page, Part as Block};

    use super::*;

    fn press(form: &mut Shown, id: &str) -> Asks {
        form.act(&Action::Press { id: id.to_owned() })
    }

    fn typed(form: &mut Shown, id: &str, text: &str) {
        let asks = form.act(&Action::Field {
            id: id.to_owned(),
            text: text.to_owned(),
        });
        assert_eq!(asks, Asks::Nothing);
    }

    fn drawn(form: &Shown) -> Page {
        let mut b = Builder::window();
        form.draw(&mut b, false);
        b.finish()
    }

    /// Every id the page can post, without the form's prefix.
    fn posts(page: &Page) -> Vec<String> {
        let mut ids = Vec::new();
        for block in &page.blocks {
            match &block.part {
                Block::Controls { controls } => {
                    ids.extend(controls.iter().filter_map(|c| match c {
                        Control::Button { id, .. } | Control::Tab { id, .. } => Some(id.clone()),
                        Control::Switch { id, .. } => Some(id.clone()),
                        Control::Note { .. } => None,
                    }))
                }
                Block::Pair { boxes } => ids.extend(boxes.iter().map(|one| one.id.clone())),
                Block::Field { .. } => ids.push(block.id.clone()),
                Block::Table { table } => {
                    ids.extend(table.rows.iter().flatten().filter_map(|c| c.press.clone()));
                }
                _ => {}
            }
        }
        ids.iter()
            .map(|id| id.strip_prefix(PREFIX).expect("a form's id").to_owned())
            .collect()
    }

    #[::core::prelude::v1::test]
    fn an_alert_is_made_from_what_the_page_offers() {
        let mut form = Form::alert(None).shown;
        typed(&mut form, "name", "Strong today");
        for id in ["list:niftybank", "candles:15m", "kind:rsi"] {
            assert!(posts(&drawn(&form)).contains(&id.to_owned()), "{id}");
            press(&mut form, id);
        }
        assert!(posts(&drawn(&form)).contains(&"level/rsi".to_owned()));
        typed(&mut form, "level/rsi", "70");
        typed(&mut form, "setting:period/rsi", "9");
        press(&mut form, "add");
        assert!(posts(&drawn(&form)).contains(&"take-off:0".to_owned()));
        let Asks::Send(Change::AddAlert(body)) = press(&mut form, "save") else {
            panic!("a new alert: {:?}", form.fault);
        };
        assert_eq!(body["universe"], "niftybank");
        assert_eq!(body["timeframe"], "15m");
        assert_eq!(body["conditions"][0]["params"]["period"], 9);
        press(&mut form, "take-off:0");
        assert_eq!(press(&mut form, "save"), Asks::Nothing);
        assert_eq!(form.fault.as_deref(), Some(w::NEEDS_CONDITION));
    }

    #[::core::prelude::v1::test]
    fn a_new_kind_of_condition_starts_with_empty_boxes() {
        let mut form = Form::alert(None).shown;
        press(&mut form, "kind:rsi");
        typed(&mut form, "level/rsi", "70");
        let before = form.reset;
        press(&mut form, "kind:gap_up");
        assert!(form.reset > before);
        let What::Alert(alert) = &form.what else {
            panic!("an alert");
        };
        assert_eq!(alert.draft.as_ref().map(|d| d.level.as_str()), Some(""));
    }

    #[::core::prelude::v1::test]
    fn a_schedule_is_made_from_what_the_page_offers() {
        let mut form = Form::new(What::Schedule(ScheduleForm::default())).shown;
        form.saved = Saved::Read(vec![(7, "Cross".to_owned())]);
        form.on_screen = vec![Traded {
            exchange: "NSE".into(),
            symbol: "ITC".into(),
        }];
        for id in [
            "strategy:7",
            "traded:0",
            "product:MIS",
            "day:sat",
            "day:sun",
        ] {
            assert!(
                posts(&drawn(&form)).contains(&id.to_owned()),
                "{id} is offered"
            );
            press(&mut form, id);
        }
        typed(&mut form, "start", "9:45");
        form.act(&Action::Check {
            id: "accept:position_held".to_owned(),
            on: true,
        });
        let Asks::Send(Change::AddSchedule(body)) = press(&mut form, "save") else {
            panic!("a new schedule: {:?}", form.fault);
        };
        assert_eq!(body["strategy"], 7);
        assert_eq!(body["product"], "MIS");
        assert_eq!(body["start"], "09:45");
        assert_eq!(body["understood"], serde_json::json!(["position_held"]));
        assert_eq!(body["days"].as_array().map(Vec::len), Some(5));
    }

    #[::core::prelude::v1::test]
    fn one_is_deleted_only_after_a_second_press_and_a_new_one_never() {
        let mut new = Form::alert(None).shown;
        assert!(!posts(&drawn(&new)).contains(&"delete".to_owned()));
        assert_eq!(press(&mut new, "delete-sure"), Asks::Nothing);
        let kept = AlertForm {
            id: Some(4),
            ..AlertForm::default()
        };
        let mut form = Form::new(What::Alert(kept)).shown;
        assert_eq!(press(&mut form, "delete-sure"), Asks::Nothing);
        assert_eq!(press(&mut form, "delete"), Asks::Nothing);
        assert!(!posts(&drawn(&form)).contains(&"save".to_owned()));
        assert_eq!(
            press(&mut form, "delete-sure"),
            Asks::Send(Change::RemoveAlert(4))
        );
    }
}
