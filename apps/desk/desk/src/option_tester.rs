//! The Strategies window's Option strategies page: a strategy of several
//! options, or the wheel, tried on the past prices of options that have
//! expired.
//!
//! What is asked is [`flinttrade_desk_core::option_test`]. The engine runs
//! the test in the background; nothing here sends an order.

use std::collections::BTreeMap;
use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_desk_core::option_test::{Asked, On, OptionTest, SHAPES, SPANS, distances, why};
use flinttrade_desk_core::overnight::brokers;
use flinttrade_desk_core::share_find;
use flinttrade_desk_core::strategy_test::span;
use flinttrade_screens::tracking::{
    Action, Tone,
    board::{Cell, Column, Table},
    page::{Field, Look, NotedField},
};
use flinttrade_view::en_in;
use flinttrade_view::engine::{PriceShare, TestRefusal, TestState};
use flinttrade_view::evaluation::day_words;
use flinttrade_view::option_test::{Leg, OptionResult, Round, Rounds, Wheel};
use flinttrade_view::system::{Line, Tone as Mark};
use flinttrade_view::words::strategy_record::{between, of};
use flinttrade_view::words::{option_test as w, strategy_test as tw};
use gpui_kit::*;

use crate::{
    app::Desk,
    engine::{
        EngineLink, Reader,
        client::{BrokerRead, LinkError},
    },
    page::{Builder, button, column, note, tab},
    strategy_runner::{sign, units},
    strategy_tester::{figures, price, when},
    test_run::{self, Stage, Tests},
};

/// What the page's presses and boxes start with.
pub const PREFIX: &str = "options:";
/// How long after the last keystroke a share is looked up.
const TYPING_PAUSE: Duration = Duration::from_millis(250);
/// The most rounds or steps listed.
const MOST_LISTED: usize = 200;

/// What the page posts, after [`PREFIX`].
mod press {
    pub const LEGS: &str = "legs";
    pub const WHEEL: &str = "wheel";
    pub const INDEX: &str = "index:";
    pub const SHARE: &str = "share:";
    pub const FIND: &str = "find";
    pub const SHAPE: &str = "shape:";
    pub const SPAN: &str = "span:";
    pub const WEEKLY: &str = "weekly";
    pub const MONTHLY: &str = "monthly";
    pub const SAME_DAY: &str = "same-day";
    pub const TO_EXPIRY: &str = "to-expiry";
    pub const BROKER: &str = "broker:";
    pub const RUN: &str = "run";
    pub const STOP: &str = "stop";
    pub const CHANGE: &str = "change";
}

/// The page's state.
pub struct OptionTester {
    desk: Entity<Desk>,
    form: Form,
    stage: Stage<OptionResult>,
    finding: Option<Task<()>>,
    /// The test being started and followed.
    work: Option<Task<()>>,
}

/// What is filled in, apart from the desk so it can be tried without one.
#[derive(Debug, Default)]
struct Form {
    asked: Asked,
    /// When the boxes should take their text again.
    reset: u64,
    found: Vec<PriceShare>,
    /// What is wrong with it.
    fault: Option<&'static str>,
}

fn id(id: &str) -> String {
    format!("{PREFIX}{id}")
}

impl Tests for OptionTester {
    type Found = OptionResult;

    fn stage(&mut self) -> &mut Stage<OptionResult> {
        &mut self.stage
    }

    fn why(refusal: &TestRefusal) -> Vec<String> {
        why(refusal)
    }

    fn failed(&self, generation: u64, error: &LinkError, cx: &mut Context<'_, Self>) {
        self.link(cx)
            .update(cx, |link, cx| link.read_failed(generation, error, cx));
    }
}

impl OptionTester {
    /// The page on the running desk.
    pub fn new(desk: Entity<Desk>) -> Self {
        let mut form = Form::default();
        form.spans(91);
        Self {
            desk,
            form,
            stage: Stage::Asking,
            finding: None,
            work: None,
        }
    }

    fn link(&self, cx: &App) -> Entity<EngineLink> {
        self.desk.read(cx).engine.clone()
    }

    fn reader(&self, cx: &App) -> Option<Reader> {
        self.link(cx).read(cx).reader()
    }

