//! The Order in parts widget: one order of the instrument on its link colour,
//! sent a part at a time with a wait between
//! ([`flinttrade_desk_core::parts`]).
//!
//! It asks once more before the first part. Every part then goes through the
//! desk's one order function ([`order_gate::send`]) and its answer is waited
//! for: a part that is refused, or whose answer never comes, stops the rest.
//! So do the Stop button, a change of mode or account, and closing the
//! widget.
//!
//! Its screen is NSH's ([`crate::screen_host`]): a page of blocks
//! ([`page`]).

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use flinttrade_core::{
    Decimal,
    codes::{Mode, Product, Side},
};
use flinttrade_desk_core::{
    engine::client::AccountId,
    orders_view,
    parts::{End, MOST_WAIT, Run, Split},
};
use flinttrade_screens::tracking::{
    Action, Screen, Tone,
    board::{Cell, Table},
    page::{Control, Field, Look, NotedField, Page},
};
use flinttrade_store::notices::Category;
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk, parts as w},
};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::{WidgetHandles, basket::in_window, depth};
use crate::{
    engine::now_ist,
    instrument::Instrument,
    notices::{self, Event, Tone as NoticeTone},
    order_gate::{self, DeskOrder, Intent, Outcome, Refusal, Source},
    page::{Builder, button, column, tab},
    screen_host::{self, Mount, ScreenPanel},
    ticket_view::{self, read_limit},
    widgets::WidgetKind,
};

/// The name the layout knows this panel by.
pub const NAME: &str = "OrderInParts";

/// How often a wait is looked at: the page counts it down.
const BEAT: Duration = Duration::from_millis(500);

mod press {
    pub const PICK: &str = "pick-";
    pub const BUY: &str = "buy";
    pub const SELL: &str = "sell";
    pub const PRODUCT: &str = "product-";
    pub const AT_MARKET: &str = "at-market";
    pub const AT_LIMIT: &str = "at-limit";
    pub const TOTAL: &str = "total";
    pub const EACH: &str = "each";
    pub const WAIT: &str = "wait";
    pub const LIMIT: &str = "limit";
    pub const SEND: &str = "send";
    pub const START: &str = "start";
    pub const NOT_NOW: &str = "not-now";
    pub const STOP: &str = "stop";
}

/// What was typed and chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    total: String,
    each: String,
    wait: String,
    limit: String,
    /// At the user's own limit rather than at the market.
    at_limit: bool,
    side: Side,
    /// By its place in [`ticket_view::products`].
    product: usize,
}

impl Default for Typed {
    fn default() -> Self {
        Self {
            total: String::new(),
            each: String::new(),
            wait: "30".to_owned(),
            limit: String::new(),
            at_limit: false,
            side: Side::Buy,
            product: 0,
        }
    }
}

/// A whole number above 0.
fn whole(text: &str) -> Option<u32> {
    let text = text.trim().replace(',', "");
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    text.parse().ok().filter(|&n| digits && n > 0)
}

/// The order as typed, ready to send in parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    instrument: Instrument,
    side: Side,
    product: Product,
    limit: Option<Decimal>,
    split: Split,
    /// Seconds between two parts.
    wait: u32,
}

impl Order {
    /// The whole of it, counted.
    fn count(&self) -> String {
        ticket_view::count(self.instrument, self.split.total())
    }

    /// One part of it, for the gate.
    fn part(&self, lots: u32, part: crate::practice_order::Part) -> DeskOrder {
        let intent = Intent::Trade {
            instrument: self.instrument,
            side: self.side,
            lots,
        };
        DeskOrder::new(intent, Source::Parts)
            .for_product(self.product)
            .at_market(self.limit.is_none())
            .at_limit(self.limit)
            .as_part(part)
    }

    /// `450 shares`, `BUY 450 shares of RELIANCE`.
    fn words(&self) -> String {
        w::order(
            words::side(self.side),
            &self.count(),
            &self.instrument.symbol(),
        )
    }
}

impl Typed {
    /// The wait, when it reads.
    fn seconds(&self) -> Option<u32> {
        whole(&self.wait).filter(|&wait| wait <= MOST_WAIT)
    }

