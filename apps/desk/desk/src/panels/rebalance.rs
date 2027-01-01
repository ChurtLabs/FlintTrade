//! The Rebalance widget: a typed or pasted list of shares with the part of
//! the money each should have, against what the account orders go to holds,
//! and the orders that bring the two together
//! ([`flinttrade_desk_core::rebalance`]).
//!
//! **Place** asks once more, then hands every order to the desk order gate,
//! one by one: the shares sold, then, once those have filled, the shares
//! bought. It sends nothing by itself, and nothing more until the account
//! has been read again.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]).

use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};

use flinttrade_core::{Decimal, codes::Side, ist::IstDateTime};
use flinttrade_desk_core::{
    engine::client::PortfolioSnapshot,
    rebalance::{Asked, Book, Busy, Plan, Row, Stand, Target, buys_wait, plan, priced, read_list},
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Column, Table},
    page::{Control, Field, Look, NotedField, Page},
};
use flinttrade_store::notices::Category;
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, rebalance as w},
};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::{WidgetHandles, basket::in_window};
use crate::{
    basket::went,
    engine::now_ist,
    instrument::Instrument,
    live_sheet,
    notices::{self, Event, Tone as NoticeTone},
    order_gate::{self, DeskOrder, Intent, Outcome, Source},
    page::{Builder, button, column, noted},
    practice::PracticeDesk,
    screen_host::{self, Mount, OnShow, ScreenPanel},
    share::Share,
    ticket_view::read_price,
    widgets::WidgetKind,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Rebalance";

/// How often a broker's holdings are read. The engine asks the broker each
/// time.
const POLL: Duration = Duration::from_mins(1);
/// How often the widget looks whether it is time to.
const BEAT: Duration = Duration::from_secs(5);
/// Between two orders: the exchanges take 10 a second.
const APART: Duration = Duration::from_millis(150);
/// How long after asking for a broker's orders the answer is looked at.
const LOOK: Duration = Duration::from_secs(2);
/// How many times they are asked for before the rest is left to the user.
const PATIENCE: usize = 10;

mod press {
    pub const LIST: &str = "list";
    pub const TOTAL: &str = "total";
    pub const LEAST: &str = "least";
    pub const OTHERS: &str = "others";
    pub const PLACE: &str = "place";
    pub const YES: &str = "place-now";
    pub const NO: &str = "not-now";
}

/// What was typed and chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Typed {
    list: String,
    total: String,
    least: String,
    sell_others: bool,
}

impl Typed {
    fn saved(saved: Option<&Value>) -> Self {
        let text = |key: &str| {
            saved
                .and_then(|saved| saved.get(key)?.as_str())
                .unwrap_or_default()
                .to_owned()
        };
        Self {
            list: text(press::LIST),
            total: text(press::TOTAL),
            least: text(press::LEAST),
            sell_others: saved
                .and_then(|saved| saved.get(press::OTHERS)?.as_bool())
                .unwrap_or_default(),
        }
    }

    fn to_saved(&self) -> Value {
        serde_json::json!({
            press::LIST: self.list,
            press::TOTAL: self.total,
            press::LEAST: self.least,
            press::OTHERS: self.sell_others,
        })
    }

    /// The amounts and the switch; `None` when an amount can't be read.
    fn asked(&self) -> Option<Asked> {
        Some(Asked {
            total: amount(&self.total)?,
            least: amount(&self.least)?.unwrap_or_default(),
            sell_others: self.sell_others,
        })
    }
}

/// The amount in `text`, when it holds one or nothing.
fn amount(text: &str) -> Option<Option<Decimal>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    read_price(text, None).ok().map(Some)
}

/// How far placing has come.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Step {
    /// Nothing is under way.
    #[default]
    Ready,
    /// The person is asked once more.
    Sure,
    /// The orders are on their way.
    Placing,
    /// They went at this time; the account has not been read since.
    Reading(IstDateTime),
}

/// What the widget has to show.
#[derive(Clone, Debug, PartialEq)]
pub struct Sight {
    /// What was typed.
    pub typed: Typed,
    /// Whose account it is.
    pub account: String,
    /// The list against what it holds; `None` when that can't be read.
    pub plan: Option<Plan>,
    /// How far placing has come.
    pub step: Step,
}