    fn find(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        self.finding = None;
        let (Some(text), Some(reader)) = (share_find::query(text), self.reader(cx)) else {
            self.form.found.clear();
            return;
        };
        self.finding = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TYPING_PAUSE).await;
            let answer = cx
                .background_executor()
                .spawn(async move { reader.client.find_shares(&reader.session, &text) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.form.found = match answer {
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

    fn run(&mut self, cx: &Context<'_, Self>) {
        let Some(reader) = self.reader(cx) else {
            return;
        };
        let today = flinttrade_desk_core::engine::now_ist().date();
        let body = match self.form.asked.body(today) {
            Ok(body) => body,
            Err(words) => {
                self.form.fault = Some(words);
                return;
            }
        };
        self.form.fault = None;
        self.stage = Stage::Starting;
        let kind = self.form.asked.kind;
        self.work = Some(test_run::run(
            reader,
            move |reader| {
                reader
                    .client
                    .start_option_test(&reader.session, kind, &body)
            },
            cx,
        ));
    }

    /// Takes a press or typing, its id without [`PREFIX`].
    pub fn act(&mut self, action: Action, cx: &mut Context<'_, Self>) {
        match action {
            Action::Field { id, text } if id == press::FIND => self.find(&text, cx),
            Action::Field { id, text } => self.form.typed(&id, text),
            Action::Press { id } => match id.as_str() {
                press::RUN => self.run(cx),
                press::STOP => test_run::stop(&self.stage, self.reader(cx), cx),
                press::CHANGE => {
                    self.form.reset += 1;
                    self.stage = Stage::Asking;
                }
                id => self.form.press(id),
            },
            _ => {}
        }
        cx.notify();
    }

    /// The page. The caller has said that a session is needed when there is
    /// none.
    pub fn page(&self, b: &mut Builder) {
        b.place(match &self.stage {
            Stage::Done(_) => "options-result",
            _ => "options",
        });
        match &self.stage {
            Stage::Asking => self.form.draw(b, false),
            Stage::Starting => self.form.draw(b, true),
            Stage::Going(test) => {
                b.title("title", &self.form.asked_of());
                test_run::going(b, test, w::RUNNING, &id(press::STOP));
                b.quiet(
                    "going-detail",
                    if test.state == TestState::Prices {
                        tw::PRICES_DETAIL
                    } else {
                        w::RUNNING_DETAIL
                    },
                );
            }
            Stage::Done(result) => {
                b.controls(
                    "again",
                    vec![
                        button(&id(press::CHANGE), tw::CHANGE, Look::Outline, false),
                        note(
                            between(
                                &day_words(&self.form.asked.from),
                                &day_words(&self.form.asked.to),
                            ),
                            Tone::Muted,
                        ),
                    ],
                )
                .title("title", &self.form.asked_of());
                found(b, result, self.form.asked.broker.is_none());
            }
            Stage::Ended(why) => {
                b.title("title", &self.form.asked_of());
                test_run::ended(b, why, &id(press::CHANGE));
            }
        }
    }
}

impl Form {
    fn spans(&mut self, days: i64) {
        let today = flinttrade_desk_core::engine::now_ist().date();
        (self.asked.from, self.asked.to) = span(days, today);
        self.reset += 1;
    }

    /// What is tested on what: `Iron condor on NIFTY`.
    fn asked_of(&self) -> String {
        let what = match self.asked.kind {
            OptionTest::Legs => w::shape(&self.asked.shape),
            OptionTest::Wheel => w::WHEEL,
        };
        w::result(what, self.asked.on.as_ref().map_or("", |on| &on.symbol))
    }

    fn typed(&mut self, id: &str, text: String) {
        // The words under the boxes go once one changes.
        self.fault = None;
        let asked = &mut self.asked;
        let place = match id {
            "from" => &mut asked.from,
            "to" => &mut asked.to,
            "near" => &mut asked.near,
            "far" => &mut asked.far,
            "lots" => &mut asked.lots,
            "days-left" => &mut asked.days_left,
            "enter" => &mut asked.enter,
            "leave" => &mut asked.leave,
            "stop-at" => &mut asked.stop,
            "target" => &mut asked.target,
            "trail" => &mut asked.trail,
            "slippage" => &mut asked.slippage,
            "money" => &mut asked.money,
            "put-away" => &mut asked.put_away,
            "call-away" => &mut asked.call_away,
            "wheel-days" => &mut asked.wheel_days,
            "wheel-enter" => &mut asked.wheel_enter,
            "least-premium" => &mut asked.least_premium,
            "stop-times" => &mut asked.stop_times,
            _ => return,
        };
        *place = text;
    }

    fn press(&mut self, id: &str) {
        self.fault = None;
        // Boxes that come back take what was typed in them before.
        self.reset += 1;
        let asked = &mut self.asked;
        if let Some(symbol) = id.strip_prefix(press::INDEX) {
            if let Some(on) = On::indices().into_iter().find(|on| on.symbol == symbol) {
                asked.trade(on);
            }
        } else if let Some(at) = id.strip_prefix(press::SHARE) {
            if let Some(share) = at.parse::<usize>().ok().and_then(|at| self.found.get(at)) {
                asked.trade(On::share(share));
            }
        } else if let Some(shape) = id.strip_prefix(press::SHAPE) {
            shape.clone_into(&mut asked.shape);
        } else if let Some(days) = id.strip_prefix(press::SPAN) {
            if let Ok(days) = days.parse() {
                self.spans(days);
            }
        } else if let Some(code) = id.strip_prefix(press::BROKER) {
            asked.broker = (!code.is_empty()).then(|| code.to_owned());
        } else {
            match id {
                press::LEGS => asked.kind = OptionTest::Legs,
                press::WHEEL => {
                    asked.kind = OptionTest::Wheel;
                    // It is for a share.
                    asked.on = asked.on.take().filter(|on| !on.is_index());
                }
                press::WEEKLY => asked.monthly = false,
                press::MONTHLY => asked.monthly = true,
                press::SAME_DAY => asked.to_expiry = false,
                press::TO_EXPIRY => asked.to_expiry = true,
                _ => {}
            }
        }
    }

    fn field(&self, at: &str, label: &str, value: &str, numeric: bool) -> NotedField {
        NotedField {
            id: id(at),
            field: Field {
                label: Some(label.to_owned()),
                value: Some(value.to_owned()),
                reset: self.reset,
                numeric,
                ..Field::default()
            },
            note: None,
        }
    }

    fn draw(&self, b: &mut Builder, starting: bool) {
        let asked = &self.asked;
        let wheel = asked.kind == OptionTest::Wheel;
        b.title("title", w::TITLE)
            .quiet("detail", w::DETAIL)
            .text("needs", w::NEEDS, Tone::Plain)
            .heading("kind", w::KIND, None)
            .controls(
                "kinds",
                vec![
                    tab(&id(press::LEGS), w::LEGS, !wheel),
                    tab(&id(press::WHEEL), w::WHEEL, wheel),
                ],
            );
        if wheel {
            b.quiet("wheel-detail", w::WHEEL_DETAIL);
        }
        self.on(b, wheel);
        if wheel {
            self.days(b);
            self.wheel(b);
        } else {
            self.shape(b);
            self.days(b);
            self.times(b);
        }
        self.costs(b);
        if let Some(fault) = self.fault {
            b.small("fault", fault, Tone::Bad);
        }
        b.controls(
            "go",
            vec![button(
                &id(press::RUN),
                if starting { tw::STARTING } else { tw::RUN },
                Look::Primary,
                starting,
            )],
        );
    }

    /// What the options are on.
    fn on(&self, b: &mut Builder, wheel: bool) {
        let chosen = self.asked.on.as_ref();
        let mut offered: Vec<_> = if wheel {
            Vec::new()
        } else {
            On::indices()
                .iter()
                .map(|on| {
                    tab(
                        &id(&format!("{}{}", press::INDEX, on.symbol)),
                        &on.symbol,
                        chosen == Some(on),
                    )
                })
                .collect()
        };
        if let Some(share) = chosen.filter(|on| !on.is_index()) {
            offered.push(tab(&id("chosen"), &share.symbol, true));
        }
        b.heading("on", w::ON, None);
        if !offered.is_empty() {
            b.controls("on-offered", offered);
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
                    chosen == Some(&On::share(share)),
                )
            });
            b.controls("found", shares.collect());
        }
    }

