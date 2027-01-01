//! The basket widget: the legs the option chain and the strategy builder
//! gathered, each editable (buy or sell; call, put or the future; strike;
//! expiry; lots), with a multiplier, the net premium at market, and Place
//! basket.
//!
//! Place basket turns the legs into orders ([`Basket::orders`]) and hands
//! each to [`order_gate::submit`], in order, stopping at the first the gate
//! refuses. It first asks the gate about every leg, and sends none when one
//! would be refused. Nothing else here places an order. Its screen is NSH's
//! ([`crate::screen_host`]): a leg is kept by its id, and every press comes
//! back here.

use std::time::Duration;

use flinttrade_core::Decimal;
use flinttrade_core::codes::{Mode, Side};
use flinttrade_core::options::payoff::LegKind;
use flinttrade_screens::tracking::{
    Action, Dial, Figure, LegEdit, Notice, Screen, Stepper, Tone,
    basket::{Basket as BasketScreen, LegNames, LegRow},
    charges::Charges,
    order_note,
};
use flinttrade_view::words::basket_margin as w;
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary, option_kind},
};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    notification::Notification,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use super::payoff::{Following, option_strikes};
use crate::basket::{self, Basket, BasketLeg, BasketStore, LegOrder, NotAdded};
use crate::chain_view;
use crate::charges::Costs;
use crate::engine::client::AccountId;
use crate::margins::Needed;
use crate::notices::{self, Event, Tone as NoticeTone};
use crate::order_gate::{self, DeskOrder, Intent, Outcome};
use crate::payoff_view::Prices;
use crate::practice::PracticeDesk;
use crate::screen_host::{self, Mount, OnShow, ScreenPanel};
use crate::widgets::WidgetKind;
use flinttrade_desk_core::basket_margin::Shown;
use flinttrade_desk_core::candles::decimal;
use flinttrade_store::notices::Category;

/// The name the layout knows this panel by.
pub const NAME: &str = "Basket";

/// A leg's kind as the basket writes it: CE, PE or FUT.
#[must_use]
pub fn kind_text(kind: LegKind) -> &'static str {
    match kind.option_kind() {
        Some(k) => option_kind(k),
        None => desk::FUT,
    }
}

/// A side as the basket writes it.
#[must_use]
pub const fn side_text(side: Side) -> &'static str {
    match side {
        Side::Buy => desk::BUY,
        Side::Sell => desk::SELL,
    }
}

/// What the desk says after adding to the basket.
#[must_use]
pub fn added_notice<T>(added: Result<T, NotAdded>) -> Notification {
    match added {
        Ok(_) => Notification::info(desk::LEG_ADDED),
        Err(why) => Notification::warning(why.words()),
    }
}

/// The premium of every leg at market, positive for a credit: what selling
/// brings in less what buying pays, in rupees, with the multiplier and
/// `lot` units in a lot of each. `None` while a leg has no price or lot.
#[must_use]
pub fn net_premium(
    basket: &Basket,
    lot: impl Fn(&BasketLeg) -> Option<u32>,
    price: impl Fn(&BasketLeg) -> Option<f64>,
) -> Option<Decimal> {
    basket
        .legs()
        .iter()
        .filter(|l| l.kind != LegKind::Future)
        .map(|l| {
            let units = Decimal::from(basket.order_lots(l)) * Decimal::from(lot(l)?);
            let value = decimal(price(l)?) * units;
            Some(match l.side {
                Side::Buy => -value,
                Side::Sell => value,
            })
        })
        .sum()
}

/// What this widget's note box holds. The basket's note is shared by every
/// basket widget, so a box takes the shared note when it changed elsewhere,
/// and keeps what is typed in it otherwise.
#[derive(Default)]
struct NoteBox {
    text: String,
    /// Moves when the box is to take the shared note.
    reset: u64,
}

impl NoteBox {
    /// `text` was typed in this box.
    fn typed(&mut self, text: &str) {
        text.clone_into(&mut self.text);
    }

    /// The shared note is `note`: whether the box is to take it.
    fn follow(&mut self, note: &str) -> bool {
        if self.text == note {
            return false;
        }
        note.clone_into(&mut self.text);
        self.reset = self.reset.wrapping_add(1);
        true
    }
}