    /// The parts, when both counts read; why not, when they make none.
    fn split(&self, shown: Instrument) -> Option<Result<Split, String>> {
        let (total, each) = (whole(&self.total)?, whole(&self.each)?);
        let most = order_gate::most_of(shown);
        Some(Split::new(total, each, most).map_err(|problem| problem.words()))
    }

    /// The order it makes of `shown`; `None` while something does not read.
    fn order(&self, shown: Instrument, step: Option<Decimal>) -> Option<Order> {
        Some(Order {
            instrument: shown,
            side: self.side,
            product: *ticket_view::products(shown).get(self.product)?,
            limit: if self.at_limit {
                Some(read_limit(&self.limit, self.side, step).ok()?)
            } else {
                None
            },
            split: self.split(shown)?.ok()?,
            wait: self.seconds()?,
        })
    }
}

/// An order on its way, or the last one that was.
#[derive(Clone, Debug)]
struct Under {
    /// Which one it is, counted up: a task speaks only for its own.
    serial: u64,
    order: Order,
    run: Run,
    mode: Option<Mode>,
    account: Option<AccountId>,
    /// When the next part goes.
    next: Option<Instant>,
}

/// What the page shows.
#[derive(Clone, Debug)]
pub struct Sight<'a> {
    /// What was typed.
    pub typed: &'a Typed,
    /// The instrument on the link colour, and its last price.
    pub shown: Instrument,
    /// Its last price, in words.
    pub price: Option<String>,
    /// The step its prices move in.
    pub step: Option<Decimal>,
    /// The instruments on offer.
    pub offered: &'a [(Instrument, String)],
    /// The desk's mode.
    pub mode: Option<Mode>,
    /// Whose account orders go to.
    pub account: &'a str,
    /// The person is asked once more.
    pub sure: bool,
    /// The order on its way, or the last one, with the seconds until its
    /// next part.
    pub under: Option<(&'a Order, &'a Run, Option<u64>)>,
}