    fn shape(&self, b: &mut Builder) {
        let asked = &self.asked;
        b.heading("shape", w::SHAPE, None);
        for (i, (outlook, shapes)) in SHAPES.iter().enumerate() {
            let tabs = shapes.iter().map(|shape| {
                tab(
                    &id(&format!("{}{shape}", press::SHAPE)),
                    w::shape(shape),
                    asked.shape == *shape,
                )
            });
            b.controls(
                &format!("shapes-{i}"),
                std::iter::once(note(*outlook, Tone::Muted))
                    .chain(tabs)
                    .collect(),
            );
        }
        b.text("shape-detail", w::shape_detail(&asked.shape), Tone::Plain);
        let mut boxes = Vec::new();
        let (near, far) = distances(&asked.shape);
        if near {
            let label = if far { w::NEAR } else { w::ONLY };
            boxes.push(self.field("near", label, &asked.near, true));
        }
        if far {
            let label = if near { w::FAR } else { w::ONLY };
            boxes.push(self.field("far", label, &asked.far, true));
        }
        boxes.push(self.field("lots", w::LOTS, &asked.lots, true));
        b.pair("strikes", boxes);
    }

    fn days(&self, b: &mut Builder) {
        let asked = &self.asked;
        let today = flinttrade_desk_core::engine::now_ist().date();
        let spans = SPANS.iter().map(|(days, words)| {
            tab(
                &id(&format!("{}{days}", press::SPAN)),
                words,
                span(*days, today) == (asked.from.clone(), asked.to.clone()),
            )
        });
        b.heading("days", tw::DAYS, None)
            .controls("spans", spans.collect())
            .pair(
                "range",
                vec![
                    self.field("from", tw::FROM, &asked.from, false),
                    self.field("to", tw::TO, &asked.to, false),
                ],
            );
    }