/// The basket panel.
pub struct BasketPanel {
    h: WidgetHandles,
    note: NoteBox,
    /// What placing it will cost.
    costs: Entity<Costs>,
    /// What the broker would block for it.
    needed: Entity<Needed>,
    /// Whether it was drawn since the broker was last asked about it.
    on_show: OnShow,
    follows: Following,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl BasketPanel {
    /// A basket widget on the shared basket.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| {
            this.ask(cx);
            cx.notify();
        });
        let on_basket = cx.observe(&h.basket, |this, store, cx| {
            this.note.follow(store.read(cx).basket.note());
            this.ask(cx);
            cx.notify();
        });
        let engine = h.practice.read(cx).engine().clone();
        let needed = cx.new(|_| Needed::new(engine.clone()));
        let costs = cx.new(|_| Costs::new(engine));
        Following::until_closed(h, cx);
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        Self {
            h: h.clone(),
            note: NoteBox {
                text: h.basket.read(cx).basket.note().to_owned(),
                reset: 0,
            },
            follows: Following::default(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                on_tick,
                on_basket,
                on_look,
                cx.observe(&h.practice, |this, _, cx| {
                    this.price(cx);
                    cx.notify();
                }),
                cx.observe(&costs, |_, _, cx| cx.notify()),
                cx.observe(&needed, |_, _, cx| cx.notify()),
            ],
            costs,
            needed,
            on_show: OnShow::default(),
        }
    }

    /// Asks what the basket's orders will cost, and what they need.
    fn price(&mut self, cx: &mut Context<'_, Self>) {
        let basket = &self.h.basket.read(cx).basket;
        let orders: Vec<DeskOrder> =
            super::payoff::prices(self.h.market.read(cx), basket.underlying())
                .and_then(|prices| basket.orders(&prices.tradable()).ok())
                .unwrap_or_default()
                .into_iter()
                .map(|leg| leg.order)
                .collect();
        self.costs
            .update(cx, |costs, cx| costs.follow(&self.h, &orders, cx));
        // One that is not on the screen does not ask the broker.
        if self.on_show.seen() {
            self.needed
                .update(cx, |needed, cx| needed.follow(&self.h, &orders, cx));
        }
    }

    /// Asks the stream for the legs' strikes.
    fn ask(&mut self, cx: &mut Context<'_, Self>) {
        let basket = &self.h.basket.read(cx).basket;
        let (underlying, strikes) = (basket.underlying(), option_strikes(basket.legs()));
        self.follows
            .ask(&self.h, cx.entity_id(), underlying, strikes, cx);
        self.price(cx);
    }

    fn edit(&self, cx: &mut Context<'_, Self>, change: impl FnOnce(&mut Basket)) {
        self.h.basket.update(cx, |b, cx| b.change(cx, change));
    }

    /// Moves a leg to the next expiry the chain lists, round to the first.
    fn next_expiry(&self, id: u64, cx: &mut Context<'_, Self>) {
        let underlying = self.h.basket.read(cx).basket.underlying();
        let Some(expiries) = super::payoff::prices(self.h.market.read(cx), underlying)
            .map(|prices| prices.expiries())
        else {
            return;
        };
        let now = self
            .h
            .basket
            .read(cx)
            .basket
            .legs()
            .iter()
            .find(|l| l.id == id)
            .map(|l| l.expiry);
        let Some(now) = now else { return };
        let next = expiries
            .iter()
            .position(|e| *e == now)
            .map_or(expiries[0], |i| expiries[(i + 1) % expiries.len()]);
        self.edit(cx, |b| b.set_expiry(id, next));
    }

    /// The orders that place the basket, once the gate would take every one
    /// of them: half a spread is another trade. Else why not.
    fn orders(&self, cx: &App) -> Result<Vec<LegOrder>, String> {
        let basket = &self.h.basket.read(cx).basket;
        let tradable = super::payoff::prices(self.h.market.read(cx), basket.underlying())
            .map(|prices| prices.tradable())
            .ok_or_else(|| desk::NO_LEG_PRICES_DETAIL.to_owned())?;
        let orders = basket
            .orders(&tradable)
            .map_err(|why| why.words().to_owned())?;
        for LegOrder { order, .. } in &orders {
            if let Err(why) = order_gate::would_take(order, cx) {
                return Err(format!(
                    "{}: {} {}",
                    symbol_of(order),
                    why.words(),
                    desk::BASKET_NOT_PLACED
                ));
            }
        }
        Ok(orders)
    }

    /// Hands every leg to the desk order gate, one order each, when the gate
    /// would take them all: the legs bought, then, once those have filled,
    /// the legs sold.
    fn place(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.h.basket.read(cx).basket.placing() {
            return;
        }
        let orders = match self.orders(cx) {
            Ok(orders) => orders,
            Err(why) => {
                notices::announce(
                    &Event::new(
                        Category::Orders,
                        NoticeTone::Error,
                        desk::ORDER_NOT_PLACED,
                        why,
                    )
                    .link(WidgetKind::Basket),
                    Some(window),
                    cx,
                );
                return;
            }
        };
        let store = self.h.basket.clone();
        let practice = self.h.practice.clone();
        let to = goes_to(practice.read(cx));
        store.update(cx, BasketStore::placing);
        let shown = window.window_handle();
        // The desk's own task, not this widget's: closing the widget half
        // way leaves nothing unsaid.
        cx.spawn(async move |_, cx| {
            let total = orders.len();
            let (bought, sold): (Vec<_>, Vec<_>) =
                orders.into_iter().partition(|leg| buys(&leg.order));
            let mut legs = send_all(bought, &practice, &to, shown, cx).await;
            let mut why = legs.stopped();
            if why.is_none() && !sold.is_empty() {
                wait_for_fills(&mut legs.answers, &practice, &to, cx).await;
                why = basket::sells_wait(
                    legs.answers.iter().map(|a| (a.symbol.as_str(), &a.outcome)),
                );
            }
            if why.is_none() {
                let sold = send_all(sold, &practice, &to, shown, cx).await;
                why = sold.stopped();
                legs.answers.extend(sold.answers);
            }
            let went: Vec<u64> = legs
                .answers
                .iter()
                .filter(|a| basket::went(&a.outcome))
                .map(|a| a.leg)
                .collect();
            in_window(shown, cx, |window, cx| {
                let event = placed_event(went.len(), total, why.clone());
                store.update(cx, |store, cx| store.placed(&went, why, cx));
                notices::announce(&event, window, cx);
            });
        })
        .detach();
    }
}