/// The Order in parts panel.
pub struct PartsPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The widget's own pick, kept for when it is not linked.
    own: Instrument,
    /// What it last showed.
    followed: Instrument,
    typed: Typed,
    /// The order the person is asked about.
    sure: Option<Order>,
    under: Option<Under>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PartsPanel {
    /// A widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        // The live prices stop streaming for it once it closes.
        let id = cx.entity_id().as_u64();
        let bus = h.links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| {
                l.chart_shows(id, None, cx);
                l.chain_shows(id, None, cx);
            });
        })
        .detach();
        let own = super::chart::saved_instrument(saved);
        let mut this = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            own,
            followed: own,
            typed: Typed::default(),
            sure: None,
            under: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.market, |_, _, cx| cx.notify()),
                cx.observe(&h.links, |this, _, cx| this.follow(cx)),
                cx.observe(&h.practice, |this, _, cx| this.mode_moved(cx)),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
            ],
        };
        this.follow(cx);
        this
    }

    /// The instrument on its link colour.
    fn shown(&self, cx: &App) -> Instrument {
        self.h.links.read(cx).links.follow(self.link, self.own)
    }

    /// The order `serial`, while it is the last one.
    fn of(&mut self, serial: u64) -> Option<&mut Under> {
        self.under.as_mut().filter(|under| under.serial == serial)
    }

    /// The order parts of which are still to go.
    fn going(&self) -> Option<&Under> {
        self.under.as_ref().filter(|u| u.run.end().is_none())
    }

    /// Has what it orders streamed, with its best prices for an option.
    fn follow(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        if shown != self.followed {
            self.followed = shown;
            // What was asked and typed was for the other one.
            self.sure = None;
            self.typed.product = 0;
            self.typed.limit.clear();
        }
        let going = self.going().map(|under| under.order.instrument);
        let detail: BTreeSet<Instrument> = [going, Some(shown)]
            .into_iter()
            .flatten()
            .filter(|one| one.as_option().is_some())
            .collect();
        let id = cx.entity_id().as_u64();
        self.h.links.update(cx, |l, cx| {
            l.chart_shows(id, Some(going.unwrap_or(shown)), cx);
            l.chain_shows(id, (!detail.is_empty()).then_some(detail), cx);
        });
        cx.notify();
    }

    /// The mode, and in Live the account, orders go to.
    fn goes_to(&self, cx: &App) -> (Option<Mode>, Option<AccountId>) {
        let practice = self.h.practice.read(cx);
        let live = practice.live_account().filter(|_| practice.in_live());
        (practice.mode(), live.map(|account| account.id.clone()))
    }

    fn mode_moved(&mut self, cx: &mut Context<'_, Self>) {
        let to = self.goes_to(cx);
        if let Some(under) = &mut self.under
            && (under.mode, &under.account) != (to.0, &to.1)
        {
            under.run.stop(End::Changed);
        }
        if to.0.is_none() {
            self.sure = None;
        }
        cx.notify();
    }

    fn step(&self, cx: &App) -> Option<Decimal> {
        let live = &self.h.market.read(cx).live;
        live.book()?.contract(self.shown(cx))?.price_step
    }

    /// Sends the order the person was asked about, a part at a time.
    fn start(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(order) = self.sure.take().filter(|_| self.going().is_none()) else {
            return;
        };
        let (mode, account) = self.goes_to(cx);
        let serial = self.under.as_ref().map_or(0, |under| under.serial + 1);
        self.under = Some(Under {
            serial,
            run: Run::new(order.split),
            order: order.clone(),
            mode,
            account,
            next: None,
        });
        self.follow(cx);
        let shown = window.window_handle();
        // The desk's own task, not this widget's: a part on its way when the
        // widget closes is still answered for.
        cx.spawn(async move |this, cx| {
            let mut run = Run::new(order.split);
            loop {
                let next = this.update(cx, |this, cx| this.next(serial, cx));
                let Ok(next) = next else {
                    run.stop(End::Closed);
                    break;
                };
                let Some(part) = next else {
                    break;
                };
                let answer = in_window(shown, cx, |window, cx| order_gate::send(part, window, cx));
                let outcome = match answer {
                    Some(answer) => answer.await,
                    None => cx.update(refused),
                };
                // Kept here too, for when the widget has gone.
                let known = this.update(cx, |this, cx| {
                    let under = this.of(serial)?;
                    under.run.answered(outcome.clone());
                    let wait = Duration::from_secs(under.order.wait.into());
                    under.next = under.run.end().is_none().then(|| Instant::now() + wait);
                    cx.notify();
                    Some(under.run.clone())
                });
                match known {
                    Ok(Some(known)) => run = known,
                    Ok(None) | Err(_) => {
                        run.next(now_ist());
                        run.answered(outcome);
                    }
                }
                while run.end().is_none() {
                    cx.background_executor().timer(BEAT).await;
                    let due = this.update(cx, |this, cx| {
                        cx.notify();
                        this.of(serial).is_none_or(|under| {
                            under.run.end().is_some()
                                || under.next.is_none_or(|at| at <= Instant::now())
                        })
                    });
                    if due.unwrap_or(true) {
                        break;
                    }
                }
            }
            let run = this
                .update(cx, |this, cx| {
                    this.follow(cx);
                    this.of(serial).map(|under| under.run.clone())
                })
                .ok()
                .flatten()
                .unwrap_or(run);
            in_window(shown, cx, |window, cx| {
                notices::announce(&ended(&order, &run), window, cx);
            });
        })
        .detach();
    }

    /// The next part of `serial`, for the gate; `None` once no more go.
    fn next(&mut self, serial: u64, cx: &mut Context<'_, Self>) -> Option<DeskOrder> {
        self.mode_moved(cx);
        let under = self.of(serial)?;
        under.next = None;
        let (lots, part) = under.run.next(now_ist())?;
        Some(under.order.part(lots, part))
    }

    fn pressed(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        match id {
            press::STOP => {
                if let Some(under) = &mut self.under {
                    under.run.stop(End::Stopped);
                }
                return;
            }
            press::START => return self.start(window, cx),
            _ if self.going().is_some() => return,
            press::SEND => {
                let mode = self.h.practice.read(cx).mode();
                let step = self.step(cx);
                self.sure = mode.and_then(|_| self.typed.order(shown, step));
                return;
            }
            press::BUY => self.typed.side = Side::Buy,
            press::SELL => self.typed.side = Side::Sell,
            press::AT_MARKET => self.typed.at_limit = false,
            press::AT_LIMIT => {
                self.typed.at_limit = true;
                if self.typed.limit.is_empty() {
                    let live = &self.h.market.read(cx).live;
                    let last = live.quote(shown).map(|quote| quote.last);
                    self.typed.limit = last.map(|p| p.to_string()).unwrap_or_default();
                }
            }
            id => {
                if let Some(at) = id.strip_prefix(press::PRODUCT) {
                    self.typed.product = at.parse().unwrap_or(0);
                } else if let Some(at) = id.strip_prefix(press::PICK) {
                    let offered = depth::choices(self.h.market.read(cx), shown);
                    let picked = at.parse::<usize>().ok().and_then(|at| offered.get(at));
                    if let Some((instrument, _)) = picked {
                        self.own = *instrument;
                        let (link, own) = (self.link, self.own);
                        self.h.links.update(cx, |l, cx| l.set(link, own, cx));
                        self.follow(cx);
                        self.h.save.update(cx, |_, cx| cx.notify());
                    }
                }
            }
        }
        self.sure = None;
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            // Leaving a colour keeps what it showed as the widget's own.
            self.own = self.shown(cx);
            self.link = link;
            self.follow(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
        }
    }
}

