//! The payoff widget: the basket's profit or loss at the first expiry among
//! its legs and on a chosen day before it, with the breakevens, the most it
//! can make and lose, the probability of profit and the net Greeks.
//!
//! The figures come from [`crate::payoff_view`], on the core's maths. The
//! widget follows the basket the options tools share and places nothing.
//! The strategy builder draws its preview with the same parts.

use std::rc::Rc;

use flinttrade_ui::{
    chart::decimal,
    plot::{Body, Line, Mark, Plot},
    widgets::numbers_family,
};
use flinttrade_view::{
    en_in,
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::WidgetHandles;
use crate::chain_view::Greek;
use crate::look::Appearance;
use crate::payoff_view::{self, MAX_IV_CHANGE, PayoffView};
use crate::pnl_words;

/// The name the layout knows this panel by.
pub const NAME: &str = "Payoff";

/// What the widget saves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Every leg's IV moved by this many points.
    pub iv_change: i32,
    /// The target day, by its place among the days before the first
    /// expiry (0 is now).
    pub target: usize,
}

impl Settings {
    /// The settings a widget saved, or the defaults, brought into range.
    #[must_use]
    pub fn saved(saved: Option<&Value>) -> Self {
        let mut s: Self = saved
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        s.iv_change = s.iv_change.clamp(-MAX_IV_CHANGE, MAX_IV_CHANGE);
        s
    }
}

/// The payoff plot: the curve at expiry, the curve on the target day
/// dashed, zero, the forward and the breakevens.
pub fn plot(
    id: &'static str,
    view: &PayoffView,
    appearance: &Entity<Appearance>,
    cx: &App,
) -> AnyElement {
    let look = *appearance.read(cx);
    let colours = look.chart_colours();
    let accent = cx.theme().primary;
    let some = |values: &[f64]| values.iter().map(|v| v.is_finite().then_some(*v)).collect();
    let mut upright = Vec::new();
    if let Some(at) = view.forward_slot() {
        upright.push(Mark {
            at,
            colour: colours.ink,
            label: format!(
                "{} {}",
                glossary::LTP,
                en_in::number(decimal(view.forward), 2)
            ),
            right: false,
        });
    }
    for at in view.breakeven_slots() {
        upright.push(Mark {
            at,
            colour: colours.dim,
            label: String::new(),
            right: false,
        });
    }
    let every = (view.prices.len() / 6).max(1);
    #[allow(clippy::cast_precision_loss)]
    let labels = view
        .prices
        .iter()
        .enumerate()
        .filter(|(i, _)| i % every == 0)
        .map(|(i, p)| (i as f64, en_in::number(decimal(*p), 0)))
        .collect();
    Plot::new(
        id,
        Body::Lines(vec![
            Line::new(some(&view.at_expiry), colours.ink),
            Line::new(some(&view.on_target), accent).dashed(),
        ]),
        view.prices.len().max(2),
        Rc::new(|v| pnl_words::pnl_axis(decimal(v))),
        colours,
    )
    .x_labels(labels)
    .upright(upright)
    .levels(vec![Mark {
        at: 0.0,
        colour: colours.dim,
        label: String::new(),
        right: false,
    }])
    .text_scale(look.text_scale())
    .into_any_element()
}

/// The payoff's figures: max profit and loss, breakevens, the chance of
/// profit, the net premium and the net Greeks per position.
pub fn figures(view: &PayoffView, appearance: &Entity<Appearance>, cx: &App) -> Div {
    let colours = appearance.read(cx).chart_colours();
    let greek = |g: Greek| {
        let unit = match g {
            Greek::Theta => format!(" ({})", desk::PER_DAY),
            Greek::Vega => format!(" ({})", desk::PER_IV_POINT),
            Greek::Delta | Greek::Gamma => String::new(),
        };
        super::figure(&format!("{}{unit}", g.name()), view.greek_text(g), None, cx)
    };
    v_flex()
        .flex_none()
        .px_2()
        .py_1()
        .gap_1()
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_4()
                .gap_y_1()
                .child(super::figure(
                    desk::MAX_PROFIT,
                    view.max_profit_text(),
                    Some(colours.up),
                    cx,
                ))
                .child(super::figure(
                    desk::MAX_LOSS,
                    view.max_loss_text(),
                    Some(colours.down),
                    cx,
                ))
                .child(super::figure(
                    desk::BREAKEVENS,
                    view.breakevens_text(),
                    None,
                    cx,
                ))
                .child(super::figure(desk::POP, view.pop_text(), None, cx))
                .child(super::figure(
                    desk::NET_PREMIUM,
                    view.net_premium_text(),
                    None,
                    cx,
                )),
        )
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_4()
                .gap_y_1()
                .items_end()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(format!("{}, {}", desk::NET_GREEKS, desk::PER_POSITION)),
                )
                .children(Greek::ALL.map(greek)),
        )
}

/// The two curves' key: at expiry, and on the target day.
pub fn key(view: &PayoffView, target: &str, appearance: &Entity<Appearance>, cx: &App) -> Div {
    let colours = appearance.read(cx).chart_colours();
    h_flex()
        .gap_3()
        .text_xs()
        .child(div().text_color(colours.ink).child(format!(
            "{} ({})",
            desk::AT_EXPIRY,
            en_in::date(view.reference.date())
        )))
        .child(
            div()
                .text_color(cx.theme().primary)
                .child(format!("{} ({target})", desk::TARGET_DAY)),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(desk::FUTURE_AT_EXPIRY),
        )
}