    fn times(&self, b: &mut Builder) {
        let asked = &self.asked;
        b.heading("expiry", w::EXPIRY, None);
        // Only some have one each week.
        if asked.on.as_ref().is_some_and(On::is_weekly) {
            b.controls(
                "expiries",
                vec![
                    tab(&id(press::WEEKLY), w::WEEKLY, !asked.monthly),
                    tab(&id(press::MONTHLY), w::MONTHLY, asked.monthly),
                ],
            );
        }
        b.pair(
            "days-left",
            vec![self.field("days-left", w::DAYS_LEFT, &asked.days_left, true)],
        )
        .heading("times", w::TIMES, None)
        .controls(
            "held",
            vec![
                tab(&id(press::SAME_DAY), w::SAME_DAY, !asked.to_expiry),
                tab(&id(press::TO_EXPIRY), w::TO_EXPIRY, asked.to_expiry),
            ],
        );
        let mut times = vec![self.field("enter", w::ENTER, &asked.enter, false)];
        if !asked.to_expiry {
            times.push(self.field("leave", w::LEAVE, &asked.leave, false));
        }
        b.pair("clock", times)
            .heading("ends", w::ENDS, None)
            .quiet("ends-detail", w::ENDS_DETAIL)
            .pair(
                "ends-boxes",
                vec![
                    self.field("stop-at", w::STOP, &asked.stop, true),
                    self.field("target", w::TARGET, &asked.target, true),
                    self.field("trail", w::TRAIL, &asked.trail, true),
                ],
            );
    }

    fn wheel(&self, b: &mut Builder) {
        let asked = &self.asked;
        b.heading("times", w::TIMES, None)
            .pair(
                "wheel-money",
                vec![
                    self.field("money", w::MONEY, &asked.money, true),
                    self.field("wheel-days", w::DAYS_LEFT, &asked.wheel_days, true),
                    self.field("wheel-enter", w::ENTER, &asked.wheel_enter, false),
                ],
            )
            .pair(
                "wheel-strikes",
                vec![
                    self.field("put-away", w::PUT_AWAY, &asked.put_away, true),
                    self.field("call-away", w::CALL_AWAY, &asked.call_away, true),
                    self.field(
                        "least-premium",
                        w::LEAST_PREMIUM,
                        &asked.least_premium,
                        true,
                    ),
                ],
            )
            .pair(
                "wheel-stop",
                vec![NotedField {
                    note: Some(w::STOP_TIMES_DETAIL.to_owned()),
                    ..self.field("stop-times", w::STOP_TIMES, &asked.stop_times, true)
                }],
            );
    }

