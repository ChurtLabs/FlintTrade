//! The order ladder widget: the prices of the instrument on its link colour
//! a row each, the five levels of the book beside them, and the user's own
//! resting orders at the outer edges. A press beside a price places a limit
//! order at it; a press on an own order cancels it.
//!
//! One-press orders start off, and go off again when the widget shows
//! another instrument or the desk's mode changes, so no press meant for one
//! places the other. Every order goes through the desk's one order function
//! ([`order_gate::submit`]), which decides, and every cancel through
//! [`order_gate::cancel`]. The rows and what stands on them are
//! [`flinttrade_desk_core::ladder`]'s; the screen is NSH's
//! ([`crate::screen_host`]).

use std::time::{Duration, Instant};

use flinttrade_core::{
    Decimal,
    codes::{Mode, Side},
};
use flinttrade_desk_core::ladder::{self as core, Resting, SPANS};
use flinttrade_desk_core::ticket_view;
use flinttrade_screens::tracking::{
    Action, Choice, Choices, Dial, Group, Screen, Tone,
    ladder::{self as drawn, Ladder},
    scalper::Side as ScreenSide,
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{self, desk, glossary, ladder as w, ticket as ticket_words},
};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::{WidgetHandles, depth};
use crate::{
    depth_view,
    instrument::Instrument,
    live::{book::Contract, prices::LivePrices},
    order_gate::{self, DeskOrder, Intent, Source},
    screen_host::{self, Mount, ScreenPanel},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "OrderLadder";

/// How long after the rows move a press on one places nothing.
const SETTLE: Duration = Duration::from_millis(400);

/// What the user set on the ladder, and where its rows stand.
#[derive(Clone, Debug, PartialEq)]
struct Settings {
    /// The lots, or shares, a press orders, as typed.
    lots: String,
    /// The product, by its place in [`ticket_view::products`].
    product: usize,
    /// The steps a row spans, by its place in [`SPANS`]; none until the
    /// price is known or the user picks.
    span: Option<usize>,
    /// The middle row's price.
    centre: Option<Decimal>,
    /// A press places an order.
    on: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            lots: "1".to_owned(),
            product: 0,
            span: None,
            centre: None,
            on: false,
        }
    }
}

/// The rows' span to start with: the smallest that shows a fiftieth of a
/// percent of the price either way, so they hold still long enough to press.
fn first_span(last: Decimal, step: Decimal) -> usize {
    let reach = last * Decimal::new(2, 4);
    let rows = Decimal::from(core::EACH_WAY);
    SPANS
        .iter()
        .position(|&steps| step * Decimal::from(steps) * rows >= reach)
        .unwrap_or(SPANS.len() - 1)
}

impl Settings {
    /// Moves the rows after the price when it nears their end.
    fn follow(&mut self, last: Option<Decimal>, step: Option<Decimal>) {
        let (Some(last), Some(step)) = (last, step) else {
            return;
        };
        let span = *self.span.get_or_insert_with(|| first_span(last, step));
        let span = step * Decimal::from(SPANS[span.min(SPANS.len() - 1)]);
        self.centre = core::centre_on(self.centre, last, span);
    }

    /// Starts again for another instrument: its rows are elsewhere, and a
    /// press must be allowed again.
    fn restart(&mut self) {
        self.span = None;
        self.centre = None;
        self.product = 0;
        self.on = false;
    }
}

/// What the ladder reads to be drawn.
struct Reads<'a> {
    live: &'a LivePrices,
    shown: Instrument,
    offered: &'a [(Instrument, String)],
    mode: Option<Mode>,
    own: &'a [Resting],
    /// Units held, their average price and product.
    held: &'a [(i64, Decimal, String)],
    now: flinttrade_core::ist::IstDateTime,
}

/// A price as an order takes it.
fn key_of(price: Decimal) -> String {
    price.normalize().to_string()
}

