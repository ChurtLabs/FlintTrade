//! The safety widget, FlintTrade's own: the Demo account's kill switch,
//! Exit all, the MTM breaker against the day's loss limit, the limits the
//! Demo order gate enforces, and the decision model's state and the last
//! reconciliation, which Demo makes up.
//!
//! The kill switch and the breaker live in the Demo order gate (see
//! [`order_gate::Halt`]): while either is on the gate refuses new trades
//! and still lets positions be closed. Exit all is a Demo order like any
//! other and goes through [`order_gate::submit`]. Every safety notice stays
//! on screen until it is closed. In Practice the breaker watches the
//! Practice account's MTM, and a Practice card shows the account's figures
//! and the engine's own kill switch ([`crate::practice_view`]). Live stays
//! locked.

use flinttrade_core::Decimal;
use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    switch::Switch,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    order_gate, positions_view,
    safety_view::{self, SafetyView},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "Safety";

/// The safety panel.
pub struct SafetyPanel {
    h: WidgetHandles,
    view: SafetyView,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl SafetyPanel {
    /// A safety widget.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let subs = vec![
            cx.observe(&h.market, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.account, |this, _, cx| this.refresh(cx)),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
            cx.observe(&h.practice, |this, _, cx| this.refresh(cx)),
        ];
        let view = Self::read(h, cx);
        Self {
            h: h.clone(),
            view,
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn read(h: &WidgetHandles, cx: &App) -> SafetyView {
        let account = h.account.read(cx);
        // In Practice the breaker watches the Practice account's MTM;
        // before it is read there is no loss to show.
        let mtm = order_gate::watched_mtm(account, h.market.read(cx), h.practice.read(cx))
            .unwrap_or_default();
        safety_view::build(account, mtm, crate::top_bar::now())
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let view = Self::read(&self.h, cx);
        if view != self.view {
            self.view = view;
            cx.notify();
        }
    }

    fn set_kill_switch(&mut self, on: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        order_gate::kill_switch(on, window, cx);
        // Turning it off clears a tripped breaker, which trips again at once
        // if the loss is still past the limit.
        if !on {
            order_gate::watch_breaker(Some(window), cx);
        }
        self.refresh(cx);
    }

    /// Exits every open position through the Demo order gate.
    fn exit_all(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        order_gate::submit(positions_view::exit_all(), window, cx);
        self.refresh(cx);
    }

    fn mtm_ink(&self, value: Decimal, cx: &App) -> Hsla {
        let colours = self.h.appearance.read(cx).chart_colours();
        if value.round_dp(2).is_zero() {
            cx.theme().foreground
        } else if value.is_sign_negative() {
            colours.down
        } else {
            colours.up
        }
    }
}

/// A titled card, with `badge` at the title's right end.
fn card(title: &'static str, badge: Option<AnyElement>, cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .gap_1()
        .p_2()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_2()
                .items_center()
                .child(
                    div()
                        .flex_grow(1.)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child(title.to_uppercase()),
                )
                .children(badge),
        )
}

/// A label on the left and its value on the right; in a narrow widget the
/// value goes under its label.
fn row(label: &'static str, value: impl IntoElement) -> Div {
    h_flex()
        .flex_wrap()
        .gap_x_2()
        .items_center()
        .text_sm()
        .child(div().flex_grow(1.).child(label))
        .child(value)
}

impl EventEmitter<PanelEvent> for SafetyPanel {}
impl Focusable for SafetyPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for SafetyPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for SafetyPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_SAFETY,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_SAFETY.into())
    }
}

impl SafetyPanel {
    fn render_demo(&mut self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let v = self.view.clone();
        let colours = self.h.appearance.read(cx).chart_colours();
        let on = v.kill_switch();
        let figure = |text: String| div().font_family(numbers.clone()).text_right().child(text);

        let kill = card(desk::KILL_SWITCH, None, cx)
            .when(on, |c| c.border_color(theme.danger))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .items_center()
                    .child(
                        Switch::new("kill-switch")
                            .label(if on { desk::TURN_OFF } else { desk::TURN_ON })
                            .checked(on)
                            .on_click(cx.listener(|this, on: &bool, window, cx| {
                                this.set_kill_switch(*on, window, cx);
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("safety-exit-all")
                            .small()
                            .danger()
                            .icon(IconName::Ban)
                            .label(desk::EXIT_ALL)
                            .disabled(!v.open)
                            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.exit_all(window, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::KILL_SWITCH_DETAIL),
            );

        let tripped = v.tripped();
        let used = f32::try_from(v.used).unwrap_or(0.) / 100.;
        let bar_ink = if tripped { theme.danger } else { colours.down };
        let state = div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if tripped { theme.danger } else { colours.up })
            .child(v.breaker_word())
            .into_any_element();
        let breaker = card(desk::MTM_BREAKER, Some(state), cx)
            .when(tripped, |c| c.border_color(theme.danger))
            .child(row(
                desk::DAY_MTM,
                figure(en_in::signed(v.mtm, 2)).text_color(self.mtm_ink(v.mtm, cx)),
            ))
            .child(row(desk::DAY_LOSS_LIMIT, figure(en_in::rupees(v.limit, 0))))
            .child(row(desk::LIMIT_USED, figure(v.used_text())))
            .child(
                div()
                    .h(px(6.))
                    .w_full()
                    .rounded_full()
                    .bg(theme.secondary)
                    .child(
                        div()
                            .h_full()
                            .rounded_full()
                            .bg(bar_ink)
                            .w(relative(used.clamp(0., 1.))),
                    ),
            );

        let limits = card(desk::RISK_LIMITS, None, cx)
            .child(row(desk::LOTS_PER_ORDER, figure(SafetyView::lots_text())))
            .child(row(
                desk::OTHER_MODES,
                div().text_color(theme.muted_foreground).child(desk::LOCKED),
            ));

        let status = card(desk::SAFETY_CHECKS, None, cx)
            .child(row(
                desk::DECISION_MODEL,
                div().text_color(colours.up).child(desk::MODEL_READY),
            ))
            .child(row(
                desk::LAST_RECONCILIATION,
                figure(en_in::time_hm(v.reconciled_at)),
            ))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::RECONCILED),
            );

        v_flex()
            .id("safety")
            .size_full()
            .overflow_y_scroll()
            .gap_2()
            .p_2()
            .child(kill)
            .child(breaker)
            .child(limits)
            .child(status)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::SAFETY_DETAIL),
            )
    }
}

impl Render for SafetyPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let practice = self.h.practice.clone();
        if practice.read(cx).in_practice() {
            return v_flex()
                .size_full()
                .child(
                    div()
                        .flex_none()
                        .p_2()
                        .child(crate::practice_view::safety_card(practice.read(cx), cx)),
                )
                .child(div().flex_1().min_h_0().child(self.render_demo(cx)))
                .into_any_element();
        }
        self.render_demo(cx).into_any_element()
    }
}
