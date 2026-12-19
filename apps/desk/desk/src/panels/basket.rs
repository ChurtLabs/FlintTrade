//! The basket widget: the legs the option chain and the strategy builder
//! gathered, each editable (buy or sell; call, put or the future; strike;
//! expiry; lots), with a multiplier, the net premium at market, and Place
//! basket.
//!
//! Place basket turns the legs into orders ([`Basket::orders`]) and hands
//! each to [`order_gate::submit`], in order, stopping at the first the gate
//! refuses. The gate sends no order yet, so it refuses the first leg and
//! nothing is sent. Nothing else here places an order. The net premium
//! needs market prices, and the desk has no broker price feed yet, so the
//! widget shows its empty state until the market has prices.

use flinttrade_core::Decimal;
use flinttrade_core::codes::Side;
use flinttrade_core::options::payoff::LegKind;
use flinttrade_ui::{chart::decimal, widgets::numbers_family};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary, option_kind},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::basket::{Basket, BasketLeg};
use crate::chain_view;
use crate::notices::{self, Event, Tone};
use crate::order_gate;
use crate::payoff_view;
use crate::widgets::WidgetKind;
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

/// The basket panel.
pub struct BasketPanel {
    h: WidgetHandles,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl BasketPanel {
    /// A basket widget on the shared basket.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |_, _, cx| cx.notify());
        let on_basket = cx.observe(&h.basket, |_, _, cx| cx.notify());
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        Self {
            h: h.clone(),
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
                        Tone::Error,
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

    fn row(&self, i: usize, leg: BasketLeg, cx: &mut Context<'_, Self>) -> Div {
        let theme = cx.theme().clone();
        let colours = self.h.appearance.read(cx).chart_colours();
        let numbers = numbers_family(cx);
        let Some(feed) = self.h.market.read(cx).feed.as_ref() else {
            return h_flex();
        };
        let price = payoff_view::entry_price(feed, &leg);
        let tradable = leg.kind == LegKind::Future || leg.expiry == feed.expiry;
        let lots = self.h.basket.read(cx).basket.order_lots(&leg);
        let id = leg.id;
        let small = |name: &'static str, label: String| {
            Button::new((name, i)).xsmall().ghost().label(label)
        };
        h_flex()
            .px_2()
            .py_0p5()
            .gap_1()
            .items_center()
            .text_sm()
            .child(
                Button::new(("basket-side", i))
                    .xsmall()
                    .w(px(44.))
                    .when(leg.side == Side::Buy, |b| b.primary())
                    .when(leg.side == Side::Sell, |b| b.danger())
                    .label(side_text(leg.side))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.edit(cx, |b| b.flip_side(id));
                    })),
            )
            .child(
                Button::new(("basket-kind", i))
                    .xsmall()
                    .outline()
                    .w(px(44.))
                    .label(kind_text(leg.kind))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.edit(cx, |b| b.next_kind(id));
                    })),
            )
            .child(h_flex().w(px(124.)).flex_none().items_center().when(
                leg.kind != LegKind::Future,
                |d| {
                    d.child(
                        small("basket-strike-down", "−".into()).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                this.edit(cx, |b| b.step_strike(id, -1));
                            },
                        )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .font_family(numbers.clone())
                            .child(en_in::number(Decimal::from(leg.strike), 0)),
                    )
                    .child(small("basket-strike-up", "+".into()).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.edit(cx, |b| b.step_strike(id, 1));
                        },
                    )))
                },
            ))
            .child(
                div()
                    .w(px(96.))
                    .flex_none()
                    .when(leg.kind != LegKind::Future, |d| {
                        d.child(
                            Button::new(("basket-expiry", i))
                                .xsmall()
                                .ghost()
                                .label(chain_view::expiry_text(leg.expiry))
                                .when(!tradable, |b| b.tooltip(desk::LATER_EXPIRY_NOTE))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.next_expiry(id, cx);
                                })),
                        )
                    }),
            )
            .child(
                h_flex()
                    .w(px(96.))
                    .flex_none()
                    .items_center()
                    .child(
                        small("basket-lots-down", "−".into())
                            .disabled(leg.lots <= order_gate::MIN_LOTS)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.edit(cx, |b| b.add_lots(id, -1));
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_center()
                            .font_family(numbers.clone())
                            .child(en_in::number(Decimal::from(lots), 0)),
                    )
                    .child(small("basket-lots-up", "+".into()).on_click(cx.listener(
                        move |this, _: &ClickEvent, _, cx| {
                            this.edit(cx, |b| b.add_lots(id, 1));
                        },
                    ))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(72.))
                    .text_right()
                    .font_family(numbers)
                    .when(!tradable, |d| d.text_color(theme.muted_foreground))
                    .when(tradable, |d| {
                        d.text_color(if leg.side == Side::Buy {
                            colours.up
                        } else {
                            colours.down
                        })
                    })
                    .child(en_in::number(decimal(price), 2)),
            )
            .child(
                Button::new(("basket-remove", i))
                    .xsmall()
                    .ghost()
                    .label("×")
                    .tooltip(desk::REMOVE_LEG)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.edit(cx, |b| b.remove(id));
                    })),
            )
    }
}