    fn costs(&self, b: &mut Builder) {
        let asked = &self.asked;
        let none = tab(&id(press::BROKER), w::NO_BROKERAGE, asked.broker.is_none());
        let offered = brokers().into_iter().map(|(code, words)| {
            tab(
                &id(&format!("{}{code}", press::BROKER)),
                words,
                asked.broker.as_deref() == Some(code),
            )
        });
        b.heading("costs", w::COSTS, None)
            .controls("brokers", std::iter::once(none).chain(offered).collect())
            .pair(
                "slippage-row",
                vec![self.field("slippage", w::SLIPPAGE, &asked.slippage, true)],
            );
    }
}

fn money(label: &'static str, value: Decimal) -> Line {
    Line {
        label,
        value: en_in::signed(value, 0),
        detail: None,
        tone: match sign(value) {
            Tone::Good => Mark::Good,
            Tone::Bad => Mark::Bad,
            _ => Mark::Plain,
        },
    }
}

fn plain(label: &'static str, value: String) -> Line {
    Line {
        label,
        value,
        detail: None,
        tone: Mark::Plain,
    }
}

fn skipped(b: &mut Builder, days: &BTreeMap<String, u64>) {
    for (i, (why, n)) in days.iter().enumerate() {
        b.small(&format!("skipped-{i}"), w::skipped(*n, why), Tone::Muted);
    }
}

fn found(b: &mut Builder, result: &OptionResult, no_broker: bool) {
    match result {
        OptionResult::Options(rounds) => legs(b, rounds, no_broker),
        OptionResult::Wheel(wheel) => wheeled(b, wheel, no_broker),
    }
}

fn legs(b: &mut Builder, result: &Rounds, no_broker: bool) {
    if result.rounds.is_empty() {
        b.text("none", w::NO_ROUNDS, Tone::Plain);
        skipped(b, &result.skipped);
        return;
    }
    let mut tiles = vec![
        money(w::NET, result.net),
        plain(w::WON, of(result.won, result.rounds.len() as u64)),
    ];
    tiles.extend(result.worst.map(|worst| money(w::WORST, worst)));
    tiles.extend([
        plain(w::CHARGES, en_in::rupees(result.charges, 0)),
        plain(w::SLIPPAGE_COST, en_in::rupees(result.slippage, 0)),
    ]);
    b.tiles("figures", &tiles)
        .text("luck", w::luck(times_in_100(result.luck)), Tone::Plain)
        .warning("short-past", w::SHORT_PAST);
    if no_broker || result.brokerage_left_out > 0 {
        b.warning("left-out", w::LEFT_OUT);
    }
    if result.untraded_closes > 0 {
        b.warning("untraded", w::untraded(result.untraded_closes));
    }
    skipped(b, &result.skipped);
    b.heading("rounds", w::ROUNDS, Some(result.rounds.len().to_string()))
        .table("rounds-table", rounds(&result.rounds));
    if result.rounds.len() > MOST_LISTED {
        b.quiet("last", last(result.rounds.len()));
    }
}

fn last(of: usize) -> String {
    tw::last_shown(MOST_LISTED as u64, of as u64)
}

/// How many tries in a hundred do as well with no edge. Rounded up, so luck
/// is never told smaller than it is.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "held between 0 and 100"
)]
fn times_in_100(luck: f64) -> u64 {
    if luck < 0.01 {
        return 0;
    }
    (luck * 100.0).ceil().clamp(0.0, 100.0) as u64
}