/// `charges` with the margin the legs need before them.
fn with_margin(mut charges: Charges, margin: Option<Shown>) -> Charges {
    if let Some(margin) = margin {
        let value = match margin.saved {
            Some(saved) => format!("{} ({saved})", margin.value),
            None => margin.value,
        };
        charges.figures.insert(0, (w::MARGIN.to_owned(), value));
        charges.notes.extend(margin.note);
    }
    charges
}

/// What a leg's order is for, by name.
fn symbol_of(order: &DeskOrder) -> String {
    let Intent::Trade { instrument, .. } = order.intent;
    instrument.symbol()
}

/// Whether a leg's order buys.
fn buys(order: &DeskOrder) -> bool {
    let Intent::Trade { side, .. } = order.intent;
    side == Side::Buy
}

/// What became of one leg.
struct LegAnswer {
    leg: u64,
    symbol: String,
    outcome: Outcome,
}

/// What became of some legs, sent together.
struct Sent {
    answers: Vec<LegAnswer>,
    /// Why those after one were not sent.
    stopped: Option<&'static str>,
}

/// Where orders go: the mode, and in Live the account.
type GoesTo = (Option<Mode>, Option<AccountId>);

/// Where `practice` sends orders now. Every leg of one basket goes to the
/// same place.
fn goes_to(practice: &PracticeDesk) -> GoesTo {
    let mode = practice.mode();
    let account = practice.live_account().filter(|_| practice.in_live());
    (mode, account.map(|account| account.id.clone()))
}

