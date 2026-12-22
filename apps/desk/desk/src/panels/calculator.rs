//! The calculator widget: a display over a pad of five keys a row, that
//! also takes the keyboard while it has focus. The keys are
//! [`crate::calc_pad`]'s and the arithmetic `flinttrade_core::calculator`'s,
//! exact in `Decimal`; numbers are grouped the en-IN way. It follows no
//! instrument and keeps nothing in the saved layout but its place. Its
//! screen is NSH's ([`crate::screen_host`]): a key pressed or typed there
//! comes back here.

use flinttrade_screens::tracking::{
    Action, Screen,
    calculator::{Calculator, KeyLook, PadKey},
};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::calc_pad::{Key, Pad, key_for_web};
use crate::screen_host::{self, Mount, ScreenPanel};

/// The name the layout knows this panel by.
pub const NAME: &str = "Calculator";

/// The calculator panel.
pub struct CalculatorPanel {
    h: WidgetHandles,
    pad: Pad,
    mount: Option<Mount>,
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
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![on_look],
        }
    }

    fn press(&mut self, key: Key, cx: &mut Context<'_, Self>) {
        self.pad.press(key);
        cx.notify();
    }
}

impl EventEmitter<PanelEvent> for CalculatorPanel {}
impl Focusable for CalculatorPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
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

/// The calculator screen for `pad`.
#[must_use]
pub fn screen(pad: &Pad) -> Calculator {
    Calculator {
        display: pad.display(),
        note: pad.note(),
        failed: pad.failed(),
        keys: Key::PAD
            .iter()
            .map(|&key| PadKey {
                label: key.label(),
                look: match key {
                    Key::Equals => KeyLook::Primary,
                    Key::Clear => KeyLook::Danger,
                    _ => KeyLook::Outline,
                },
                wide: key == Key::Digit(0),
                tip: (key == Key::Back).then(|| desk::CALC_BACK.to_owned()),
            })
            .collect(),
        detail: desk::CALC_DETAIL.to_owned(),
    }
}

impl ScreenPanel for CalculatorPanel {
    fn screen(&self, _: &App) -> Screen {
        Screen::Calculator(screen(&self.pad))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let key = match action {
            Action::Key { index } => Key::PAD.get(index).copied(),
            Action::Typed { key, held } => key_for_web(&key, held),
            _ => None,
        };
        if let Some(key) = key {
            self.press(key, cx);
        }
    }
}

impl Render for CalculatorPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_CALCULATOR,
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

    #[::core::prelude::v1::test]
    fn the_screen_shows_the_pad_and_its_sum() {
        let mut pad = Pad::default();
        for key in [
            Key::Digit(1),
            Key::Digit(2),
            Key::Op(flinttrade_core::calculator::Op::Add),
        ] {
            pad.press(key);
        }
        let calc = screen(&pad);
        assert_eq!(calc.display, pad.display());
        assert_eq!(calc.note, pad.note());
        assert_eq!(calc.keys.len(), Key::PAD.len());
        assert!(calc.keys.iter().filter(|k| k.wide).count() == 1);
        assert_eq!(
            calc.keys
                .iter()
                .find(|k| k.tip.is_some())
                .map(|k| k.label.as_str()),
            Some("\u{232B}")
        );
        assert!(!calc.failed);
    }
}
