//! The strategy builder: ten option strategies in four outlooks, built
//! around the at-the-money strike of a chosen expiry, with their payoff,
//! figures and net Greeks, and Add to basket.
//!
//! The legs come from [`crate::strategy_view`] and are priced with
//! [`crate::payoff_view`] as a basket of their own. Add to basket puts them
//! in the basket the options tools share; nothing here places an order.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    notification::Notification,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::{Value, json};

use super::WidgetHandles;
use super::basket::{kind_text, side_text};
use crate::basket::NewLeg;
use crate::chain_view;
use crate::payoff_view::{self, PayoffView};
use crate::strategy_view::{MAX_GAP, Outlook, StrategySettings};

/// The name the layout knows this panel by.
pub const NAME: &str = "StrategyBuilder";

/// A leg in words: `Sell 2 × 24,000 CE`.
#[must_use]
pub fn leg_text(leg: &NewLeg) -> String {
    format!(
        "{} {} × {} {}",
        side_text(leg.side),
        en_in::number(Decimal::from(leg.lots), 0),
        en_in::number(Decimal::from(leg.strike), 0),
        kind_text(leg.kind)
    )
}

/// The strategy builder panel.
pub struct StrategyPanel {
    h: WidgetHandles,
    settings: StrategySettings,
    expiries: Vec<IstDateTime>,
    legs: Vec<NewLeg>,
    view: Option<PayoffView>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl StrategyPanel {
    /// A strategy builder restored from `saved`.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| this.rebuild(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            settings: StrategySettings::saved(saved),
            expiries: Vec::new(),
            legs: Vec::new(),
            view: None,
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_look],
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let Some(feed) = self.h.market.read(cx).feed.as_ref() else {
            self.expiries.clear();
            self.legs.clear();
            self.view = None;
            cx.notify();
            return;
        };
        let s = self.settings;
        self.expiries = feed.expiries();
        let expiry = self.expiries[s.expiry.min(self.expiries.len() - 1)];
        let chain = chain_view::build(feed, expiry, chain_view::MIN_EACH_SIDE);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let atm = chain.atm.round().max(0.0) as u32;
        self.legs = s.preset.legs(atm, s.gap, expiry, s.lots);
        let basket = s.preset.basket(atm, s.gap, expiry, s.lots);
        self.view = payoff_view::build(feed, &basket, 0, feed.now());
        cx.notify();
    }

    fn change(&mut self, settings: StrategySettings, cx: &mut Context<'_, Self>) {
        if settings != self.settings {
            self.settings = settings;
            self.rebuild(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
        }
    }

    fn add_to_basket(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let legs = self.legs.clone();
        let added = self.h.basket.update(cx, |b, cx| {
            let mut added = 0;
            b.change(cx, |basket| added = basket.add_all(&legs));
            added
        });
        let notice = if added == legs.len() {
            Notification::info(desk::LEG_ADDED)
        } else {
            Notification::warning(desk::BASKET_FULL)
        };
        window.push_notification(notice, cx);
    }

    fn controls(&self, cx: &mut Context<'_, Self>) -> Div {
        let s = self.settings;
        let tab = |id: (&'static str, usize), chosen: bool, label: String| {
            Button::new(id)
                .xsmall()
                .when(chosen, |b| b.primary())
                .when(!chosen, |b| b.ghost())
                .selected(chosen)
                .label(label)
        };
        let outlooks = h_flex().gap_1().children(Outlook::ALL.iter().map(|&o| {
            tab(
                ("strategy-outlook", o as usize),
                o == s.outlook,
                o.name().to_owned(),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                let mut next = s;
                next.show(o);
                this.change(next, cx);
            }))
        }));
        let presets = h_flex()
            .flex_wrap()
            .gap_1()
            .children(s.outlook.presets().iter().map(|&p| {
                tab(
                    ("strategy-preset", p as usize),
                    p == s.preset,
                    p.name().to_owned(),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change(StrategySettings { preset: p, ..s }, cx);
                }))
            }));
        let expiries = h_flex()
            .gap_1()
            .children(self.expiries.iter().enumerate().map(|(i, e)| {
                tab(
                    ("strategy-expiry", i),
                    i == s.expiry,
                    chain_view::expiry_text(*e),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.change(StrategySettings { expiry: i, ..s }, cx);
                }))
            }));
        let numbers = numbers_family(cx);
        let stepper = |label: &'static str,
                       id: &'static str,
                       value: u32,
                       low: u32,
                       high: u32,
                       set: fn(StrategySettings, u32) -> StrategySettings,
                       cx: &mut Context<'_, Self>| {
            h_flex()
                .gap_1()
                .items_center()
                .text_xs()
                .child(label)
                .child(
                    Button::new((id, 0_usize))
                        .xsmall()
                        .ghost()
                        .label("−")
                        .disabled(value <= low)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.change(set(s, value.saturating_sub(1).max(low)), cx);
                        })),
                )
                .child(
                    div()
                        .font_family(numbers.clone())
                        .child(en_in::number(Decimal::from(value), 0)),
                )
                .child(
                    Button::new((id, 1_usize))
                        .xsmall()
                        .ghost()
                        .label("+")
                        .disabled(value >= high)
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.change(set(s, (value + 1).min(high)), cx);
                        })),
                )
        };
        let gap = stepper(
            desk::STRIKE_GAP,
            "strategy-gap",
            s.gap,
            1,
            MAX_GAP,
            |s, gap| StrategySettings { gap, ..s },
            cx,
        );
        let lots = stepper(
            glossary::LOTS,
            "strategy-lots",
            s.lots,
            crate::basket::MIN_LOTS,
            crate::basket::MAX_LOTS,
            |s, lots| StrategySettings { lots, ..s },
            cx,
        );
        v_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_1()
            .border_b_1()
            .border_color(cx.theme().border)
            .child(outlooks)
            .child(presets)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_1()
                    .items_center()
                    .child(expiries)
                    .child(gap)
                    .child(lots),
            )
    }
}