fn chosen(group: Group, labels: Vec<String>, at: usize) -> Choices {
    Choices {
        group,
        choices: labels
            .into_iter()
            .enumerate()
            .map(|(i, label)| Choice {
                label,
                chosen: i == at,
            })
            .collect(),
    }
}

/// The units held, in words, one part for each product.
fn held_line(held: &[(i64, Decimal, String)], shown: Instrument, contract: &Contract) -> String {
    held.iter()
        .filter(|(units, ..)| *units != 0)
        .map(|(units, average, product)| {
            let lot = i64::from(contract.lot_size.max(1));
            let lots = units.abs() / lot;
            // A part of a lot is said in units, never rounded away.
            let count = if units % lot == 0 {
                ticket_view::count(shown, u32::try_from(lots).unwrap_or(u32::MAX))
            } else {
                w::units(&en_in::quantity(units.abs()))
            };
            let price = en_in::rupees(*average, 2);
            let line = if *units > 0 {
                w::hold(&count, &price)
            } else {
                w::sold(&count, &price)
            };
            format!("{line} · {product}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The ladder's screen.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn screen(set: &Settings, reads: &Reads<'_>) -> Ladder {
    let Reads { live, shown, .. } = *reads;
    let share = shown.as_share().is_some();
    let lots = order_gate::read_of(shown, &set.lots);
    let view = depth_view::build_live(live, shown, reads.now);
    let picked = reads.offered.iter().position(|(i, _)| *i == shown);
    let labels = reads.offered.iter().map(|(_, l)| l.clone()).collect();
    let mut out = Ladder {
        picker: Some(chosen(
            Group::Instrument,
            labels,
            picked.unwrap_or(usize::MAX),
        )),
        name: shown.symbol(),
        ltp: view.as_ref().map(|v| v.ltp.clone()).unwrap_or_default(),
        change: view.as_ref().map(|v| v.change.clone()).unwrap_or_default(),
        change_tone: match view.as_ref().and_then(|v| v.up) {
            Some(true) => Tone::Up,
            Some(false) => Tone::Down,
            None => Tone::Plain,
        },
        held: w::NONE_HELD.to_owned(),
        lots: set.lots.clone(),
        lots_name: if share {
            ticket_words::SHARES
        } else {
            glossary::LOTS
        }
        .to_owned(),
        fewer: lots.is_some_and(|lots| lots > order_gate::MIN_LOTS),
        more: lots.is_some_and(|lots| lots < order_gate::most_of(shown)),
        products: Some(chosen(
            Group::Product,
            ticket_view::products(shown)
                .into_iter()
                .map(|p| words::product_detail(p).to_owned())
                .collect(),
            set.product,
        )),
        on: set.on,
        on_label: w::ONE_PRESS.to_owned(),
        note: if reads.mode.is_none() {
            w::NO_MODE
        } else if lots.is_none() {
            ticket_words::LOTS_NOT_READ
        } else if set.on {
            w::ON
        } else {
            w::OFF
        }
        .to_owned(),
        centre: w::CENTRE.to_owned(),
        columns: [w::YOURS, w::BUYERS, glossary::PRICE, w::SELLERS, w::YOURS]
            .map(str::to_owned)
            .to_vec(),
        cancel_all: (!reads.own.is_empty()).then(|| w::cancel_all(reads.own.len())),
        ..Ladder::default()
    };
    let contract = live.book().and_then(|book| book.contract(shown));
    let step = contract.as_ref().and_then(|c| c.price_step);
    let Some((contract, step, centre, span)) = contract
        .zip(step)
        .zip(set.centre)
        .zip(set.span)
        .map(|(((contract, step), centre), span)| (contract, step, centre, span))
    else {
        let has_price = live.quote(shown).is_some();
        let words = if has_price { w::NO_STEP } else { w::NO_PRICE };
        out.empty = Some(words.to_owned());
        return out;
    };
    let held = held_line(reads.held, shown, &contract);
    out.holds = !held.is_empty();
    if out.holds {
        out.held = held;
    }
    let of_step = |steps: u32| step * Decimal::from(steps);
    out.spans = Some(chosen(
        Group::Span,
        SPANS
            .iter()
            .map(|&steps| format!("{} {}", w::ROW, en_in::price(of_step(steps))))
            .collect(),
        span,
    ));
    let rows = core::Ladder::build(live, shown, reads.own, (centre, of_step(SPANS[span])));
    let most = rows.most().max(1) as f64;
    let quantity = |units: u64| match units {
        0 => String::new(),
        units => en_in::quantity(i64::try_from(units).unwrap_or(i64::MAX)),
    };
    let mine = |mine: &core::Mine| match mine.units {
        0 => String::new(),
        units => core::counted(units, &contract),
    };
    let count = ticket_view::count(shown, lots.unwrap_or(order_gate::MIN_LOTS));
    out.rungs = rows
        .rungs
        .iter()
        .enumerate()
        .map(|(i, rung)| {
            let price = en_in::rupees(rung.price, en_in::price_places(step));
            drawn::Rung {
                key: key_of(rung.price),
                price: en_in::number(rung.price, en_in::price_places(step)),
                bid: quantity(rung.bid),
                ask: quantity(rung.ask),
                bid_fill: (rung.bid as f64 / most) as f32,
                ask_fill: (rung.ask as f64 / most) as f32,
                buys: mine(&rung.buys),
                sells: mine(&rung.sells),
                names: [
                    w::buy_at(&count, &price),
                    w::sell_at(&count, &price),
                    w::cancel_buys(&price),
                    w::cancel_sells(&price),
                ],
                last: rows.last == Some(i),
            }
        })
        .collect();
    if let Some(v) = view.filter(depth_view::DepthView::has_book) {
        out.bid_share = Some(v.bid_share);
        let gap = core::spread(live, shown, reads.now)
            .map(|gap| format!("{} {gap}", desk::SPREAD))
            .unwrap_or_default();
        out.shares = (v.shares.0, gap, v.shares.1);
    }
    out.outside = (rows.outside > 0).then(|| w::outside(rows.outside));
    out
}

/// The order a press on `side` of the row at `price` asks the gate for, and
/// nothing while presses are off, the count does not read or the price is
/// none of the rows'.
fn order_of(set: &Settings, shown: Instrument, side: ScreenSide, price: &str) -> Option<DeskOrder> {
    let lots = order_gate::read_of(shown, &set.lots).filter(|_| set.on)?;
    let price: Decimal = price.parse().ok().filter(|p| *p > Decimal::ZERO)?;
    let product = *ticket_view::products(shown).get(set.product)?;
    let intent = Intent::Trade {
        instrument: shown,
        side: side_of(side),
        lots,
    };
    Some(
        DeskOrder::new(intent, Source::Ladder)
            .for_product(product)
            .at_limit(Some(price)),
    )
}

const fn side_of(side: ScreenSide) -> Side {
    match side {
        ScreenSide::Buy => Side::Buy,
        ScreenSide::Sell => Side::Sell,
    }
}

/// The order ladder panel.
pub struct LadderPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The widget's own pick, kept for when it is not linked.
    own: Instrument,
    /// What it last showed.
    followed: Instrument,
    /// The mode it was last drawn in.
    mode: Option<Mode>,
    set: Settings,
    /// When the rows last moved.
    moved: Option<Instant>,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl LadderPanel {
    /// A ladder restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        // The live prices stop streaming its book once it closes.
        let id = cx.entity_id().as_u64();
        let bus = h.links.downgrade();
        cx.on_release(move |_, cx| {
            let _ = bus.update(cx, |l, cx| l.depth_shows(id, None, cx));
        })
        .detach();
        let own = super::chart::saved_instrument(saved);
        let mut this = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            own,
            followed: own,
            mode: h.practice.read(cx).mode(),
            set: Settings::default(),
            moved: None,
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.market, |this, _, cx| this.refresh(cx)),
                cx.observe(&h.links, |this, _, cx| this.refresh(cx)),
                cx.observe(&h.practice, |this, practice, cx| {
                    let mode = practice.read(cx).mode();
                    if this.mode != mode {
                        this.mode = mode;
                        this.set.on = false;
                    }
                    cx.notify();
                }),
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
            ],
        };
        this.refresh(cx);
        this
    }

    /// What the widget shows now.
    fn shown(&self, cx: &App) -> Instrument {
        self.h.links.read(cx).links.follow(self.link, self.own)
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        if shown != self.followed {
            self.followed = shown;
            self.set.restart();
        }
        let id = cx.entity_id().as_u64();
        self.h
            .links
            .update(cx, |l, cx| l.depth_shows(id, Some(shown), cx));
        let live = &self.h.market.read(cx).live;
        let step = live
            .book()
            .and_then(|book| book.contract(shown))
            .and_then(|contract| contract.price_step);
        let before = self.set.centre;
        self.set.follow(live.quote(shown).map(|q| q.last), step);
        if before != self.set.centre {
            self.moved = Some(Instant::now());
        }
        cx.notify();
    }

    fn contract(&self, cx: &App) -> Option<Contract> {
        let shown = self.shown(cx);
        self.h.market.read(cx).live.book()?.contract(shown)
    }

    /// The user's resting orders in what the widget shows.
    fn resting(&self, cx: &App) -> Vec<Resting> {
        let Some(contract) = self.contract(cx) else {
            return Vec::new();
        };
        let practice = self.h.practice.read(cx);
        if practice.in_live() {
            core::live_orders(practice.live_book(), &contract)
        } else if practice.in_practice() {
            core::practice_orders(practice.book(), &contract)
        } else {
            Vec::new()
        }
    }

    /// The units held of what the widget shows, in the account of the mode.
    fn held(&self, cx: &App) -> Vec<(i64, Decimal, String)> {
        let Some(contract) = self.contract(cx) else {
            return Vec::new();
        };
        let practice = self.h.practice.read(cx);
        if practice.in_live() {
            core::live_held(practice.live_book(), &contract)
        } else if practice.in_practice() {
            core::practice_held(practice.positions(), &contract)
        } else {
            Vec::new()
        }
    }

    fn pick(&mut self, instrument: Instrument, cx: &mut Context<'_, Self>) {
        self.own = instrument;
        let link = self.link;
        self.h.links.update(cx, |l, cx| l.set(link, instrument, cx));
        self.refresh(cx);
        self.h.save.update(cx, |_, cx| cx.notify());
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link == self.link {
            return;
        }
        // Leaving a colour keeps what it showed as the widget's own.
        self.own = self.shown(cx);
        self.link = link;
        self.refresh(cx);
        self.h.save.update(cx, |_, cx| cx.notify());
    }

    /// Asks to cancel the user's orders that `which` picks.
    fn cancel(
        &self,
        which: impl Fn(&Resting) -> bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let ids: Vec<String> = self
            .resting(cx)
            .into_iter()
            .filter(|order| which(order))
            .map(|order| order.id)
            .collect();
        for id in ids {
            order_gate::cancel(&id, window, cx);
        }
    }

    /// The ids on `side` of the row at `price`.
    fn on_row(&self, side: ScreenSide, price: &str, cx: &App) -> Vec<String> {
        let live = &self.h.market.read(cx).live;
        let step = self.contract(cx).and_then(|c| c.price_step);
        let (Some(step), Some(centre), Some(span)) = (step, self.set.centre, self.set.span) else {
            return Vec::new();
        };
        let span = step * Decimal::from(SPANS[span]);
        let own = self.resting(cx);
        core::Ladder::build(live, self.shown(cx), &own, (centre, span))
            .rungs
            .into_iter()
            .find(|rung| key_of(rung.price) == price)
            .map(|rung| match side {
                ScreenSide::Buy => rung.buys.ids,
                ScreenSide::Sell => rung.sells.ids,
            })
            .unwrap_or_default()
    }
}