/// What the gate said of the order it has just refused: it keeps every one.
fn refused(cx: &mut App) -> Outcome {
    let desk = crate::app::Desk::global(cx).read(cx);
    let last = desk.account.read(cx).journal().last();
    match last.map(|entry| &entry.outcome) {
        Some(refused @ Outcome::Refused(_)) => refused.clone(),
        _ => Outcome::Refused(Refusal::NoMode),
    }
}

/// What the desk says once no more parts of `order` go.
fn ended(order: &Order, run: &Run) -> Event {
    let (placed, lots) = run.placed();
    let end = run.end().unwrap_or(End::Stopped);
    let tone = if end == End::Done {
        NoticeTone::Info
    } else {
        NoticeTone::Warning
    };
    let text = format!(
        "{}: {} ({}). {}",
        order.words(),
        w::placed(placed, run.split().count()),
        ticket_view::count(order.instrument, lots),
        end.words()
    );
    Event::new(Category::Orders, tone, desk::WIDGET_PARTS, text).link(WidgetKind::Parts)
}

/// The widget's page.
#[must_use]
pub fn page(sight: &Sight<'_>) -> Page {
    let mut b = Builder::widget();
    let going = sight.under.filter(|(_, run, _)| run.end().is_none());
    b.place(if going.is_some() { "going" } else { "form" });
    if let Some((order, run, next)) = going {
        progress(&mut b, order, run);
        let next = next.filter(|_| !run.waiting());
        b.text(
            "next",
            next.map_or_else(
                || w::SENDING.to_owned(),
                |next| w::next_in(&w::long(next.max(1))),
            ),
            Tone::Plain,
        );
        b.controls(
            "act",
            vec![button(press::STOP, w::STOP, Look::Primary, false)],
        );
        b.table("parts", table(order, run));
        b.quiet("how", w::HOW);
        return b.finish();
    }
    form(&mut b, sight);
    if let Some((order, run, _)) = sight.under {
        b.heading("last", w::LAST, None);
        progress(&mut b, order, run);
        if let Some(end) = run.end() {
            let tone = match end {
                End::Done => Tone::Plain,
                End::Stopped => Tone::Muted,
                _ => Tone::Warn,
            };
            b.small("end", end.words(), tone);
            // In full here: a table would cut it short.
            if let Some(why) = refusal(run) {
                b.small("why", why, tone);
            }
        }
        b.table("parts", table(order, run));
    }
    b.finish()
}

/// Why the last part was refused, if it was.
fn refusal(run: &Run) -> Option<String> {
    let outcome = run.sent().last()?.outcome.as_ref()?;
    matches!(outcome, Outcome::Refused(_) | Outcome::EngineRefused(_)).then(|| outcome.words(None))
}