/// In Live, looks at the broker's orders until every leg of `bought` has
/// filled, one of them cannot, or [`basket::HEDGE_WAIT`] is over.
async fn wait_for_fills(
    bought: &mut [LegAnswer],
    practice: &Entity<PracticeDesk>,
    to: &GoesTo,
    cx: &mut AsyncApp,
) {
    let mut waited = Duration::ZERO;
    loop {
        let again = cx.update(|cx| {
            let now = practice.read(cx);
            let outcomes = bought.iter_mut().map(|leg| &mut leg.outcome);
            basket::look_again(outcomes, now.live_book()) && goes_to(now) == *to
        });
        if !again || waited >= basket::HEDGE_WAIT {
            return;
        }
        cx.background_executor().timer(basket::HEDGE_LOOK).await;
        waited += basket::HEDGE_LOOK;
        practice.update(cx, PracticeDesk::read_live);
    }
}

impl Sent {
    /// Why not every leg was sent, when the gate refused one.
    fn stopped(&self) -> Option<String> {
        self.stopped.map(str::to_owned)
    }
}

/// Runs `act` in the window `shown`, or with none once it has closed, so
/// that what is said has somewhere to show.
pub(super) fn in_window<R>(
    shown: AnyWindowHandle,
    cx: &mut AsyncApp,
    act: impl FnOnce(Option<&mut Window>, &mut App) -> R,
) -> R {
    cx.update(|cx| {
        let mut act = Some(act);
        let done = shown.update(cx, |_, window, cx| {
            act.take().map(|act| act(Some(window), cx))
        });
        match (done, act) {
            (Ok(Some(done)), _) => done,
            (_, Some(act)) => act(None, cx),
            (_, None) => unreachable!("it ran"),
        }
    })
}

/// Hands `legs` to the gate, in order, stopping at the first it refuses,
/// and waits for the engine's answer to each. None goes anywhere but `to`.
async fn send_all(
    legs: Vec<LegOrder>,
    practice: &Entity<PracticeDesk>,
    to: &GoesTo,
    shown: AnyWindowHandle,
    cx: &mut AsyncApp,
) -> Sent {
    let mut waiting = Vec::new();
    let mut stopped = None;
    for leg in legs {
        let (id, symbol) = (leg.leg, symbol_of(&leg.order));
        if cx.update(|cx| goes_to(practice.read(cx))) != *to {
            stopped = Some(desk::BASKET_MOVED);
            break;
        }
        let Some(answer) = in_window(shown, cx, |window, cx| {
            order_gate::send(leg.order, window, cx)
        }) else {
            stopped = Some(desk::BASKET_STOPPED);
            break;
        };
        waiting.push((id, symbol, answer));
    }
    let mut answers = Vec::new();
    for (leg, symbol, answer) in waiting {
        let outcome = answer.await;
        answers.push(LegAnswer {
            leg,
            symbol,
            outcome,
        });
    }
    Sent { answers, stopped }
}

/// What the desk says once the basket has been placed: how many of its
/// `total` legs `went`, and `why` the rest did not.
fn placed_event(went: usize, total: usize, why: Option<String>) -> Event {
    let count = |n: usize| en_in::quantity(i64::try_from(n).unwrap_or(0));
    let sent = format!(
        "{}: {} {} {}.",
        desk::LEGS_SENT,
        count(went),
        desk::OF,
        count(total)
    );
    let (tone, text) = match why {
        Some(why) => (NoticeTone::Warning, format!("{sent} {why}")),
        None if went < total => (
            NoticeTone::Warning,
            format!("{sent} {}", desk::LEG_REFUSED_STAYS),
        ),
        None => (NoticeTone::Info, sent),
    };
    Event::new(Category::Orders, tone, desk::WIDGET_BASKET, text).link(WidgetKind::Basket)
}