/// The payoff panel.
pub struct PayoffPanel {
    h: WidgetHandles,
    settings: Settings,
    view: Option<PayoffView>,
    /// The target days on offer, now first.
    days: Vec<flinttrade_core::ist::IstDateTime>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PayoffPanel {
    /// A payoff widget on the shared basket, restored from `saved`.
    pub fn new(h: &WidgetHandles, saved: Option<&Value>, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| this.rebuild(cx));
        let on_basket = cx.observe(&h.basket, |this: &mut Self, _, cx| this.rebuild(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            settings: Settings::saved(saved),
            view: None,
            days: Vec::new(),
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_basket, on_look],
        };
        panel.rebuild(cx);
        panel
    }

    fn rebuild(&mut self, cx: &mut Context<'_, Self>) {
        let Some(feed) = self.h.market.read(cx).feed.as_ref() else {
            self.days.clear();
            self.view = None;
            cx.notify();
            return;
        };
        let basket = &self.h.basket.read(cx).basket;
        self.days = payoff_view::reference_expiry(feed, basket.legs())
            .map_or_else(Vec::new, |r| payoff_view::target_days(feed, r));
        let target = self
            .days
            .get(self.settings.target.min(self.days.len().saturating_sub(1)))
            .copied()
            .unwrap_or_else(|| feed.now());
        self.view = payoff_view::build(feed, basket, self.settings.iv_change, target);
        cx.notify();
    }

    fn change(&mut self, settings: Settings, cx: &mut Context<'_, Self>) {
        if settings != self.settings {
            self.settings = settings;
            self.rebuild(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
        }
    }
}

impl EventEmitter<PanelEvent> for PayoffPanel {}
impl Focusable for PayoffPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for PayoffPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(json!(self.settings), LinkColour::Unlinked));
        state
    }
}
impl Panel for PayoffPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_PAYOFF,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_PAYOFF.into())
    }
}
impl Render for PayoffPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.h.market.read(cx).feed.is_none() {
            return super::empty_state(desk::NO_MARKET_DATA, desk::NO_MARKET_DATA_DETAIL, cx)
                .into_any_element();
        }
        let Some(view) = self.view.clone() else {
            return v_flex()
                .size_full()
                .child(super::empty_state(
                    desk::EMPTY_PAYOFF,
                    desk::EMPTY_PAYOFF_DETAIL,
                    cx,
                ))
                .child(super::foot_note(desk::PAYOFF_DETAIL, cx))
                .into_any_element();
        };
        let s = self.settings;
        let last = self.days.len().saturating_sub(1);
        let target = s.target.min(last);
        let target_text = {
            let feed = self.h.market.read(cx).feed.as_ref();
            match (self.days.get(target), feed) {
                (Some(d), Some(feed)) => payoff_view::target_text(feed, *d),
                _ => desk::NOW.to_owned(),
            }
        };
        let stepper = |id: &'static str, label: &'static str, off: bool| {
            Button::new(id).xsmall().ghost().label(label).disabled(off)
        };
        let numbers = numbers_family(cx);
        let controls =
            h_flex()
                .flex_none()
                .flex_wrap()
                .px_2()
                .py_1()
                .gap_x_4()
                .gap_y_1()
                .items_center()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .text_xs()
                        .child(desk::TARGET_DAY)
                        .child(
                            stepper("payoff-day-back", "−", target == 0).on_click(cx.listener(
                                move |this, _: &ClickEvent, _, cx| {
                                    let target = target.saturating_sub(1);
                                    this.change(Settings { target, ..s }, cx);
                                },
                            )),
                        )
                        .child(
                            div()
                                .font_family(numbers.clone())
                                .child(target_text.clone()),
                        )
                        .child(stepper("payoff-day-on", "+", target >= last).on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                let target = (target + 1).min(last);
                                this.change(Settings { target, ..s }, cx);
                            }),
                        )),
                )
                .child(
                    h_flex()
                        .gap_1()
                        .items_center()
                        .text_xs()
                        .child(desk::IV_CHANGE)
                        .child(
                            stepper("payoff-iv-down", "−", s.iv_change <= -MAX_IV_CHANGE).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let iv_change = s.iv_change - 1;
                                    this.change(Settings { iv_change, ..s }, cx);
                                }),
                            ),
                        )
                        .child(
                            div()
                                .font_family(numbers)
                                .child(payoff_view::iv_change_text(s.iv_change)),
                        )
                        .child(
                            stepper("payoff-iv-up", "+", s.iv_change >= MAX_IV_CHANGE).on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let iv_change = s.iv_change + 1;
                                    this.change(Settings { iv_change, ..s }, cx);
                                }),
                            ),
                        ),
                );
        v_flex()
            .size_full()
            .child(controls)
            .child(figures(&view, &self.h.appearance, cx))
            .child(
                div()
                    .px_2()
                    .child(key(&view, &target_text, &self.h.appearance, cx)),
            )
            .child(div().flex_1().min_h(px(120.)).px_2().child(plot(
                "payoff-plot",
                &view,
                &self.h.appearance,
                cx,
            )))
            .when(view.nearest_iv, |d| {
                d.child(super::foot_note(desk::NEAREST_IV_NOTE, cx))
            })
            .child(super::foot_note(desk::PAYOFF_DETAIL, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn settings_come_back_as_saved_and_in_range() {
        assert_eq!(Settings::saved(None), Settings::default());
        assert_eq!(
            Settings::saved(Some(
                &json!({ "iv_change": 3, "target": 2, "link": "none" })
            )),
            Settings {
                iv_change: 3,
                target: 2
            }
        );
        assert_eq!(
            Settings::saved(Some(&json!({ "iv_change": -90 }))).iv_change,
            -MAX_IV_CHANGE
        );
    }
}