fn rounds(rounds: &[Round]) -> Table {
    Table {
        columns: vec![
            figures(w::COL_OPENED, 150.0),
            figures(w::COL_CLOSED, 150.0),
            column(w::COL_OPTIONS, 340.0, true),
            Column {
                end: true,
                ..figures(w::COL_PREMIUM, 130.0)
            },
            Column {
                end: true,
                ..figures(w::COL_RESULT, 110.0)
            },
        ],
        rows: rounds
            .iter()
            .rev()
            .take(MOST_LISTED)
            .flat_map(|round| {
                let mut legs = round.legs.iter().map(leg);
                let first = vec![
                    Cell::plain(when(round.opened_at)),
                    Cell::plain(when(round.closed_at)),
                    Cell::plain(legs.next().unwrap_or_default()),
                    Cell::toned(
                        w::premium(
                            &en_in::rupees(round.premium.abs(), 0),
                            round.premium.is_sign_positive(),
                        ),
                        Tone::Muted,
                    ),
                    Cell::toned(en_in::signed(round.net, 0), sign(round.net)),
                ];
                // Its other options, each on a row of its own below, the
                // first beside what ended it.
                let more = legs.enumerate().map(|(i, leg)| {
                    let mut row = vec![Cell::default(); 5];
                    if i == 0 {
                        row[1] = Cell::toned(w::ended(&round.ended), Tone::Muted);
                    }
                    row[2] = Cell::plain(leg);
                    row
                });
                std::iter::once(first).chain(more).collect::<Vec<_>>()
            })
            .collect(),
    }
}

fn leg(leg: &Leg) -> String {
    w::leg(
        leg.side == Side::Buy,
        &leg.symbol,
        &price(leg.entry),
        &price(leg.exit),
    )
}