/// The basket's screen at `prices`, under the Practice banner `banner` when
/// there is one; its notice when it holds no legs. The note box takes the
/// basket's note when `note_reset` moves.
#[must_use]
pub fn screen(
    basket: &Basket,
    prices: &Prices<'_>,
    banner: Option<&str>,
    note_reset: u64,
    charges: Charges,
) -> Screen {
    let banner = banner.map(str::to_owned);
    if basket.is_empty() {
        return Screen::Notice(Notice {
            banner,
            heading: desk::EMPTY_BASKET.to_owned(),
            detail: desk::EMPTY_BASKET_DETAIL.to_owned(),
            foot: Some(desk::BASKET_DETAIL.to_owned()),
        });
    }
    let premium = net_premium(basket, |l| prices.lot(l), |l| prices.price(l)).map_or_else(
        || desk::NO_VALUE.to_owned(),
        |premium| {
            let word = if premium.is_sign_negative() {
                desk::DEBIT
            } else {
                desk::CREDIT
            };
            format!("{word} {}", en_in::rupees(premium.abs(), 2))
        },
    );
    let legs = basket
        .legs()
        .iter()
        .map(|leg| {
            let option = leg.kind != LegKind::Future;
            let tradable = !option || prices.tradable().contains(&leg.expiry);
            let buy = leg.side == Side::Buy;
            LegRow {
                id: leg.id,
                side: side_text(leg.side).to_owned(),
                buy,
                kind: kind_text(leg.kind).to_owned(),
                strike: option.then(|| leg.strike.label()),
                expiry: option.then(|| chain_view::expiry_text(leg.expiry)),
                later: (!tradable).then(|| desk::LATER_EXPIRY_NOTE.to_owned()),
                lots: en_in::number(Decimal::from(basket.order_lots(leg)), 0),
                fewer: leg.lots > order_gate::MIN_LOTS,
                price: prices.price(leg).map_or_else(
                    || desk::NO_VALUE.to_owned(),
                    |p| en_in::number(decimal(p), 2),
                ),
                tone: match (tradable, buy) {
                    (false, _) => Tone::Muted,
                    (true, true) => Tone::Up,
                    (true, false) => Tone::Down,
                },
                names: LegNames {
                    strike: (
                        format!("{} \u{2212}", glossary::STRIKE),
                        format!("{} +", glossary::STRIKE),
                    ),
                    lots: (
                        format!("{} \u{2212}", glossary::LOTS),
                        format!("{} +", glossary::LOTS),
                    ),
                    remove: desk::REMOVE_LEG.to_owned(),
                },
            }
        })
        .collect();
    Screen::Basket(Box::new(BasketScreen {
        banner,
        name: basket.underlying().as_str().to_owned(),
        columns: [
            desk::SIDE,
            glossary::EXPIRY,
            glossary::STRIKE,
            desk::OPTION_KIND,
            glossary::LOTS,
            desk::AT_MARKET,
        ]
        .map(str::to_owned)
        .to_vec(),
        legs,
        multiplier: Stepper {
            dial: Dial::Multiplier,
            label: desk::MULTIPLIER.to_owned(),
            value: format!("×{}", basket.multiplier()),
            down: basket.multiplier() > 1,
            up: basket.multiplier() < crate::basket::max_lots(),
            names: None,
        },
        premium: Figure::new(desk::NET_PREMIUM, premium),
        charges,
        blocked: basket.placing().then(|| desk::PLACING_BASKET.to_owned()),
        warning: basket.held().map(str::to_owned),
        note: super::order_note(basket.note(), note_reset),
        clear: desk::CLEAR_BASKET.to_owned(),
        place: format!("{} ({})", desk::PLACE_BASKET, basket.legs().len()),
        foot: desk::BASKET_DETAIL.to_owned(),
    }))
}

impl ScreenPanel for BasketPanel {
    fn on_show(&mut self) -> Option<&mut OnShow> {
        Some(&mut self.on_show)
    }