impl EventEmitter<PanelEvent> for StrategyPanel {}
impl Focusable for StrategyPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for StrategyPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), LinkColour::Unlinked));
        state
    }
}
impl Panel for StrategyPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_STRATEGY_BUILDER,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_STRATEGY_BUILDER.into())
    }
}
impl Render for StrategyPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.h.market.read(cx).feed.is_none() {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        }
        let theme = cx.theme().clone();
        let colours = self.h.appearance.read(cx).chart_colours();
        let legs = h_flex()
            .flex_none()
            .flex_wrap()
            .px_2()
            .py_1()
            .gap_x_3()
            .gap_y_1()
            .items_center()
            .text_sm()
            .font_family(numbers_family(cx))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::LEGS),
            )
            .children(self.legs.iter().map(|l| {
                div()
                    .text_color(match l.side {
                        flinttrade_core::codes::Side::Buy => colours.up,
                        flinttrade_core::codes::Side::Sell => colours.down,
                    })
                    .child(leg_text(l))
            }))
            .child(div().flex_1())
            .child(
                Button::new("strategy-add")
                    .small()
                    .primary()
                    .label(desk::ADD_TO_BASKET)
                    .disabled(self.legs.is_empty())
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.add_to_basket(window, cx);
                    })),
            );
        let mut body = v_flex().size_full().child(self.controls(cx)).child(legs);
        if let Some(view) = self.view.clone() {
            let now = desk::NOW;
            body = body
                .child(super::payoff::figures(&view, &self.h.appearance, cx))
                .child(
                    div()
                        .px_2()
                        .child(super::payoff::key(&view, now, &self.h.appearance, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h(px(120.))
                        .px_2()
                        .child(super::payoff::plot(
                            "strategy-plot",
                            &view,
                            &self.h.appearance,
                            cx,
                        )),
                );
        }
        body.child(super::foot_note(desk::STRATEGY_DETAIL, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::codes::Side;
    use flinttrade_core::options::payoff::LegKind;
    use time::{Date, Month, Time};

    #[::core::prelude::v1::test]
    fn legs_read_in_words() {
        let leg = NewLeg {
            side: Side::Sell,
            kind: LegKind::Call,
            strike: 24_000,
            expiry: IstDateTime::new(
                Date::from_calendar_date(2026, Month::December, 15).expect("date"),
                Time::from_hms(15, 30, 0).expect("time"),
            ),
            lots: 2,
        };
        assert_eq!(leg_text(&leg), "Sell 2 × 24,000 CE");
    }
}
