//! The news widget. Demo has no news source and the desk never makes up a
//! headline, so in Demo it shows its frame, its topic tabs and its
//! linked-instrument filter over a plain empty state that says news comes
//! from a news feed in Practice and Live. Nothing here touches a network.

use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    instrument::Instrument,
    news_view::{self, DemoNews, Filters, NewsView, Topic},
};

/// The name the layout knows this panel by.
pub const NAME: &str = "News";

/// The filters a widget saved, or the defaults.
fn saved_filters(saved: Option<&Value>) -> Filters {
    saved
        .and_then(|v| v.get("filters"))
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// The news panel.
pub struct NewsPanel {
    h: WidgetHandles,
    link: LinkColour,
    filters: Filters,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl NewsPanel {
    /// A news widget restored from `saved`, or a new one on `default_link`.
    pub fn new(
        h: &WidgetHandles,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        let subs = vec![
            cx.observe(&h.links, |_, _, cx| cx.notify()),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
        ];
        Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            filters: saved_filters(saved),
            focus: cx.focus_handle(),
            _subs: subs,
        }
    }

    fn set_filters(&mut self, filters: Filters, cx: &mut Context<'_, Self>) {
        if filters != self.filters {
            self.filters = filters;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    fn set_link(&mut self, link: LinkColour, cx: &mut Context<'_, Self>) {
        if link != self.link {
            self.link = link;
            self.h.save.update(cx, |_, cx| cx.notify());
            cx.notify();
        }
    }

    /// The instrument on the widget's colour, when it is linked.
    fn linked(&self, cx: &App) -> Option<Instrument> {
        (self.link != LinkColour::Unlinked).then(|| {
            self.h
                .links
                .read(cx)
                .links
                .follow(self.link, Instrument::Future)
        })
    }
}

impl EventEmitter<PanelEvent> for NewsPanel {}
impl Focusable for NewsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for NewsPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        let saved = super::with_link(serde_json::json!({ "filters": self.filters }), self.link);
        state.info = PanelInfo::panel(saved);
        state
    }
}
impl Panel for NewsPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_NEWS, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_NEWS.into())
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

impl Render for NewsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let numbers = numbers_family(cx);
        let filters = self.filters;
        let tabs = h_flex()
            .id("news-topics")
            .flex_none()
            .px_2()
            .py_1()
            .gap_1()
            .items_center()
            .overflow_x_scroll()
            .border_b_1()
            .border_color(theme.border)
            .children(Topic::ALL.iter().enumerate().map(|(i, &topic)| {
                let chosen = topic == filters.topic;
                Button::new(("news-topic", i))
                    .xsmall()
                    .when(chosen, |b| b.primary())
                    .when(!chosen, |b| b.ghost())
                    .selected(chosen)
                    .label(topic.name())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.set_filters(Filters { topic, ..filters }, cx);
                    }))
            }))
            .child(div().flex_1())
            .child(
                Checkbox::new("news-linked")
                    .small()
                    .label(desk::NEWS_LINKED_ONLY)
                    .checked(filters.linked_only)
                    .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                        this.set_filters(
                            Filters {
                                linked_only: *checked,
                                ..filters
                            },
                            cx,
                        );
                    })),
            );
        let body = match news_view::build(&DemoNews, filters, self.linked(cx)) {
            NewsView::Empty { title, detail } => v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .gap_1()
                .p_4()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(
                    div()
                        .max_w(px(360.))
                        .text_center()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(detail),
                )
                .into_any_element(),
            NewsView::Stories(rows) => v_flex()
                .id("news-stories")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows.into_iter().map(|r| {
                    v_flex()
                        .px_2()
                        .py_1()
                        .border_b_1()
                        .border_color(theme.border)
                        .child(div().text_sm().child(r.headline))
                        .child(
                            h_flex()
                                .gap_2()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(div().font_family(numbers.clone()).child(r.time))
                                .child(r.source)
                                .child(r.topic),
                        )
                }))
                .into_any_element(),
        };
        v_flex().size_full().child(tabs).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn the_filters_save_and_old_state_loads() {
        assert_eq!(saved_filters(None), Filters::default());
        assert_eq!(
            saved_filters(Some(&json!({ "link": "blue" }))),
            Filters::default()
        );
        assert_eq!(
            saved_filters(Some(&json!({ "filters": { "topic": "stocks" } }))),
            Filters {
                topic: Topic::Stocks,
                linked_only: false,
            }
        );
        assert_eq!(
            saved_filters(Some(&json!({ "filters": { "topic": "weather" } }))),
            Filters::default()
        );
    }
}