/// The rebalancing panel.
pub struct RebalancePanel {
    h: WidgetHandles,
    typed: Typed,
    step: Step,
    /// The plan the person is asked about, and what was held then.
    sure: Option<(Book, Plan)>,
    /// A broker account's holdings.
    read: Option<PortfolioSnapshot>,
    asked: Option<Instant>,
    reading: Option<Task<()>>,
    streamed: BTreeSet<Instrument>,
    on_show: OnShow,
    mount: Option<Mount>,
    focus: FocusHandle,
    _beat: Task<()>,
    _subs: Vec<Subscription>,
}

impl RebalancePanel {
    /// A widget restored from `saved`, or a new one.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        // Its shares stop being streamed with their bids once it closes.
        super::payoff::Following::until_closed(h, cx);
        let beat = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(BEAT).await;
                let beaten = this.update(cx, |this, cx| {
                    if this.on_show.seen() {
                        this.refresh(false, cx);
                        this.stream(cx);
                    }
                });
                if beaten.is_err() {
                    break;
                }
            }
        });
        let mut panel = Self {
            h: h.clone(),
            typed: Typed::saved(saved),
            step: Step::default(),
            sure: None,
            read: None,
            asked: None,
            reading: None,
            streamed: BTreeSet::new(),
            on_show: OnShow::default(),
            mount: None,
            focus: cx.focus_handle(),
            _beat: beat,
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.market, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |this, _, cx| this.account_moved(cx)),
            ],
        };
        panel.stream(cx);
        panel.refresh(true, cx);
        panel
    }

    /// The account was read, or orders go to another one now.
    fn account_moved(&mut self, cx: &mut Context<'_, Self>) {
        let practice = self.h.practice.read(cx);
        let live = practice.live_account().map(|account| &account.id);
        let ours = self.read.as_ref().and_then(|read| read.held.as_ref());
        if ours.is_some_and(|held| Some(&held.id) != live) {
            self.read = None;
        }
        if let Step::Reading(since) = self.step
            && self.read_at(cx).is_some_and(|at| at > since)
        {
            self.step = Step::Ready;
        }
        // What the person was asked about is another plan now.
        if self.step == Step::Sure
            && self.sure.as_ref().map(|(book, _)| book) != self.book(cx).as_ref()
        {
            self.put_away();
        }
        self.refresh(false, cx);
        self.stream(cx);
        cx.notify();
    }

    fn put_away(&mut self) {
        self.sure = None;
        self.step = Step::Ready;
    }

    /// When everything [`Self::book`] needs was last read.
    fn read_at(&self, cx: &App) -> Option<IstDateTime> {
        let practice = self.h.practice.read(cx);
        if practice.in_live() {
            let holdings = self.read.as_ref()?.read_at;
            return Some(practice.live_book()?.read_at.min(holdings));
        }
        practice.book().map(|book| book.read_at)
    }

    /// What the account orders go to holds; `None` when it is not known.
    fn book(&self, cx: &App) -> Option<Book> {
        let practice = self.h.practice.read(cx);
        if practice.in_live() {
            let day = practice.live_book()?;
            let held = self.read.as_ref()?.held.as_ref()?;
            if held.id != day.id {
                return None;
            }
            return Book::broker(
                held.holdings.read()?,
                day.positions.read()?,
                day.orders.read()?,
            );
        }
        let read = practice.book()?;
        Some(Book::practice(
            &read.positions.read()?.positions,
            &read.orders.read()?.orders,
        ))
    }

    /// In Live, reads the account's holdings when it is time to, or at once.
    fn refresh(&mut self, at_once: bool, cx: &mut Context<'_, Self>) {
        let practice = self.h.practice.read(cx);
        if self.reading.is_some()
            || !practice.in_live()
            || !at_once && self.asked.is_some_and(|at| at.elapsed() < POLL)
        {
            return;
        }
        let Some(id) = practice.live_account().map(|account| account.id.clone()) else {
            return;
        };
        let engine = practice.engine().clone();
        let Some(reader) = engine.read(cx).reader() else {
            return;
        };
        self.asked = Some(Instant::now());
        let generation = reader.generation;
        let now = now_ist();
        let job = cx
            .background_executor()
            .spawn(async move { reader.client.portfolio(&reader.session, Some(&id), now) });
        self.reading = Some(cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.reading = None;
                if engine.read(cx).reader().map(|r| r.generation) != Some(generation) {
                    return;
                }
                match result {
                    Ok(read) => this.read = Some(read),
                    Err(error) => {
                        engine.update(cx, |link, cx| link.read_failed(generation, &error, cx));
                    }
                }
                this.account_moved(cx);
            });
        }));
    }

    fn list(&self) -> Vec<Target> {
        read_list(&self.typed.list).unwrap_or_default()
    }

    /// Has the shares the plan needs streamed, with their bids and offers.
    fn stream(&mut self, cx: &mut Context<'_, Self>) {
        let book = self.book(cx).unwrap_or_default();
        let wanted: BTreeSet<_> = priced(&self.list(), &book, self.typed.sell_others)
            .into_iter()
            .map(Instrument::Share)
            .collect();
        if wanted != self.streamed {
            self.streamed.clone_from(&wanted);
            let id = cx.entity_id().as_u64();
            self.h
                .links
                .update(cx, |l, cx| l.chain_shows(id, Some(wanted), cx));
        }
    }

    fn plan(&self, cx: &App) -> Option<(Book, Plan)> {
        let book = self.book(cx)?;
        let live = &self.h.market.read(cx).live;
        let price = |share: Share| live.live_quote(Instrument::Share(share)).map(|q| q.last);
        let plan = plan(&self.list(), &book, self.typed.asked()?, price);
        Some((book, plan))
    }

    fn account(&self, cx: &App) -> String {
        let practice = self.h.practice.read(cx);
        practice
            .live_account()
            .filter(|_| practice.in_live())
            .map_or_else(|| w::PRACTICE.to_owned(), |account| account.name.clone())
    }

    fn sight(&self, cx: &App) -> Sight {
        Sight {
            typed: self.typed.clone(),
            account: self.account(cx),
            // The one asked about stays as it was shown.
            plan: match (&self.sure, self.step) {
                (Some((_, plan)), Step::Sure | Step::Placing) => Some(plan.clone()),
                // An amount that can't be read is said at its box.
                _ if self.typed.asked().is_none() => self
                    .book(cx)
                    .map(|book| plan(&[], &book, Asked::default(), |_| None)),
                _ => self.plan(cx).map(|(_, plan)| plan),
            },
            step: self.step,
        }
    }

    /// Another list or amount: nothing is asked about it yet.
    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        if self.step == Step::Sure {
            self.put_away();
        }
        self.stream(cx);
        self.h.save.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    fn pressed(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        match (id, self.step) {
            (press::PLACE, Step::Ready) => {
                self.sure = self.plan(cx).filter(|(_, plan)| plan.orders() > 0);
                if self.sure.is_some() {
                    self.step = Step::Sure;
                }
            }
            (press::NO, Step::Sure) => self.put_away(),
            (press::YES, Step::Sure) => self.place(window, cx),
            _ => return,
        }
        cx.notify();
    }

    /// Hands every order of the plan asked about to the gate, when it would
    /// take them all.
    fn place(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((_, plan)) = &self.sure else {
            return;
        };
        let orders = orders(plan);
        for (name, order) in &orders {
            if let Err(why) = order_gate::would_take(order, cx) {
                let text = format!("{name}: {} {}", why.words(), w::NONE_SENT);
                notices::announce(&said(NoticeTone::Error, text), Some(window), cx);
                self.put_away();
                return;
            }
        }
        self.step = Step::Placing;
        let practice = self.h.practice.clone();
        let mode = practice.read(cx).mode();
        let shown = window.window_handle();
        // The desk's own task, not this widget's: closing the widget half
        // way leaves nothing unsaid.
        cx.spawn(async move |this, cx| {
            let total = orders.len();
            let (sold, bought): (Vec<_>, Vec<_>) =
                orders.into_iter().partition(|(_, order)| sells(order));
            let mut all = send_all(sold, shown, cx).await;
            let mut why = all.stopped();
            if why.is_none() && !bought.is_empty() {
                follow(&mut all.answers, &practice, cx).await;
                why = buys_wait(all.answers.iter().map(|(name, o)| (name.as_str(), o)));
            }
            if why.is_none() {
                let bought = send_all(bought, shown, cx).await;
                why = bought.stopped();
                all.answers.extend(bought.answers);
            }
            let sent = all.answers.iter().filter(|(_, o)| went(o)).count();
            let why = why.or_else(|| {
                let (name, no) = all.answers.iter().find(|(_, o)| !went(o))?;
                Some(format!("{name}: {}", no.words(mode)))
            });
            in_window(shown, cx, |window, cx| {
                notices::announce(&placed_event(sent, total, why.as_deref()), window, cx);
            });
            let _ = this.update(cx, |this, cx| {
                this.sure = None;
                this.step = Step::Reading(now_ist());
                this.reading = None;
                this.refresh(true, cx);
                let practice = this.h.practice.clone();
                practice.update(cx, |p, cx| p.read_again(cx));
                cx.notify();
            });
        })
        .detach();
    }
}