/// What an order is and how much of it was placed.
fn progress(b: &mut Builder, order: &Order, run: &Run) {
    b.text("order", order.words(), Tone::Plain);
    let (placed, _) = run.placed();
    b.quiet("placed", w::placed(placed, run.split().count()));
    if let Some(warning) = run.warning() {
        b.warning("warning", warning);
    }
}

fn form(b: &mut Builder, sight: &Sight<'_>) {
    let Sight { typed, shown, .. } = *sight;
    let share = shown.as_share().is_some();
    let offered = sight.offered.iter().enumerate();
    b.controls(
        "pick",
        offered
            .map(|(at, (one, label))| tab(&format!("{}{at}", press::PICK), label, *one == shown))
            .collect(),
    );
    b.heading("what", &shown.symbol(), sight.price.clone());
    let products = ticket_view::products(shown).into_iter().enumerate();
    let sides: Vec<Control> = vec![
        tab(press::BUY, words::side(Side::Buy), typed.side == Side::Buy),
        tab(
            press::SELL,
            words::side(Side::Sell),
            typed.side == Side::Sell,
        ),
    ];
    b.controls("side", sides);
    let products = products.map(|(at, product)| {
        tab(
            &format!("{}{at}", press::PRODUCT),
            words::product_detail(product),
            at == typed.product,
        )
    });
    b.controls("product", products.collect());
    b.controls(
        "price",
        vec![
            tab(press::AT_MARKET, w::AT_MARKET, !typed.at_limit),
            tab(press::AT_LIMIT, w::AT_LIMIT, typed.at_limit),
        ],
    );
    let field = |id: &str, label: &str, text: &str, error: Option<String>| NotedField {
        id: id.to_owned(),
        field: Field {
            label: Some(label.to_owned()),
            value: Some(text.to_owned()),
            error: error.filter(|_| !text.trim().is_empty()),
            numeric: true,
            ..Field::default()
        },
        note: None,
    };
    let count = |text: &str| whole(text).is_none().then(|| w::NOT_A_COUNT.to_owned());
    let split = typed.split(shown);
    let problem = split.as_ref().and_then(|split| split.clone().err());
    let all = if share {
        w::TOTAL_SHARES
    } else {
        w::TOTAL_LOTS
    };
    b.pair(
        "size",
        vec![
            field(press::TOTAL, all, &typed.total, count(&typed.total)),
            field(
                press::EACH,
                w::EACH,
                &typed.each,
                count(&typed.each).or(problem),
            ),
        ],
    );
    let mut boxes = vec![field(
        press::WAIT,
        w::WAIT,
        &typed.wait,
        typed.seconds().is_none().then(|| w::not_a_wait(MOST_WAIT)),
    )];
    if typed.at_limit {
        let error = read_limit(&typed.limit, typed.side, sight.step).err();
        boxes.push(field(
            press::LIMIT,
            w::LIMIT,
            &typed.limit,
            error.map(|problem| problem.words().to_owned()),
        ));
    }
    b.pair("when", boxes);
    if sight.mode.is_none() {
        b.quiet("mode", w::NO_MODE);
    } else if let Some(order) = typed.order(shown, sight.step) {
        ask(b, sight, &order);
    }
    b.quiet("how", w::HOW);
    match sight.mode {
        Some(Mode::Practice) => {
            b.quiet("counts", w::COUNTS_ONCE);
        }
        Some(Mode::Live) => {
            b.quiet("counts", w::COUNTS_EACH);
        }
        None => {}
    }
}

