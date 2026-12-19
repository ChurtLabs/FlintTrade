//! The P&L dashboard: the day's P&L through the session, by position, and
//! the orders behind it, marked at market prices. The desk has no broker
//! price feed yet, so it shows its empty state and says where the Practice
//! account's figures are. Nothing here places an order.

use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;

/// The name the layout knows this panel by.
pub const NAME: &str = "PnlDashboard";

/// The P&L dashboard panel.
pub struct PnlPanel {
    h: WidgetHandles,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PnlPanel {
    /// A P&L dashboard.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        Self {
            h: h.clone(),
            focus: cx.focus_handle(),
            _subs: vec![cx.observe(&h.appearance, |_, _, cx| cx.notify())],
        }
    }
}

impl EventEmitter<PanelEvent> for PnlPanel {}
impl Focusable for PnlPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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
impl Render for PnlPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::empty_state(desk::NO_MARKET_DATA, desk::PNL_DASHBOARD_DETAIL, cx)
    }
}