/// Waits for the sales a broker took to fill, reading its orders again and
/// again: a broker's first answer says only that it has the order. Gives up
/// after [`PATIENCE`] reads, or when the desk leaves Live.
async fn follow(
    sold: &mut [(String, Outcome)],
    practice: &Entity<PracticeDesk>,
    cx: &mut AsyncApp,
) {
    let taken = |(_, o): &(String, Outcome)| matches!(o, Outcome::Accepted { .. });
    for _ in 0..PATIENCE {
        if !sold.iter().any(taken) {
            return;
        }
        practice.update(cx, |p, cx| p.read_live(cx));
        cx.background_executor().timer(LOOK).await;
        let gone = practice.read_with(cx, |p, _| {
            if !p.in_live() {
                return true;
            }
            if let Some(book) = p.live_book() {
                for (_, outcome) in &mut *sold {
                    *outcome = live_sheet::since(outcome.clone(), book);
                }
            }
            false
        });
        if gone {
            return;
        }
    }
}

/// The plan's orders, each with its share's name: the shares sold first,
/// since they free the money the others need.
fn orders(plan: &Plan) -> Vec<(String, DeskOrder)> {
    let of = |want: Side| {
        plan.rows
            .iter()
            .filter(move |row| row.order.is_some_and(|(side, _)| side == want))
    };
    of(Side::Sell)
        .chain(of(Side::Buy))
        .filter_map(|row| {
            let (side, lots) = row.order?;
            let intent = Intent::Trade {
                instrument: Instrument::Share(row.share),
                side,
                lots,
            };
            let mut order = DeskOrder::new(intent, Source::Button);
            order.product = crate::practice_order::DELIVERY;
            order.at_market = true;
            Some((row.share.label(), order))
        })
        .collect()
}