/// What will happen, and the buttons that start it.
fn ask(b: &mut Builder, sight: &Sight<'_>, order: &Order) {
    let split = order.split;
    let counted = |lots| ticket_view::count(order.instrument, lots);
    let plan = w::plan(
        split.count(),
        &counted(split.each()),
        split.rest().map(counted).as_deref(),
    );
    let takes = u64::from(split.count() - 1) * u64::from(order.wait);
    b.text(
        "plan",
        format!("{plan} {}", w::takes(&w::long(takes))),
        Tone::Plain,
    );
    let side = words::side(order.side);
    if sight.sure {
        let symbol = order.instrument.symbol();
        let sure = w::sure(side, &order.count(), &symbol, sight.account);
        b.text("sure", sure, Tone::Plain);
        b.controls(
            "act",
            vec![
                button(press::START, w::START, Look::Primary, false),
                button(press::NOT_NOW, w::NOT_NOW, Look::Outline, false),
            ],
        );
        return;
    }
    let send = w::send(side, &order.count(), split.count());
    b.controls(
        "act",
        vec![button(press::SEND, &send, Look::Primary, false)],
    );
}

/// The parts handed over, newest first.
fn table(order: &Order, run: &Run) -> Table {
    let rows = run.sent().iter().rev().map(|sent| {
        let result = sent.outcome.as_ref().map_or_else(
            || Cell::toned(w::SENDING, Tone::Muted),
            |outcome| {
                let tone = match orders_view::tone(outcome) {
                    orders_view::Tone::Refused => Tone::Warn,
                    orders_view::Tone::Filled | orders_view::Tone::Open => Tone::Plain,
                };
                Cell::toned(orders_view::outcome_word(outcome), tone)
            },
        );
        vec![
            Cell::plain(en_in::time(sent.at.time())),
            Cell::plain(ticket_view::count(order.instrument, sent.lots)),
            result,
        ]
    });
    Table {
        columns: vec![
            column(w::TIME, 76.0, false),
            column(w::SIZE, 96.0, false),
            column(w::RESULT, 140.0, true),
        ],
        rows: rows.collect(),
    }
}

impl ScreenPanel for PartsPanel {
    fn screen(&self, cx: &App) -> Screen {
        let shown = self.shown(cx);
        let market = self.h.market.read(cx);
        let practice = self.h.practice.read(cx);
        let account = practice
            .live_account()
            .filter(|_| practice.in_live())
            .map_or(w::PRACTICE, |account| account.name.as_str());
        let quote = market.live.quote(shown);
        let now = Instant::now();
        Screen::Page(Box::new(page(&Sight {
            typed: &self.typed,
            shown,
            price: quote.map(|quote| en_in::rupees(quote.last, 2)),
            step: self.step(cx),
            offered: &depth::choices(market, shown),
            mode: practice.mode(),
            account,
            sure: self.sure.is_some(),
            under: self.under.as_ref().map(|under| {
                let next = under.next.map(|at| {
                    let left = at.saturating_duration_since(now);
                    left.as_millis().div_ceil(1_000)
                });
                let next = next.map(|left| u64::try_from(left).unwrap_or(u64::MAX));
                (&under.order, &under.run, next)
            }),
        })))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::Press { id } => self.pressed(&id, window, cx),
            Action::Field { id, text } if self.going().is_none() => {
                let slot = match id.as_str() {
                    press::TOTAL => &mut self.typed.total,
                    press::EACH => &mut self.typed.each,
                    press::WAIT => &mut self.typed.wait,
                    press::LIMIT => &mut self.typed.limit,
                    _ => return,
                };
                if *slot != text {
                    *slot = text;
                    // Nothing was asked about this one yet.
                    self.sure = None;
                }
            }
            _ => return,
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for PartsPanel {}
impl Focusable for PartsPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PartsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let mut saved = super::with_link(Value::Null, self.link);
        if let Value::Object(map) = &mut saved {
            map.insert("instrument".to_owned(), serde_json::json!(self.own));
        }
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for PartsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::WIDGET_PARTS, self.shown(cx).short()),
            self.link,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_PARTS.into())
    }
    fn dropdown_menu(
        &mut self,
        menu: PopupMenu,
        _: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> PopupMenu {
        let this = cx.entity().downgrade();
        super::link_menu(menu, self.link, move |link, cx| {
            let _ = this.update(cx, |p, cx| p.set_link(link, cx));
        })
    }
}