    fn screen(&self, cx: &App) -> Screen {
        let market = self.h.market.read(cx);
        let basket = &self.h.basket.read(cx).basket;
        let Some(prices) = super::payoff::prices(market, basket.underlying()) else {
            if market.has_prices() && !basket.is_empty() {
                return super::payoff::waiting();
            }
            return super::payoff::no_market_data();
        };
        let banner = self
            .h
            .practice
            .read(cx)
            .in_practice()
            .then_some(flinttrade_view::words::practice::BANNER);
        let charges = with_margin(self.costs.read(cx).lines(), self.needed.read(cx).shown());
        screen(basket, &prices, banner, self.note.reset, charges)
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::EditLeg { id, edit } => match edit {
                LegEdit::FlipSide => self.edit(cx, |b| b.flip_side(id)),
                LegEdit::NextKind => self.edit(cx, |b| b.next_kind(id)),
                LegEdit::Strike { by } => {
                    let underlying = self.h.basket.read(cx).basket.underlying();
                    let listed = self.h.market.read(cx).strikes(underlying);
                    self.edit(cx, |b| b.step_strike(id, i64::from(by.signum()), &listed));
                }
                LegEdit::NextExpiry => self.next_expiry(id, cx),
                LegEdit::Lots { by } => self.edit(cx, |b| b.add_lots(id, i64::from(by.signum()))),
                LegEdit::Remove => self.edit(cx, |b| b.remove(id)),
            },
            Action::Nudge {
                dial: Dial::Multiplier,
                by,
            } => self.edit(cx, |b| b.add_multiplier(i64::from(by.signum()))),
            Action::ClearBasket => self.edit(cx, Basket::clear),
            Action::PlaceBasket => self.place(window, cx),
            Action::Field { id, text } if id == order_note::ID => {
                let text = order_gate::read_note(&text);
                self.note.typed(&text);
                self.edit(cx, |b| b.set_note(&text));
            }
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for BasketPanel {}
impl Focusable for BasketPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for BasketPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for BasketPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_BASKET,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_BASKET.into())
    }
}
impl Render for BasketPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.on_show.drawn();
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_BASKET,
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
    use crate::basket::NewLeg;
    use crate::feed::Feed;
    use crate::underlying::{Strike, Underlying};
    use flinttrade_core::ist::IstDateTime;
    use time::{Date, Month, Time};

    fn leg(side: Side, kind: LegKind, strike: u32) -> NewLeg {
        NewLeg {
            underlying: Underlying::NIFTY,
            side,
            kind,
            strike: Strike::rupees(strike),
            expiry: IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 15).expect("date"),
                Time::from_hms(15, 30, 0).expect("time"),
            ),
            lots: 1,
        }
    }

    #[::core::prelude::v1::test]
    fn the_screen_keys_legs_by_id_and_says_what_is_not_tradable_yet() {
        let feed = Feed::test_market(
            5,
            Date::from_calendar_date(2026, Month::December, 14).expect("date"),
        );
        let prices = Prices::from(&feed);
        let practice = flinttrade_view::words::practice::BANNER;
        let Screen::Notice(empty) = screen(
            &Basket::default(),
            &(&feed).into(),
            Some(practice),
            0,
            Charges::default(),
        ) else {
            panic!("an empty basket shows its notice");
        };
        assert_eq!(empty.banner.as_deref(), Some(practice));
        assert_eq!(empty.heading, desk::EMPTY_BASKET);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let atm = feed.atm_strike.round() as u32;
        let later = feed.expiries()[1];
        let mut b = Basket::default();
        let near = b
            .add(NewLeg {
                expiry: feed.expiry,
                ..leg(Side::Sell, LegKind::Call, atm)
            })
            .expect("room");
        let far = b
            .add(NewLeg {
                expiry: later,
                ..leg(Side::Buy, LegKind::Put, atm)
            })
            .expect("room");
        let Screen::Basket(shown) = screen(&b, &prices, None, 0, Charges::default()) else {
            panic!("a basket with legs");
        };
        assert_eq!(shown.banner, None);
        assert_eq!(
            shown.legs.iter().map(|l| l.id).collect::<Vec<_>>(),
            [near, far]
        );
        let (n, f) = (&shown.legs[0], &shown.legs[1]);
        assert_eq!(
            (n.side.as_str(), n.buy, n.tone),
            (desk::SELL, false, Tone::Down)
        );
        assert_eq!(n.later, None);
        assert_eq!(f.later.as_deref(), Some(desk::LATER_EXPIRY_NOTE));
        assert_eq!(f.tone, Tone::Muted);
        assert!(!n.fewer, "one lot is the least");
        assert_eq!(
            n.price,
            en_in::number(decimal(prices.price(&b.legs()[0]).expect("a price")), 2)
        );
        let premium = net_premium(&b, |l| prices.lot(l), |l| prices.price(l)).expect("priced");
        assert!(
            shown
                .premium
                .value
                .ends_with(&en_in::rupees(premium.abs(), 2))
        );
        assert_eq!(shown.place, format!("{} (2)", desk::PLACE_BASKET));
        assert!(!shown.multiplier.down && shown.multiplier.up);
        assert_eq!(shown.note.text, "");
        b.set_note("Range day.");
        let Screen::Basket(noted) = screen(&b, &prices, None, 0, Charges::default()) else {
            panic!("a basket with legs");
        };
        assert_eq!(noted.note.text, "Range day.");
    }

    #[::core::prelude::v1::test]
    fn a_note_box_takes_a_note_that_changed_elsewhere_and_keeps_its_own() {
        let mut shown = NoteBox::default();
        // Typed here: the box already has it.
        shown.typed("Range day.");
        assert!(!shown.follow("Range day."));
        assert_eq!(shown.reset, 0);
        // Typed in another basket widget, or emptied with the basket.
        assert!(shown.follow("Breakout."));
        assert!(shown.follow(""));
        assert_eq!(shown.reset, 2);
        assert!(!shown.follow(""));
    }

    #[::core::prelude::v1::test]
    fn the_net_premium_is_a_credit_when_selling_brings_in_more() {
        let mut b = Basket::default();
        b.add(leg(Side::Sell, LegKind::Call, 24_000)).expect("room");
        b.add(leg(Side::Buy, LegKind::Call, 24_200)).expect("room");
        b.add(leg(Side::Buy, LegKind::Future, 0)).expect("room");
        let price = |l: &BasketLeg| {
            Some(if l.strike == Strike::rupees(24_000) {
                120.5
            } else {
                40.25
            })
        };
        // (120.50 - 40.25) x 75 = 6,018.75; the future pays no premium.
        assert_eq!(net_premium(&b, |_| Some(75), price), "6018.75".parse().ok());
        // One leg without a price, and there is no figure.
        let gap = |l: &BasketLeg| price(l).filter(|p| *p > 100.0);
        assert_eq!(net_premium(&b, |_| Some(75), gap), None);
        b.add_multiplier(1);
        assert_eq!(net_premium(&b, |_| Some(75), price), "12037.5".parse().ok());
        assert_eq!(kind_text(LegKind::Put), "PE");
        assert_eq!(kind_text(LegKind::Future), desk::FUT);
        assert_eq!(side_text(Side::Sell), desk::SELL);
    }

    #[::core::prelude::v1::test]
    fn what_was_placed_says_how_many_legs_went_and_why_the_rest_did_not() {
        let all = placed_event(4, 4, None);
        assert_eq!(all.tone, NoticeTone::Info);
        assert_eq!(all.body, "Legs sent: 4 of 4.");
        let held = placed_event(1, 4, Some(format!("X: {}", desk::HEDGE_OPEN)));
        assert_eq!(held.tone, NoticeTone::Warning);
        assert!(held.body.starts_with("Legs sent: 1 of 4. X: "));
        let refused = placed_event(3, 4, None);
        assert!(refused.body.ends_with(desk::LEG_REFUSED_STAYS));
    }

    #[::core::prelude::v1::test]
    fn a_basket_on_its_way_cannot_be_placed_again() {
        let day = Date::from_calendar_date(2026, Month::December, 14).expect("date");
        let feed = Feed::test_market(5, day);
        let prices = Prices::from(&feed);
        let mut b = Basket::default();
        b.add(leg(Side::Buy, LegKind::Call, 24_000)).expect("room");
        for (placing, why) in [(false, None), (true, Some(desk::PLACING_BASKET))] {
            if placing {
                b.start_placing();
            }
            let Screen::Basket(shown) = screen(&b, &prices, None, 0, Charges::default()) else {
                panic!("a basket with legs");
            };
            assert_eq!(shown.blocked.as_deref(), why);
        }
        // A leg that was held says why above the press.
        b.placed(&[], Some(desk::HEDGE_OPEN.to_owned()));
        let Screen::Basket(shown) = screen(&b, &prices, None, 0, Charges::default()) else {
            panic!("a basket with legs");
        };
        assert_eq!(shown.blocked, None);
        assert_eq!(shown.warning.as_deref(), Some(desk::HEDGE_OPEN));
    }
}
