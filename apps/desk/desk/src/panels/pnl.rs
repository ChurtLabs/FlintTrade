//! The P&L dashboard: the Practice account's P&L today, open and booked, by
//! position, those closed today too, as the engine marks them. Outside
//! Practice it shows its empty state and says why, never a made-up figure.
//! Nothing here places an order. Its screen is NSH's
//! ([`crate::screen_host`]).

use flinttrade_screens::tracking::{Action, Art, Screen};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::screen_host::{self, Mount, ScreenPanel};

/// The name the layout knows this panel by.
pub const NAME: &str = "PnlDashboard";

/// The P&L dashboard panel.
pub struct PnlPanel {
    h: WidgetHandles,
    mount: Option<Mount>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PnlPanel {
    /// A P&L dashboard.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        Self {
            h: h.clone(),
            mount: None,
            focus: cx.focus_handle(),
            _subs: vec![
                cx.observe(&h.appearance, |_, _, cx| cx.notify()),
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        }
    }
}

impl EventEmitter<PanelEvent> for PnlPanel {}
impl Focusable for PnlPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for PnlPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, LinkColour::Unlinked));
        state
    }
}
impl Panel for PnlPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(
            desk::WIDGET_PNL_DASHBOARD,
            LinkColour::Unlinked,
            &self.h.appearance,
            cx,
        )
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_PNL_DASHBOARD.into())
    }
}
impl ScreenPanel for PnlPanel {
    fn screen(&self, cx: &App) -> Screen {
        let practice = self.h.practice.read(cx);
        Screen::Board(if practice.in_practice() {
            super::positions::day_board(practice)
        } else {
            screen_host::empty_board(Art::Box, desk::NO_MODE, desk::PNL_DASHBOARD_DETAIL)
        })
    }

    fn act(&mut self, _: Action, _: &mut Window, _: &mut Context<'_, Self>) {}
}

impl Render for PnlPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_PNL_DASHBOARD,
            window,
            cx,
        );
        self.mount = mount;
        shown
    }
}