impl Render for PartsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance.clone(),
            desk::WIDGET_PARTS,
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
    use crate::practice_order::Part;
    use crate::share::{Listed, Share};

    fn share() -> Instrument {
        Instrument::Share(Share::new(Listed::Nse, "RELIANCE").expect("a code"))
    }

    fn typed() -> Typed {
        Typed {
            total: "450".to_owned(),
            each: "100".to_owned(),
            ..Typed::default()
        }
    }

    fn text(typed: &Typed, sure: bool, under: Option<(&Order, &Run, Option<u64>)>) -> String {
        let page = page(&Sight {
            typed,
            shown: share(),
            price: None,
            step: None,
            offered: &[],
            mode: Some(Mode::Practice),
            account: w::PRACTICE,
            sure,
            under,
        });
        format!("{:?}", page.blocks)
    }

    #[::core::prelude::v1::test]
    fn the_page_says_what_will_happen_before_it_asks() {
        let form = text(&typed(), false, None);
        for words in [
            "5 parts: 4 of 100 shares and a last one of 50 shares.",
            "The last goes 2 minutes after the first.",
            "BUY 450 shares in 5 parts",
        ] {
            assert!(form.contains(words), "{words}: {form}");
        }
        assert!(!form.contains("\"start\""));
        let sure = text(&typed(), true, None);
        assert!(sure.contains("\"start\"") && sure.contains("in Practice?"));
    }

    #[::core::prelude::v1::test]
    fn what_does_not_read_can_not_be_sent() {
        for (total, each, wait) in [
            ("", "100", "30"),
            ("450", "450", "30"),
            ("450", "0", "30"),
            ("450", "1", "30"),
            ("450", "100", "0"),
            ("450", "100", "3601"),
            ("4.5", "1", "30"),
        ] {
            let typed = Typed {
                total: total.to_owned(),
                each: each.to_owned(),
                wait: wait.to_owned(),
                ..Typed::default()
            };
            assert_eq!(typed.order(share(), None), None, "{total} {each} {wait}");
            assert!(!text(&typed, false, None).contains("\"send\""));
        }
        let limit = Typed {
            at_limit: true,
            ..typed()
        };
        assert_eq!(limit.order(share(), None), None, "no limit typed");
    }

    #[::core::prelude::v1::test]
    fn each_part_asks_the_gate_for_its_own_size_and_says_whose_it_is() {
        let order = Typed {
            at_limit: true,
            limit: "2500".to_owned(),
            side: Side::Sell,
            product: 1,
            ..typed()
        };
        let order = order.order(share(), None).expect("an order");
        let part = order.part(50, Part::Of("7".to_owned()));
        assert_eq!(
            part.intent,
            Intent::Trade {
                instrument: share(),
                side: Side::Sell,
                lots: 50
            }
        );
        assert_eq!(part.part, Some(Part::Of("7".to_owned())));
        assert_eq!(part.product, Product::Cnc);
        assert_eq!(part.limit, Some(Decimal::from(2_500)));
        assert!(!part.at_market && part.source == Source::Parts);
        let market = typed().order(share(), None).expect("an order");
        assert!(market.part(50, Part::First(450)).at_market);
    }

    #[::core::prelude::v1::test]
    fn one_on_its_way_shows_its_parts_and_a_stop_and_no_form() {
        let order = typed().order(share(), None).expect("an order");
        let mut run = Run::new(order.split);
        run.next(now_ist());
        let sending = text(&typed(), false, Some((&order, &run, None)));
        assert!(sending.contains(w::SENDING) && sending.contains("\"stop\""));
        assert!(!sending.contains("\"send\""));
        run.answered(Outcome::Filled {
            order_id: "1".to_owned(),
            warning: String::new(),
        });
        let waiting = text(&typed(), false, Some((&order, &run, Some(12))));
        assert!(waiting.contains("1 of 5 parts placed"));
        assert!(waiting.contains("The next part goes in 12 seconds."));
        run.next(now_ist());
        run.answered(Outcome::EngineRefused("Not enough capital.".to_owned()));
        let stopped = text(&typed(), false, Some((&order, &run, None)));
        for words in [w::REFUSED, "Not enough capital.", "\"send\"", w::LAST] {
            assert!(stopped.contains(words), "{words}: {stopped}");
        }
        assert!(!stopped.contains("\"stop\""));
    }
}