impl EventEmitter<PanelEvent> for BasketPanel {}
impl Focusable for BasketPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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
impl BasketPanel {
    fn render_market(&mut self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let basket = self.h.basket.read(cx).basket.clone();
        if basket.is_empty() {
            return v_flex()
                .size_full()
                .child(super::empty_state(
                    desk::EMPTY_BASKET,
                    desk::EMPTY_BASKET_DETAIL,
                    cx,
                ))
                .child(super::foot_note(desk::BASKET_DETAIL, cx))
                .into_any_element();
        }
        let Some(premium) = self
            .h
            .market
            .read(cx)
            .feed
            .as_ref()
            .map(|feed| net_premium(&basket, |l| payoff_view::entry_price(feed, l)))
        else {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        };
        let header = h_flex()
            .px_2()
            .py_1()
            .gap_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(44.)).flex_none().child(desk::SIDE))
            .child(div().w(px(44.)).flex_none().child(desk::INSTRUMENT))
            .child(
                div()
                    .w(px(124.))
                    .flex_none()
                    .text_center()
                    .child(glossary::STRIKE),
            )
            .child(div().w(px(96.)).flex_none().child(glossary::EXPIRY))
            .child(
                div()
                    .w(px(96.))
                    .flex_none()
                    .text_center()
                    .child(glossary::LOTS),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(72.))
                    .text_right()
                    .child(desk::AT_MARKET),
            )
            .child(div().w(px(28.)).flex_none());
        let mut rows = v_flex().min_w(px(560.)).child(header);
        for (i, leg) in basket.legs().iter().enumerate() {
            rows = rows.child(self.row(i, *leg, cx));
        }
        let premium_word = if premium.is_sign_negative() {
            desk::DEBIT
        } else {
            desk::CREDIT
        };
        let footer = h_flex()
            .flex_none()
            .flex_wrap()
            .px_2()
            .py_1()
            .gap_3()
            .items_center()
            .border_t_1()
            .border_color(theme.border)
            .child(
                h_flex()
                    .gap_1()
                    .items_center()
                    .text_xs()
                    .child(desk::MULTIPLIER)
                    .child(
                        Button::new("basket-multiplier-down")
                            .xsmall()
                            .ghost()
                            .label("−")
                            .disabled(basket.multiplier() <= 1)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.edit(cx, |b| b.add_multiplier(-1));
                            })),
                    )
                    .child(
                        div()
                            .font_family(numbers_family(cx))
                            .child(format!("×{}", basket.multiplier())),
                    )
                    .child(
                        Button::new("basket-multiplier-up")
                            .xsmall()
                            .ghost()
                            .label("+")
                            .disabled(basket.multiplier() >= crate::basket::MAX_MULTIPLIER)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.edit(cx, |b| b.add_multiplier(1));
                            })),
                    ),
            )
            .child(super::figure(
                desk::NET_PREMIUM,
                format!("{premium_word} {}", en_in::rupees(premium.abs(), 2)),
                None,
                cx,
            ))
            .child(div().flex_1())
            .child(
                Button::new("basket-clear")
                    .small()
                    .ghost()
                    .label(desk::CLEAR_BASKET)
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.edit(cx, Basket::clear);
                    })),
            )
            .child(
                Button::new("basket-place")
                    .small()
                    .primary()
                    .label(format!("{} ({})", desk::PLACE_BASKET, basket.legs().len()))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.place(window, cx);
                    })),
            );
        v_flex()
            .size_full()
            .child(
                div()
                    .id("basket-legs")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .child(rows),
            )
            .child(footer)
            .child(super::foot_note(desk::BASKET_DETAIL, cx))
            .into_any_element()
    }
}

impl Render for BasketPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.h.market.read(cx).feed.is_none() {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        }
        let practice = self.h.practice.read(cx).in_practice();
        if practice {
            return v_flex()
                .size_full()
                .child(crate::practice_view::banner(
                    flinttrade_view::words::practice::NOT_SENT_BANNER,
                    cx,
                ))
                .child(div().flex_1().min_h_0().child(self.render_market(cx)))
                .into_any_element();
        }
        self.render_market(cx).into_any_element()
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