fn wheeled(b: &mut Builder, result: &Wheel, no_broker: bool) {
    if result.steps.is_empty() {
        b.text("none", w::NO_ROUNDS, Tone::Plain);
        skipped(b, &result.skipped);
        return;
    }
    b.tiles(
        "figures",
        &[
            money(w::NET, result.net),
            money(w::HOLDING, result.holding),
            plain(w::CHARGES, en_in::rupees(result.charges, 0)),
            plain(w::SHARES, units(result.shares.into())),
        ],
    )
    .warning("wheel-past", w::WHEEL_PAST);
    if no_broker || result.brokerage_left_out > 0 {
        b.warning("left-out", w::LEFT_OUT);
    }
    skipped(b, &result.skipped);
    b.heading("steps", w::STEPS, None).table(
        "steps-table",
        Table {
            columns: vec![
                figures(w::COL_WHEN, 160.0),
                column(w::COL_STEP, 190.0, false),
                column(w::COL_OPTIONS, 220.0, true),
                Column {
                    end: true,
                    ..figures(w::COL_PRICE, 110.0)
                },
                Column {
                    end: true,
                    ..figures(w::COL_UNITS, 90.0)
                },
            ],
            rows: result
                .steps
                .iter()
                .rev()
                .take(MOST_LISTED)
                .map(|step| {
                    vec![
                        Cell::plain(when(step.at)),
                        Cell::plain(w::step(&step.step)),
                        Cell::plain(step.symbol.clone()),
                        Cell::plain(price(step.price)),
                        Cell::plain(units(step.units.into())),
                    ]
                })
                .collect(),
        },
    );
    if result.steps.len() > MOST_LISTED {
        b.quiet("last", last(result.steps.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::tests::{drawn, words};

    fn form(presses: &[&str]) -> Form {
        let mut form = Form::default();
        for press in presses {
            form.press(press);
        }
        form
    }

    fn said(form: &Form) -> Vec<String> {
        words(&drawn(|b| form.draw(b, false)))
    }

    #[::core::prelude::v1::test]
    fn each_strategy_shows_only_the_boxes_it_uses() {
        let has = |form: &Form, label: &str| said(form).contains(&label.to_owned());
        let condor = form(&[]);
        assert!(has(&condor, w::NEAR) && has(&condor, w::FAR));
        let straddle = form(&["shape:short_straddle"]);
        assert!(!has(&straddle, w::NEAR) && !has(&straddle, w::FAR) && !has(&straddle, w::ONLY));
        assert!(has(&straddle, w::shape_detail("short_straddle")));
        let held = form(&[press::TO_EXPIRY]);
        assert!(has(&condor, w::LEAVE) && !has(&held, w::LEAVE));
        assert!(has(&condor, w::WEEKLY));
        assert!(!has(&form(&["index:BANKNIFTY"]), w::WEEKLY));
    }

    #[::core::prelude::v1::test]
    fn the_wheel_asks_for_a_share() {
        let mut wheel = form(&[press::WHEEL]);
        assert_eq!(wheel.asked.on, None);
        assert!(!said(&wheel).contains(&"NIFTY".to_owned()));
        wheel.found = vec![
            serde_json::from_value(serde_json::json!({
                "instrument": "NSE:INE154A01025", "exchange": "NSE", "symbol": "ITC",
                "company": "ITC Ltd"
            }))
            .expect("reads"),
        ];
        wheel.press("share:0");
        assert_eq!(wheel.asked_of(), w::result(w::WHEEL, "ITC"));
    }

    #[::core::prelude::v1::test]
    fn typing_fills_the_box_it_was_in() {
        let mut form = form(&[]);
        form.fault = Some(w::NEEDS_TIME);
        for id in ["near", "stop-at", "money", "wheel-enter"] {
            form.typed(id, id.to_owned());
        }
        let asked = &form.asked;
        assert_eq!(
            [&asked.near, &asked.stop, &asked.money, &asked.wheel_enter],
            ["near", "stop-at", "money", "wheel-enter"]
        );
        assert_eq!(form.fault, None);
    }

    fn result(text: &str) -> OptionResult {
        serde_json::from_str(text).expect("reads")
    }

    #[::core::prelude::v1::test]
    fn a_result_says_its_luck_and_what_it_leaves_out() {
        let result = result(
            r#"{"kind":"options","shape":"short_straddle","net":"-12050","charges":"80","slippage":"12","won":0,"worst":"-12050","luck":0.411,"skipped":{"no_entry":2},"untraded_closes":1,"brokerage_left_out":0,"rounds":[{"opened_at":"2026-12-24T09:20:00+05:30","closed_at":"2026-12-24T15:15:00+05:30","expiry":"2026-12-29","ended":"stop","premium":"9000","net":"-12050","legs":[{"symbol":"NIFTY29DEC2626000CE","side":"SELL","units":65,"entry":"70","exit":"71"},{"symbol":"NIFTY29DEC2626000PE","side":"BUY","units":65,"entry":"70","exit":"71"}]}]}"#,
        );
        let said = words(&drawn(|b| found(b, &result, true)));
        for line in [
            w::luck(42),
            w::SHORT_PAST.to_owned(),
            w::LEFT_OUT.to_owned(),
            w::untraded(1),
            w::skipped(2, "no_entry"),
            w::premium("₹9,000", true),
            w::leg(false, "NIFTY29DEC2626000CE", "70.00", "71.00"),
            w::ended("stop").to_owned(),
            w::leg(true, "NIFTY29DEC2626000PE", "70.00", "71.00"),
        ] {
            assert!(said.contains(&line), "{line} in {said:?}");
        }
        let with_broker = words(&drawn(|b| found(b, &result, false)));
        assert!(!with_broker.contains(&w::LEFT_OUT.to_owned()));
    }

    #[::core::prelude::v1::test]
    fn luck_is_never_told_smaller_than_it_is() {
        assert_eq!(
            [0.0, 0.0099, 0.01, 0.0101, 0.5, 1.0].map(times_in_100),
            [0, 0, 1, 2, 50, 100]
        );
    }

    #[::core::prelude::v1::test]
    fn the_wheel_is_told_beside_just_buying() {
        let result = result(
            r#"{"kind":"wheel","net":"100","charges":"8","holding":"-40","shares":1600,"skipped":{},"brokerage_left_out":0,"steps":[{"at":"2026-12-01T09:30:00+05:30","step":"sold_put","symbol":"ITC29DEC26400PE","price":"4.5","units":1600}]}"#,
        );
        let said = words(&drawn(|b| found(b, &result, false)));
        for line in [w::HOLDING, w::WHEEL_PAST, w::step("sold_put"), "1,600"] {
            assert!(said.contains(&line.to_owned()), "{line} in {said:?}");
        }
    }
}
