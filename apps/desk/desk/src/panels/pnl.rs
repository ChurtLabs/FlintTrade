//! The P&L dashboard: the Demo account's day in figures. The day's P&L with
//! its realised and unrealised parts, the day's P&L through the session,
//! the day's P&L by position as bars, the best and worst positions, and the
//! orders that filled and were refused with their turnover.
//!
//! The figures come from [`crate::pnl_view`], on the positions widget's own
//! ([`crate::positions_view`]). Nothing here places an order.

use std::rc::Rc;

use flinttrade_core::Decimal;
use flinttrade_ui::{
    chart::decimal,
    plot::{Bars, Body, Line, Mark, Plot},
};
use flinttrade_view::{en_in, theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex, v_flex,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::pnl_view::{self, PnlDashboard};
use crate::positions_view::{self, pnl_text};
use crate::scan_view::closed_mark;

/// The name the layout knows this panel by.
pub const NAME: &str = "PnlDashboard";

/// How tall each plot is.
const PLOT_HEIGHT: f32 = 130.;

/// The P&L dashboard panel.
pub struct PnlPanel {
    h: WidgetHandles,
    view: PnlDashboard,
    /// The newest closed candle and the journal's length the track was
    /// worked out for.
    track_key: (u64, usize),
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl PnlPanel {
    /// A P&L dashboard on the Demo account.
    pub fn new(h: &WidgetHandles, cx: &mut Context<'_, Self>) -> Self {
        let on_tick = cx.observe(&h.market, |this: &mut Self, _, cx| this.refresh(cx));
        let on_account = cx.observe(&h.account, |this: &mut Self, _, cx| this.refresh(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            view: PnlDashboard::default(),
            track_key: (u64::MAX, usize::MAX),
            focus: cx.focus_handle(),
            _subs: vec![on_tick, on_account, on_look],
        };
        panel.refresh(cx);
        panel
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let feed = &self.h.market.read(cx).feed;
        let account = self.h.account.read(cx);
        let positions = positions_view::build(feed, account.books(), account.journal());
        let key = (closed_mark(feed), account.journal().len());
        let track = if key == self.track_key {
            let mut track = self.view.track.clone();
            if let Some(last) = track.last_mut() {
                *last = f64::try_from(positions.day).unwrap_or(0.0);
            }
            track
        } else {
            self.track_key = key;
            positions_view::session_track(feed, account.journal(), positions.day)
        };
        self.view = pnl_view::build(feed, &positions, account.journal(), track);
        cx.notify();
    }

    fn ink(&self, value: Decimal, cx: &App) -> Hsla {
        let colours = self.h.appearance.read(cx).chart_colours();
        if value.round_dp(2).is_zero() {
            cx.theme().foreground
        } else if value.is_sign_negative() {
            colours.down
        } else {
            colours.up
        }
    }

    fn track(&self, cx: &App) -> AnyElement {
        let look = *self.h.appearance.read(cx);
        let colours = look.chart_colours();
        let mut values: Vec<Option<f64>> = self.view.track.iter().copied().map(Some).collect();
        if values.len() == 1 {
            values.insert(0, Some(0.0));
        }
        Plot::new(
            "pnl-track",
            Body::Lines(vec![Line::new(values, self.ink(self.view.day, cx))]),
            self.view.track.len().max(2),
            Rc::new(|v| positions_view::pnl_axis(decimal(v))),
            colours,
        )
        .levels(vec![Mark {
            at: 0.0,
            colour: colours.dim,
            label: String::new(),
            right: false,
        }])
        .text_scale(look.text_scale())
        .into_any_element()
    }

    fn by_position(&self, cx: &App) -> AnyElement {
        let look = *self.h.appearance.read(cx);
        let colours = look.chart_colours();
        let values = self
            .view
            .positions
            .iter()
            .map(|p| f64::try_from(p.day).ok())
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let labels = self
            .view
            .positions
            .iter()
            .enumerate()
            .map(|(i, p)| (i as f64, p.symbol.clone()))
            .collect();
        Plot::new(
            "pnl-positions",
            Body::Bars(vec![Bars {
                values,
                colour: colours.up,
                below: colours.down,
            }]),
            self.view.positions.len().max(1),
            Rc::new(|v| positions_view::pnl_axis(decimal(v))),
            colours,
        )
        .x_labels(labels)
        .text_scale(look.text_scale())
        .into_any_element()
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
        let theme = cx.theme().clone();
        let v = self.view.clone();
        let money = |label: &'static str, value: Decimal, cx: &App| {
            super::figure(label, pnl_text(value), Some(self.ink(value, cx)), cx)
        };
        let count = |n: usize| en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX));
        let headline = h_flex()
            .flex_none()
            .flex_wrap()
            .px_2()
            .py_1()
            .gap_x_4()
            .gap_y_1()
            .border_b_1()
            .border_color(theme.border)
            .child(money(desk::DAY_PNL, v.day, cx))
            .child(money(desk::REALISED_PNL, v.realised, cx))
            .child(money(desk::UNREALISED_PNL, v.unrealised, cx))
            .child(money(desk::TOTAL_PNL, v.total, cx))
            .child(super::figure(
                desk::DAY_HIGH_PNL,
                v.high().map_or_else(|| desk::NO_VALUE.to_owned(), pnl_text),
                None,
                cx,
            ))
            .child(super::figure(
                desk::DAY_LOW_PNL,
                v.low().map_or_else(|| desk::NO_VALUE.to_owned(), pnl_text),
                None,
                cx,
            ));
        let dash = || desk::NO_VALUE.to_owned();
        let day = h_flex()
            .flex_none()
            .flex_wrap()
            .px_2()
            .py_1()
            .gap_x_4()
            .gap_y_1()
            .child(super::figure(desk::WINNERS, count(v.winners), None, cx))
            .child(super::figure(desk::LOSERS, count(v.losers), None, cx))
            .child(super::figure(
                desk::BEST_POSITION,
                PnlDashboard::position_text(v.best()).unwrap_or_else(dash),
                None,
                cx,
            ))
            .child(super::figure(
                desk::WORST_POSITION,
                PnlDashboard::position_text(v.worst()).unwrap_or_else(dash),
                None,
                cx,
            ))
            .child(super::figure(
                desk::ORDERS_FILLED,
                count(v.filled),
                None,
                cx,
            ))
            .child(super::figure(
                desk::ORDERS_REFUSED,
                count(v.refused),
                None,
                cx,
            ))
            .child(super::figure(
                desk::TURNOVER,
                en_in::rupees(v.turnover.round_dp(2), 2),
                None,
                cx,
            ));
        let heading = |text: &'static str| {
            div()
                .px_2()
                .pt_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text)
        };
        let mut body = v_flex()
            .size_full()
            .child(headline)
            .child(day)
            .child(heading(desk::PNL_THROUGH_SESSION))
            .child(div().h(px(PLOT_HEIGHT)).px_2().child(self.track(cx)));
        if v.positions.is_empty() {
            body = body.child(super::empty_state(
                desk::NO_POSITIONS,
                desk::NO_POSITIONS_DETAIL,
                cx,
            ));
        } else {
            body = body.child(heading(desk::BY_POSITION)).child(
                div()
                    .flex_1()
                    .min_h(px(PLOT_HEIGHT))
                    .px_2()
                    .child(self.by_position(cx)),
            );
        }
        body.child(super::foot_note(desk::PNL_DASHBOARD_DETAIL, cx))
    }
}