impl ScreenPanel for LadderPanel {
    fn screen(&self, cx: &App) -> Screen {
        let shown = self.shown(cx);
        let market = self.h.market.read(cx);
        let offered = depth::choices(market, shown);
        Screen::Ladder(Box::new(screen(
            &self.set,
            &Reads {
                live: &market.live,
                shown,
                offered: &offered,
                mode: self.h.practice.read(cx).mode(),
                own: &self.resting(cx),
                held: &self.held(cx),
                now: crate::top_bar::now(),
            },
        )))
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        let shown = self.shown(cx);
        match action {
            Action::Choose { group, index } => match group {
                Group::Instrument => {
                    let offered = depth::choices(self.h.market.read(cx), shown);
                    if let Some((instrument, _)) = offered.get(index) {
                        self.pick(*instrument, cx);
                    }
                }
                Group::Product if index < ticket_view::products(shown).len() => {
                    self.set.product = index;
                }
                Group::Span if index < SPANS.len() => {
                    self.set.span = Some(index);
                    self.set.centre = None;
                    self.refresh(cx);
                }
                _ => {}
            },
            Action::Field { id, text } if id == drawn::LOTS => {
                // Held to the limits once it reads; kept as typed until then.
                self.set.lots =
                    order_gate::read_of(shown, &text).map_or(text, |lots| lots.to_string());
            }
            Action::Nudge {
                dial: Dial::Lots,
                by,
            } => {
                let lots = order_gate::read_of(shown, &self.set.lots).unwrap_or(0);
                let lots = i64::from(lots) + i64::from(by);
                self.set.lots = order_gate::clamp_of(shown, lots).to_string();
            }
            Action::Check { id, on } if id == drawn::ONE_PRESS => {
                self.set.on = on && self.mode.is_some();
            }
            Action::Press { id } if id == drawn::CENTRE => {
                self.set.centre = None;
                self.refresh(cx);
            }
            Action::Press { id } if id == drawn::CANCEL_ALL => {
                self.cancel(|_| true, window, cx);
            }
            // The rows had just moved: the press was for the price that
            // stood there before.
            Action::Rung { .. } if self.moved.is_some_and(|at| at.elapsed() < SETTLE) => {}
            Action::Rung { side, price } => {
                if let Some(order) = order_of(&self.set, shown, side, &price) {
                    order_gate::submit(order, window, cx);
                }
            }
            Action::RungCancel { side, price } => {
                let ids = self.on_row(side, &price, cx);
                self.cancel(|order| ids.contains(&order.id), window, cx);
            }
            _ => {}
        }
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for LadderPanel {}
impl Focusable for LadderPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for LadderPanel {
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
impl Panel for LadderPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            format!("{} · {}", desk::WIDGET_LADDER, self.shown(cx).short()),
            self.link,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_LADDER.into())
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

impl Render for LadderPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.h.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_LADDER,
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
    use crate::live::{
        book::{IdBook, testing::engine_answer},
        source::Stage,
    };
    use flinttrade_core::{codes::Product, ist::IstDateTime};
    use flinttrade_view::engine::{PriceLevel, PriceQuote};

    fn d(text: &str) -> Decimal {
        text.parse().expect("decimal")
    }

    fn now() -> IstDateTime {
        IstDateTime::from_unix_millis(1_797_310_230_000).expect("time")
    }

    fn live() -> LivePrices {
        let mut live = LivePrices::default();
        live.set_book(IdBook::from_engine(&engine_answer()));
        live.set_stage(Stage::Streaming);
        live.apply(
            &PriceQuote {
                instrument: "NFO:49229".to_owned(),
                detail: Some("depth".to_owned()),
                snapshot: true,
                last_price: Some(d("24000.10")),
                last_quantity: None,
                last_traded_at: Some(now()),
                previous_close: Some(d("23900")),
                volume: None,
                open_interest: None,
                greeks: None,
                depth: vec![PriceLevel {
                    bid_price: Some(d("24000")),
                    bid_quantity: 65,
                    ask_price: Some(d("24000.50")),
                    ask_quantity: 130,
                }],
            },
            now(),
        );
        live
    }

    fn shown(set: &Settings, live: &LivePrices, own: &[Resting], held: i64) -> Ladder {
        screen(
            set,
            &Reads {
                live,
                shown: Instrument::NIFTY_FUT,
                offered: &[(Instrument::NIFTY_FUT, "NIFTY FUT".to_owned())],
                mode: Some(Mode::Practice),
                own,
                held: &[(held, d("23950"), "MIS".to_owned())],
                now: now(),
            },
        )
    }

    fn following(live: &LivePrices) -> Settings {
        let contract = live.book().and_then(|b| b.contract(Instrument::NIFTY_FUT));
        let mut set = Settings::default();
        set.follow(
            live.quote(Instrument::NIFTY_FUT).map(|q| q.last),
            contract.and_then(|c| c.price_step),
        );
        set
    }

    #[::core::prelude::v1::test]
    fn the_rows_show_the_book_what_is_held_and_the_users_orders() {
        let live = live();
        let lot = i64::from(
            live.book()
                .and_then(|b| b.contract(Instrument::NIFTY_FUT))
                .expect("contract")
                .lot_size,
        );
        let mut set = following(&live);
        let own = [Resting {
            id: "a".to_owned(),
            side: Side::Buy,
            price: d("24000"),
            units: lot * 2,
        }];
        let ladder = shown(&set, &live, &own, -lot);
        assert_eq!(ladder.empty, None);
        assert_eq!(ladder.rungs.len(), 25);
        assert_eq!(ladder.rungs.iter().filter(|r| r.last).count(), 1);
        let row = ladder.rungs.iter().find(|r| r.key == "24000").expect("row");
        assert_eq!((row.bid.as_str(), row.buys.as_str()), ("65", "2"));
        assert_eq!(row.price, "24,000.00");
        assert_eq!(row.names[0], "Buy 1 lot at ₹24,000.00");
        assert_eq!(ladder.held, "You sold 1 lot at ₹23,950.00 · MIS");
        assert_eq!(ladder.cancel_all.as_deref(), Some("Cancel 1 order"));
        assert_eq!(ladder.note, w::OFF);
        set.lots = "x".to_owned();
        assert_eq!(shown(&set, &live, &[], 0).note, ticket_words::LOTS_NOT_READ);
        // Before a price there are no rows to press.
        let none = LivePrices::default();
        let empty = shown(&Settings::default(), &none, &[], 0);
        assert_eq!(empty.empty.as_deref(), Some(w::NO_PRICE));
        assert!(empty.rungs.is_empty());
    }

    #[::core::prelude::v1::test]
    fn a_press_orders_at_its_own_price_and_only_while_presses_are_on() {
        let mut set = Settings {
            lots: "2".to_owned(),
            product: 1,
            ..Settings::default()
        };
        let press = |set: &Settings, price: &str| {
            order_of(set, Instrument::NIFTY_FUT, ScreenSide::Sell, price)
        };
        assert!(press(&set, "24000.5").is_none());
        set.on = true;
        let order = press(&set, "24000.5").expect("an order");
        assert_eq!(order.limit, Some(d("24000.5")));
        assert_eq!(order.product, Product::Nrml);
        assert!(!order.at_market);
        assert_eq!(
            order.intent,
            Intent::Trade {
                instrument: Instrument::NIFTY_FUT,
                side: Side::Sell,
                lots: 2,
            }
        );
        for bad in ["", "0", "-5", "abc"] {
            assert!(press(&set, bad).is_none(), "{bad}");
        }
        // Another instrument asks for the switch again.
        set.restart();
        assert!(!set.on);
    }

    #[::core::prelude::v1::test]
    fn dear_prices_start_with_wider_rows() {
        assert_eq!(first_span(d("180"), d("0.05")), 0);
        assert!(first_span(d("24000"), d("0.05")) > 0);
        assert_eq!(first_span(d("9999999"), d("0.05")), SPANS.len() - 1);
    }
}