fn sells(order: &DeskOrder) -> bool {
    let Intent::Trade { side, .. } = order.intent;
    side == Side::Sell
}

/// What became of some orders.
struct Sent {
    answers: Vec<(String, Outcome)>,
    /// Whether the gate refused one, so those after it were not sent.
    refused: bool,
}

impl Sent {
    fn stopped(&self) -> Option<String> {
        self.refused.then(|| w::STOPPED.to_owned())
    }
}

/// Hands `orders` to the gate, one after another, stopping at the first it
/// refuses.
async fn send_all(
    orders: Vec<(String, DeskOrder)>,
    shown: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Sent {
    let mut sent = Sent {
        answers: Vec::new(),
        refused: false,
    };
    for (name, order) in orders {
        let answer = in_window(shown, cx, |window, cx| order_gate::send(order, window, cx));
        let Some(answer) = answer else {
            sent.refused = true;
            break;
        };
        sent.answers.push((name, answer.await));
        cx.background_executor().timer(APART).await;
    }
    sent
}

fn said(tone: NoticeTone, text: String) -> Event {
    Event::new(Category::Orders, tone, desk::WIDGET_REBALANCE, text).link(WidgetKind::Rebalance)
}

/// What the desk says once the orders have gone: how many of its `total`
/// went, and `why` the rest did not.
fn placed_event(sent: usize, total: usize, why: Option<&str>) -> Event {
    let count = w::sent(sent, total);
    match why {
        Some(why) => said(NoticeTone::Warning, format!("{count} {why}")),
        None => said(NoticeTone::Info, count),
    }
}

fn whole(value: impl Into<Decimal>) -> String {
    en_in::number(value.into(), 0)
}

/// `part` in percent, with the decimals it has, two at the most.
fn percent(part: Decimal) -> String {
    let part = part.round_dp(2).normalize();
    en_in::percent(part, part.scale())
}

/// The widget's page.
#[must_use]
pub fn page(sight: &Sight) -> Page {
    let mut b = Builder::widget();
    let still = matches!(sight.step, Step::Placing | Step::Reading(_));
    let list = read_list(&sight.typed.list);
    b.pair(
        "what",
        vec![NotedField {
            id: press::LIST.to_owned(),
            field: Field {
                label: Some(w::LIST.to_owned()),
                hint: w::LIST_HINT.to_owned(),
                value: Some(sight.typed.list.clone()),
                error: list.as_ref().err().map(|wrong| wrong.words()),
                lines: Some(6),
                readonly: still,
                ..Field::default()
            },
            note: Some(w::LIST_MEANS.to_owned()),
        }],
    );
    let money = |id: &str, label: &str, hint: &str, text: &str| NotedField {
        id: id.to_owned(),
        field: Field {
            label: Some(label.to_owned()),
            hint: hint.to_owned(),
            value: Some(text.to_owned()),
            error: amount(text).is_none().then(|| w::NOT_AN_AMOUNT.to_owned()),
            numeric: true,
            readonly: still,
            ..Field::default()
        },
        note: None,
    };
    b.pair(
        "money",
        vec![
            money(press::TOTAL, w::TOTAL, w::TOTAL_HINT, &sight.typed.total),
            money(press::LEAST, w::LEAST, w::LEAST_HINT, &sight.typed.least),
        ],
    );
    b.controls(
        "choose",
        vec![Control::Switch {
            id: press::OTHERS.to_owned(),
            label: w::SELL_OTHERS.to_owned(),
            on: sight.typed.sell_others,
        }],
    );
    let Some(plan) = &sight.plan else {
        b.empty("nothing", w::NO_ACCOUNT, w::NO_ACCOUNT_DETAIL);
        return b.finish();
    };
    let Ok(list) = list else {
        return b.finish();
    };
    if plan.rows.is_empty() || sight.typed.asked().is_none() {
        b.quiet("how", w::HOW);
        return b.finish();
    }
    b.table("plan", table(plan));
    match plan.total {
        None => {
            b.warning("total", w::NO_TOTAL);
        }
        Some(total) if total.is_zero() => {
            b.warning("total", w::NO_AMOUNT);
        }
        Some(_) => {}
    }
    if plan.orders() > 0 {
        let rupees = |value| en_in::rupees(value, 0);
        let only_buys = plan.sells.is_zero();
        let mut sums = if only_buys {
            w::only_buys(&rupees(plan.buys))
        } else {
            w::sums(&rupees(plan.sells), &rupees(plan.buys))
        };
        let left = Decimal::ONE_HUNDRED - list.iter().map(|one| one.percent).sum::<Decimal>();
        // A third of 100 three times leaves nothing worth a word.
        if !list.is_empty() && left.round_dp(2) > Decimal::ZERO {
            sums = format!("{sums} {}", w::cash(&percent(left)));
        }
        b.text("sums", sums, Tone::Plain);
        if !only_buys && plan.needs() > Decimal::ZERO {
            b.quiet("needs", w::needs(&rupees(plan.needs())));
        }
    } else if plan.total.is_some_and(|total| total > Decimal::ZERO) {
        let fine = plan.rows.iter().all(|row| row.stand == Stand::Fine);
        b.quiet("none", if fine { w::MATCHES } else { w::NOTHING_NOW });
    }
    act(&mut b, sight, plan.orders());
    b.quiet("how", w::HOW);
    b.finish()
}

/// The button that places the orders, or what stands in its place.
fn act(b: &mut Builder, sight: &Sight, count: usize) {
    match sight.step {
        Step::Ready if count == 0 => {}
        Step::Ready => {
            b.controls(
                "act",
                vec![button(press::PLACE, &w::place(count), Look::Primary, false)],
            );
        }
        Step::Sure => {
            b.text("sure", w::sure(count, &sight.account), Tone::Plain);
            b.controls(
                "act",
                vec![
                    button(press::YES, &w::place(count), Look::Primary, false),
                    button(press::NO, w::NOT_NOW, Look::Outline, false),
                ],
            );
        }
        Step::Placing => {
            b.quiet("act", w::PLACING);
        }
        Step::Reading(_) => {
            b.quiet("act", w::READING);
        }
    }
}

fn table(plan: &Plan) -> Table {
    let figure = |title: &str, width: f32| {
        let mut c: Column = column(title, width, false);
        c.end = true;
        c.numbers = true;
        c
    };
    Table {
        columns: vec![
            column(w::SHARE, 104.0, true),
            figure(w::NOW, 64.0),
            figure(w::LISTED, 64.0),
            figure(w::ORDER, 108.0),
        ],
        rows: plan.rows.iter().map(|row| cells(row, plan)).collect(),
    }
}

/// A share's line: what it is worth of the total now, what the list asks,
/// and the order between the two.
fn cells(row: &Row, plan: &Plan) -> Vec<Cell> {
    let part = |count: u64| {
        let total = plan.total.filter(|total| *total > Decimal::ZERO)?;
        let share = row.price? * Decimal::from(count) / total;
        Some(percent((share * Decimal::ONE_HUNDRED).round_dp(1)))
    };
    let why = match row.stand {
        Stand::Fine => None,
        Stand::NoPrice => Some(w::NO_PRICE),
        Stand::Busy(Busy::Open) => Some(w::OPEN),
        Stand::Busy(Busy::Today) => Some(w::TODAY),
        Stand::Small => Some(w::SMALL),
        Stand::Only(_) => Some(w::PLEDGED),
        Stand::Most => Some(w::MOST),
    };
    let (order, tone) = match row.order {
        Some((Side::Buy, count)) => (format!("{} {}", w::BUY, whole(count)), Tone::Up),
        Some((Side::Sell, count)) => (format!("{} {}", w::SELL, whole(count)), Tone::Down),
        None => (w::NONE.to_owned(), Tone::Muted),
    };
    let worth = why
        .map(str::to_owned)
        .or_else(|| row.value().map(|value| en_in::rupees(value, 0)));
    vec![
        noted(
            row.share.label(),
            row.percent.is_none().then(|| w::NOT_LISTED.to_owned()),
            Tone::Plain,
        ),
        noted(whole(row.held), part(row.held), Tone::Plain),
        noted(
            row.want.map_or_else(|| desk::NO_VALUE.to_owned(), whole),
            row.percent.map(percent),
            Tone::Plain,
        ),
        noted(order, worth, tone),
    ]
}

impl ScreenPanel for RebalancePanel {
    fn shows_amounts(&self) -> bool {
        true
    }

    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        Screen::Page(Box::new(page(&self.sight(cx))))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        if matches!(self.step, Step::Placing | Step::Reading(_)) {
            return;
        }
        match action {
            Action::Press { id } => self.pressed(&id, window, cx),
            Action::Check { id, on } if id == press::OTHERS => {
                self.typed.sell_others = on;
                self.changed(cx);
            }
            Action::Field { id, text } => {
                let slot = match id.as_str() {
                    press::LIST => &mut self.typed.list,
                    press::TOTAL => &mut self.typed.total,
                    press::LEAST => &mut self.typed.least,
                    _ => return,
                };
                if *slot != text {
                    *slot = text;
                    self.changed(cx);
                }
            }
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for RebalancePanel {}
impl Focusable for RebalancePanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for RebalancePanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(self.typed.to_saved());
        state
    }
}
impl Panel for RebalancePanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_REBALANCE,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_REBALANCE.into())
    }
}

