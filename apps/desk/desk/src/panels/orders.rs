//! The orders widget: today's Demo orders, newest first, as the Demo order
//! gate's journal keeps them: the time in IST, the instrument, the side,
//! the lots, the fill price and whether the gate filled or refused the
//! order, with the gate's reason. It only reads: nothing here places,
//! changes or cancels an order.

use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{
    theme::LinkColour,
    words::{desk, glossary},
};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::orders_view::{self, Filter, OrdersView};

/// The name the layout knows this panel by.
pub const NAME: &str = "Orders";

/// The orders panel.
pub struct OrdersPanel {
    h: WidgetHandles,
    link: LinkColour,
    filter: Filter,
    view: OrdersView,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

/// The filter a widget saved, or All.
fn saved_filter(saved: Option<&Value>) -> Filter {
    saved
        .and_then(|v| v.get("filter"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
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
            filter: saved_filter(saved),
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
        self.view = orders_view::build(self.h.account.read(cx).journal(), today, self.filter);
        cx.notify();
    }

    fn set_filter(&mut self, filter: Filter, cx: &mut Context<'_, Self>) {
        if filter != self.filter {
            self.filter = filter;
            self.refresh(cx);
            self.h.save.update(cx, |_, cx| cx.notify());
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
        let saved = super::with_link(serde_json::json!({ "filter": self.filter }), self.link);
        state.info = PanelInfo::panel(saved);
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
    fn render_demo(&mut self, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let colours = self.h.appearance.read(cx).chart_colours();
        let numbers = numbers_family(cx);
        let v = &self.view;
        let count = |filter: Filter| match filter {
            Filter::All => v.filled + v.refused,
            Filter::Filled => v.filled,
            Filter::Refused => v.refused,
        };
        let filters = h_flex()
            .flex_none()
            .px_2()
            .py_1()
            .gap_1()
            .items_center()
            .border_b_1()
            .border_color(theme.border)
            .children(Filter::ALL.iter().enumerate().map(|(i, &filter)| {
                let chosen = filter == self.filter;
                Button::new(("orders-filter", i))
                    .xsmall()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.ghost())
                    .selected(chosen)
                    .label(format!("{} ({})", filter.name(), count(filter)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_filter(filter, cx);
                    }))
            }));
        let body = if v.rows.is_empty() {
            v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_1()
                .p_4()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(desk::NO_ORDERS),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(desk::NO_ORDERS_DETAIL),
                )
                .into_any_element()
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
                .child(div().flex_1().min_w(px(120.)).child(desk::INSTRUMENT))
                .child(cell(desk::SIDE, 44.))
                .child(cell(glossary::LOTS, 40.).text_right())
                .child(cell(glossary::PRICE, 80.).text_right())
                .child(cell(desk::STATUS, 140.))
                .child(cell(desk::PLACED_WITH, 56.));
            let rows = v.rows.iter().map(|r| {
                let status_ink = if r.filled { colours.up } else { colours.down };
                h_flex()
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .text_sm()
                    .child(cell(r.time.clone(), 76.).font_family(numbers.clone()))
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
                        cell(r.price.clone(), 80.)
                            .text_right()
                            .font_family(numbers.clone()),
                    )
                    .child(
                        v_flex()
                            .w(px(140.))
                            .flex_none()
                            .child(div().text_color(status_ink).child(r.status))
                            .when(!r.filled, |d| {
                                d.child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .child(r.reason),
                                )
                            }),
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
        v_flex().size_full().child(filters).child(body).child(
            div()
                .flex_none()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(desk::ORDERS_DETAIL),
        )
    }
}

impl Render for OrdersPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let practice = self.h.practice.clone();
        if practice.read(cx).in_practice() {
            return crate::practice_view::orders(practice.read(cx), cx);
        }
        self.render_demo(cx).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn the_filter_saves_and_old_state_loads() {
        assert_eq!(saved_filter(None), Filter::All);
        assert_eq!(saved_filter(Some(&json!({ "link": "blue" }))), Filter::All);
        assert_eq!(
            saved_filter(Some(&json!({ "filter": "refused" }))),
            Filter::Refused
        );
        assert_eq!(saved_filter(Some(&json!({ "filter": "odd" }))), Filter::All);
    }
}
