//! The orders widget. In Practice it lists today's Practice orders the
//! engine reports ([`crate::practice_view::orders`]). Outside Practice it
//! lists today's orders at the desk order gate, newest first, as its
//! journal keeps them: the time in IST, the mode, the instrument, the side,
//! the lots and what became of it: the gate's reason for refusing it, or
//! the engine's answer for one sent to the Practice account. It only reads:
//! nothing here places, changes or cancels an order.

use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{
    theme::LinkColour,
    words::{desk, glossary, settings},
};
use gpui_kit::component::{
    ActiveTheme as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::orders_view::{self, OrdersView, Tone};

/// The name the layout knows this panel by.
pub const NAME: &str = "Orders";

/// The orders panel.
pub struct OrdersPanel {
    h: WidgetHandles,
    link: LinkColour,
    view: OrdersView,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl OrdersPanel {
    /// An orders widget restored from `saved`, or a new one on
    /// `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let on_account = cx.observe(&h.account, |this, _, cx| this.refresh(cx));
        let on_look = cx.observe(&h.appearance, |_, _, cx| cx.notify());
        let mut panel = Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            view: OrdersView::default(),
            focus: cx.focus_handle(),
            _subs: vec![
                on_account,
                on_look,
                cx.observe(&h.practice, |_, _, cx| cx.notify()),
            ],
        };
        panel.refresh(cx);
        panel
    }

    fn refresh(&mut self, cx: &mut Context<'_, Self>) {
        let today = crate::top_bar::now().date();
        self.view = orders_view::build(self.h.account.read(cx).journal(), today);
        cx.notify();
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }
}

impl EventEmitter<PanelEvent> for OrdersPanel {}
impl Focusable for OrdersPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for OrdersPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, self.link));
        state
    }
}
impl Panel for OrdersPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_ORDERS, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_ORDERS.into())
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

/// A text cell `width` pixels wide.
fn cell(text: impl Into<SharedString>, width: f32) -> Div {
    div().w(px(width)).flex_none().child(text.into())
}

impl OrdersPanel {
    fn render_journal(&mut self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colours = self.h.appearance.read(cx).chart_colours();
        let numbers = numbers_family(cx);
        let v = &self.view;
        let body = if v.rows.is_empty() {
            super::empty_state(desk::NO_ORDERS, desk::NO_ORDERS_DETAIL, cx).into_any_element()
        } else {
            let header = h_flex()
                .px_2()
                .py_1()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .border_b_1()
                .border_color(theme.border)
                .child(cell(desk::TIME, 76.))
                .child(cell(settings::MODE, 72.))
                .child(div().flex_1().min_w(px(120.)).child(desk::INSTRUMENT))
                .child(cell(desk::SIDE, 44.))
                .child(cell(glossary::LOTS, 40.).text_right())
                .child(cell(desk::STATUS, 180.))
                .child(cell(desk::PLACED_WITH, 56.));
            let rows = v.rows.iter().map(|r| {
                h_flex()
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .text_sm()
                    .child(cell(r.time.clone(), 76.).font_family(numbers.clone()))
                    .child(cell(r.mode, 72.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(120.))
                            .overflow_hidden()
                            .child(r.symbol.clone()),
                    )
                    .child(cell(r.side.clone(), 44.))
                    .child(
                        cell(r.lots.clone(), 40.)
                            .text_right()
                            .font_family(numbers.clone()),
                    )
                    .child(
                        v_flex()
                            .w(px(180.))
                            .flex_none()
                            .child(
                                div()
                                    .text_color(match r.tone {
                                        Tone::Refused => colours.down,
                                        Tone::Filled => colours.up,
                                        Tone::Open => theme.foreground,
                                    })
                                    .child(r.outcome),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(r.reason.clone()),
                            ),
                    )
                    .child(
                        cell(r.source, 56.)
                            .text_xs()
                            .text_color(theme.muted_foreground),
                    )
            });
            div()
                .id("orders-table")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .child(v_flex().min_w(px(620.)).child(header).children(rows))
                .into_any_element()
        };
        v_flex()
            .size_full()
            .child(body)
            .child(super::foot_note(desk::ORDERS_DETAIL, cx))
    }
}

impl Render for OrdersPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let practice = self.h.practice.clone();
        if practice.read(cx).in_practice() {
            return crate::practice_view::orders(practice.read(cx), cx);
        }
        self.render_journal(cx).into_any_element()
    }
}