impl Render for RebalancePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_REBALANCE,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::share::Listed;
    use flinttrade_desk_core::rebalance::Have;
    use flinttrade_screens::tracking::page::Part;

    fn nse(code: &str) -> Share {
        Share::new(Listed::Nse, code).expect("a code")
    }

    /// `text` against ten INFY and four SBIN held, each share at 100.
    fn sight(text: &str, sell_others: bool) -> Sight {
        let typed = Typed {
            list: text.to_owned(),
            sell_others,
            ..Typed::default()
        };
        let book = Book {
            held: [("INFY", 10), ("SBIN", 4)]
                .map(|(code, held)| (nse(code), Have { held, free: held }))
                .into(),
            ..Book::default()
        };
        let list = read_list(text).unwrap_or_default();
        let plan = plan(&list, &book, typed.asked().expect("amounts"), |_| {
            Some(Decimal::ONE_HUNDRED)
        });
        Sight {
            typed,
            account: w::PRACTICE.to_owned(),
            plan: Some(plan),
            step: Step::Ready,
        }
    }

    fn ids(page: &Page) -> Vec<&str> {
        page.blocks.iter().map(|b| b.id.as_str()).collect()
    }

    fn part<'a>(page: &'a Page, id: &str) -> Option<&'a Part> {
        page.blocks.iter().find(|b| b.id == id).map(|b| &b.part)
    }

    #[::core::prelude::v1::test]
    fn the_shares_sold_go_first_for_delivery_at_the_market() {
        let sight = sight("TCS 50\nINFY 50", true);
        let orders = orders(sight.plan.as_ref().expect("a plan"));
        let sent: Vec<_> = orders
            .iter()
            .map(|(name, order)| {
                let Intent::Trade { lots, .. } = order.intent;
                assert_eq!(order.product, crate::practice_order::DELIVERY);
                assert!(order.at_market && !order.closes);
                (name.as_str(), sells(order), lots)
            })
            .collect();
        // 1,400 in all: seven of each.
        assert_eq!(
            sent,
            [("INFY", true, 3), ("SBIN", true, 4), ("TCS", false, 7)]
        );
    }

    #[::core::prelude::v1::test]
    fn placing_asks_once_more_and_then_offers_nothing_until_the_account_is_read() {
        let mut sight = sight("TCS 50\nINFY 50", false);
        let buttons = |sight: &Sight| -> Vec<String> {
            let Some(Part::Controls { controls }) = part(&page(sight), "act").cloned() else {
                return Vec::new();
            };
            controls
                .into_iter()
                .filter_map(|c| match c {
                    Control::Button { id, .. } => Some(id),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(buttons(&sight), [press::PLACE]);
        sight.step = Step::Sure;
        assert_eq!(buttons(&sight), [press::YES, press::NO]);
        for step in [Step::Placing, Step::Reading(now_ist())] {
            sight.step = step;
            assert!(buttons(&sight).is_empty());
        }
    }

    #[::core::prelude::v1::test]
    fn a_wrong_list_or_no_account_shows_no_orders() {
        let wrong = page(&sight("TCS x", true));
        assert!(!ids(&wrong).contains(&"plan") && !ids(&wrong).contains(&"act"));
        let mut unread = sight("TCS 50", false);
        unread.plan = None;
        let unread = page(&unread);
        assert!(ids(&unread).contains(&"nothing") && !ids(&unread).contains(&"act"));
        let mut amount = sight("TCS 50", false);
        "lots".clone_into(&mut amount.typed.total);
        assert!(!ids(&page(&amount)).contains(&"act"));
    }

    #[::core::prelude::v1::test]
    fn the_plan_fits_a_narrow_panel() {
        let page = page(&sight("TCS 50\nINFY 50", true));
        let Some(Part::Table { table }) = part(&page, "plan") else {
            panic!("no plan");
        };
        let wide: f32 = table.columns.iter().map(|c| c.width).sum();
        assert!(wide <= 344.0, "{wide} points");
        assert!(table.rows.iter().all(|r| r.len() == table.columns.len()));
    }

    #[::core::prelude::v1::test]
    fn what_was_typed_is_kept_with_the_layout() {
        let typed = Typed {
            list: "TCS 40\nINFY 60".to_owned(),
            total: "50000".to_owned(),
            least: "500".to_owned(),
            sell_others: true,
        };
        assert_eq!(Typed::saved(Some(&typed.to_saved())), typed);
        assert_eq!(Typed::saved(None), Typed::default());
    }
}
