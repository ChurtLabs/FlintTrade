//! The calculator widget: a display over a pad of five keys a row, that
//! also takes the keyboard while it has focus. The keys are
//! [`crate::calc_pad`]'s and the arithmetic `flinttrade_core::calculator`'s,
//! exact in `Decimal`; numbers are grouped the en-IN way. It follows no
//! instrument and keeps nothing in the saved layout but its place.

use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex, v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::calc_pad::{Key, Pad, key_for};

/// The name the layout knows this panel by.
pub const NAME: &str = "Calculator";

/// The calculator panel.
pub struct CalculatorPanel {
    h: WidgetHandles,
    pad: Pad,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl CalculatorPanel {
    /// A calculator widget.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        Self {
            h: h.clone(),
            pad: Pad::default(),
            focus: cx.focus_handle(),
            _subs: vec![on_look],
        }
    }

    fn press(&mut self, key: Key, cx: &mut Context<'_, Self>) {
        self.pad.press(key);
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<'_, Self>) {
        let k = &event.keystroke;
        let m = &k.modifiers;
        let held = m.control || m.alt || m.platform || m.function;
        if let Some(key) = key_for(&k.key, k.key_char.as_deref(), held) {
            self.press(key, cx);
            cx.stop_propagation();
        }
    }
}

impl EventEmitter<PanelEvent> for CalculatorPanel {}
impl Focusable for CalculatorPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for CalculatorPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for CalculatorPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_CALCULATOR,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_CALCULATOR.into())
    }
}

impl Render for CalculatorPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let failed = self.pad.failed();
        let focused = self.focus.is_focused(window);
        let display = v_flex()
            .flex_none()
            .items_end()
            .justify_end()
            .gap_0p5()
            .min_h(px(84.))
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(theme.secondary)
            .child(
                div()
                    .id("calc-value")
                    .w_full()
                    .overflow_x_scroll()
                    .text_right()
                    .whitespace_nowrap()
                    .text_2xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_family(numbers.clone())
                    .when(failed, |d| d.text_color(theme.danger))
                    .child(self.pad.display()),
            )
            .child(
                div()
                    .id("calc-note")
                    .w_full()
                    .overflow_x_scroll()
                    .text_right()
                    .whitespace_nowrap()
                    .text_sm()
                    .font_family(numbers.clone())
                    .text_color(theme.muted_foreground)
                    .child(self.pad.note()),
            );
        let rows = Key::PAD.chunks(5).map(|row| {
            h_flex().flex_1().gap_1().children(row.iter().map(|&key| {
                let wide = key == Key::Digit(0);
                let label = key.label();
                let button = Button::new(SharedString::from(format!("calc-{label}")))
                    .w_full()
                    .h_full()
                    .px_0()
                    .label(label)
                    .when(key == Key::Back, |b| b.tooltip(desk::CALC_BACK));
                let button = match key {
                    Key::Equals => button.primary(),
                    Key::Clear => button.danger(),
                    _ => button.outline(),
                };
                div()
                    .flex_1()
                    .when(wide, |d| d.flex_grow(2.))
                    .h_full()
                    .min_w_0()
                    .child(
                        button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            // The keyboard carries on from the widget.
                            window.focus(&this.focus, cx);
                            this.press(key, cx);
                        })),
                    )
            }))
        });
        v_flex()
            .id("calculator")
            .key_context("Calculator")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .gap_1p5()
            .p_2()
            .when(focused, |d| d.border_1().border_color(theme.ring))
            .child(display)
            .child(v_flex().flex_1().min_h(px(150.)).gap_1().children(rows))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::CALC_DETAIL),
            )
    }
}
