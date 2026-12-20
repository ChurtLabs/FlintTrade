//! The positions widget. In Practice it lists the open Practice positions
//! the engine reports ([`crate::practice_view::positions`]); with no mode
//! in effect it says where positions come from. It places no order; the
//! desk's orders go through the order gate.

use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;

/// The name the layout knows this panel by.
pub const NAME: &str = "Positions";

/// The positions panel.
pub struct PositionsPanel {
    h: WidgetHandles,
    link: LinkColour,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PositionsPanel {
    /// A positions widget restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        }
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

impl EventEmitter<PanelEvent> for PositionsPanel {}
impl Focusable for PositionsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for PositionsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, self.link));
        state
    }
}
impl Panel for PositionsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_POSITIONS, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_POSITIONS.into())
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

impl Render for PositionsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let practice = self.h.practice.clone();
        if practice.read(cx).in_practice() {
            return crate::practice_view::positions(practice.read(cx), cx);
        }
        super::empty_state(desk::NO_MODE, desk::NO_POSITIONS_DETAIL, cx).into_any_element()
    }
}
