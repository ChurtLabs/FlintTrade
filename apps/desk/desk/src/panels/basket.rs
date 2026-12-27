//! The basket widget: the legs the option chain and the strategy builder
//! gathered, each editable (buy or sell; call, put or the future; strike;
//! expiry; lots), with a multiplier, the net premium at market, and Place
//! basket.
//!
//! Place basket turns the legs into orders ([`Basket::orders`]) and hands
//! each to [`order_gate::submit`], in order, stopping at the first the gate
//! refuses. Nothing else here places an order. The basket is built on the
//! test market's expiries, and the widget does not read the live prices
//! yet, so it shows its empty state outside the tests and sends nothing
//! from the shipped desk. Its screen is NSH's ([`crate::screen_host`]):
//! a leg is kept by its id, and every press comes back here.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::options::payoff::LegKind;
use flinttrade_screens::tracking::{
    Action, Dial, Figure, LegEdit, Notice, Screen, Stepper, Tone,
    basket::{Basket as BasketScreen, LegNames, LegRow},
    order_note,
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary, option_kind},
};
use gpui_kit::component::{
    WindowExt as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    notification::Notification,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::basket::{Basket, BasketLeg};
use crate::chain_view;
use crate::feed::Feed;
use crate::notices::{self, Event, Tone as NoticeTone};
use crate::order_gate;
use crate::payoff_view;
use crate::screen_host::{self, Mount, ScreenPanel};
use crate::widgets::WidgetKind;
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

/// The premium of every leg at market, positive for a credit: what selling
/// brings in less what buying pays, in rupees, with the multiplier.
#[must_use]
pub fn net_premium(basket: &Basket, price: impl Fn(&BasketLeg) -> f64) -> Decimal {
    basket
        .legs()
        .iter()
        .filter(|l| l.kind != LegKind::Future)
        .map(|l| {
            let units = Decimal::from(basket.order_lots(l)) * Decimal::from(crate::feed::LOT);
            let value = decimal(price(l)) * units;
            match l.side {
                Side::Buy => -value,
                Side::Sell => value,
            }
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
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl BasketPanel {
    /// A basket widget on the shared basket.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |_, _, cx| cx.notify());
        let on_basket = cx.observe(&h.basket, |this, store, cx| {
            this.note.follow(store.read(cx).basket.note());
            cx.notify();
        });
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        Self {
            h: h.clone(),
            note: NoteBox {
                text: h.basket.read(cx).basket.note().to_owned(),
                reset: 0,
            },
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                on_tick,
                on_basket,
                on_look,
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn edit(&self, cx: &mut Context<'_, Self>, change: impl FnOnce(&mut Basket)) {
        self.h.basket.update(cx, |b, cx| b.change(cx, change));
    }

    /// Moves a leg to the next expiry the chain lists, round to the first.
    fn next_expiry(&self, id: u64, cx: &mut Context<'_, Self>) {
        let Some(expiries) = self.h.market.read(cx).feed.as_ref().map(|f| f.expiries()) else {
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

    /// Hands every leg to the desk order gate, one order each.
    fn place(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tradable) = self.h.market.read(cx).feed.as_ref().map(|f| f.expiry) else {
            return;
        };
        let orders = self.h.basket.read(cx).basket.orders(tradable);
        let orders = match orders {
            Ok(orders) => orders,
            Err(refusal) => {
                notices::announce(
                    &Event::new(
                        Category::Orders,
                        NoticeTone::Error,
                        desk::ORDER_NOT_PLACED,
                        refusal.words(),
                    )
                    .link(WidgetKind::Basket),
                    Some(window),
                    cx,
                );
                return;
            }
        };
        let total = orders.len();
        let mut sent = 0;
        for order in orders {
            if !order_gate::submit(order, window, cx) {
                break;
            }
            sent += 1;
        }
        let count = format!(
            "{}: {} {} {}",
            desk::LEGS_SENT,
            en_in::quantity(i64::try_from(sent).unwrap_or(0)),
            desk::OF,
            en_in::quantity(i64::try_from(total).unwrap_or(0))
        );
        if sent == total {
            self.edit(cx, Basket::clear);
            window.push_notification(Notification::success(count).title(desk::WIDGET_BASKET), cx);
        } else {
            window.push_notification(
                Notification::warning(format!("{count}. {}", desk::BASKET_STOPPED))
                    .title(desk::WIDGET_BASKET),
                cx,
            );
        }
    }
}

/// The basket's screen on `feed`, under the Practice banner `banner` when
/// there is one; its notice when it holds no legs. The note box takes the
/// basket's note when `note_reset` moves.
#[must_use]
pub fn screen(basket: &Basket, feed: &Feed, banner: Option<&str>, note_reset: u64) -> Screen {
    let banner = banner.map(str::to_owned);
    if basket.is_empty() {
        return Screen::Notice(Notice {
            banner,
            heading: desk::EMPTY_BASKET.to_owned(),
            detail: desk::EMPTY_BASKET_DETAIL.to_owned(),
            foot: Some(desk::BASKET_DETAIL.to_owned()),
        });
    }
    let premium = net_premium(basket, |l| payoff_view::entry_price(feed, l));
    let premium_word = if premium.is_sign_negative() {
        desk::DEBIT
    } else {
        desk::CREDIT
    };
    let legs = basket
        .legs()
        .iter()
        .map(|leg| {
            let option = leg.kind != LegKind::Future;
            let tradable = !option || leg.expiry == feed.expiry;
            let buy = leg.side == Side::Buy;
            LegRow {
                id: leg.id,
                side: side_text(leg.side).to_owned(),
                buy,
                kind: kind_text(leg.kind).to_owned(),
                strike: option.then(|| en_in::number(Decimal::from(leg.strike), 0)),
                expiry: option.then(|| chain_view::expiry_text(leg.expiry)),
                later: (!tradable).then(|| desk::LATER_EXPIRY_NOTE.to_owned()),
                lots: en_in::number(Decimal::from(basket.order_lots(leg)), 0),
                fewer: leg.lots > order_gate::MIN_LOTS,
                price: en_in::number(decimal(payoff_view::entry_price(feed, leg)), 2),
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
        columns: [
            desk::SIDE,
            desk::INSTRUMENT,
            glossary::STRIKE,
            glossary::EXPIRY,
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
            up: basket.multiplier() < crate::basket::MAX_MULTIPLIER,
            names: None,
        },
        premium: Figure::new(
            desk::NET_PREMIUM,
            format!("{premium_word} {}", en_in::rupees(premium.abs(), 2)),
        ),
        note: super::order_note(basket.note(), note_reset),
        clear: desk::CLEAR_BASKET.to_owned(),
        place: format!("{} ({})", desk::PLACE_BASKET, basket.legs().len()),
        foot: desk::BASKET_DETAIL.to_owned(),
    }))
}

impl ScreenPanel for BasketPanel {
    fn screen(&self, cx: &App) -> Screen {
        let Some(feed) = self.h.market.read(cx).feed.as_ref() else {
            return super::payoff::no_market_data();
        };
        let banner = self
            .h
            .practice
            .read(cx)
            .in_practice()
            .then_some(flinttrade_view::words::practice::BANNER);
        screen(
            &self.h.basket.read(cx).basket,
            feed,
            banner,
            self.note.reset,
        )
    }

    fn act(&mut self, action: Action, window: &mut Window, cx: &mut Context<'_, Self>) {
        match action {
            Action::EditLeg { id, edit } => match edit {
                LegEdit::FlipSide => self.edit(cx, |b| b.flip_side(id)),
                LegEdit::NextKind => self.edit(cx, |b| b.next_kind(id)),
                LegEdit::Strike { by } => {
                    self.edit(cx, |b| b.step_strike(id, i64::from(by.signum())))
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
    use flinttrade_core::ist::IstDateTime;
    use time::{Date, Month, Time};

    fn leg(side: Side, kind: LegKind, strike: u32) -> NewLeg {
        NewLeg {
            side,
            kind,
            strike,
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
        let practice = flinttrade_view::words::practice::BANNER;
        let Screen::Notice(empty) = screen(&Basket::default(), &feed, Some(practice), 0) else {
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
        let Screen::Basket(shown) = screen(&b, &feed, None, 0) else {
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
            en_in::number(decimal(payoff_view::entry_price(&feed, &b.legs()[0])), 2)
        );
        let premium = net_premium(&b, |l| payoff_view::entry_price(&feed, l));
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
        let Screen::Basket(noted) = screen(&b, &feed, None, 0) else {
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
        b.add(leg(Side::Sell, LegKind::Call, 24_000));
        b.add(leg(Side::Buy, LegKind::Call, 24_200));
        b.add(leg(Side::Buy, LegKind::Future, 0));
        let price = |l: &BasketLeg| if l.strike == 24_000 { 120.5 } else { 40.25 };
        // (120.50 - 40.25) x 75 = 6,018.75; the future pays no premium.
        assert_eq!(net_premium(&b, price), "6018.75".parse().expect("d"));
        b.add_multiplier(1);
        assert_eq!(net_premium(&b, price), "12037.5".parse().expect("d"));
        assert_eq!(kind_text(LegKind::Put), "PE");
        assert_eq!(kind_text(LegKind::Future), desk::FUT);
        assert_eq!(side_text(Side::Sell), desk::SELL);
    }
}
