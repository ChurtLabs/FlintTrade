//! The news widget. The desk has no news source yet and never makes up a
//! headline, so it shows its frame, its topic tabs and its
//! linked-instrument filter over a plain empty state that says news comes
//! from a news feed in Practice and Live. Nothing here touches a network.
//! Its screen is NSH's ([`crate::screen_host`]).

use flinttrade_screens::tracking::{
    Action, Screen,
    news::{News, Stories, Story},
};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::{
    instrument::Instrument,
    news_view::{self, Filters, NewsView, NoNews, Topic},
    screen_host::{self, Mount, ScreenPanel},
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
    mount: Option<Mount>,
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
            mount: None,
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
                .follow(self.link, Instrument::NIFTY_FUT)
        })
    }
}

impl EventEmitter<PanelEvent> for NewsPanel {}
impl Focusable for NewsPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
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

/// The news screen for `filters`, with `linked` the instrument on the
/// widget's colour.
#[must_use]
pub fn screen(filters: Filters, linked: Option<Instrument>) -> News {
    let body = match news_view::build(&NoNews, filters, linked) {
        NewsView::Empty { title, detail } => Stories::Empty {
            title: title.to_owned(),
            detail: detail.to_owned(),
        },
        NewsView::Stories(rows) => Stories::Stories {
            rows: rows
                .into_iter()
                .map(|r| Story {
                    headline: r.headline,
                    time: r.time,
                    source: r.source,
                    topic: r.topic.to_owned(),
                })
                .collect(),
        },
    };
    News {
        topics: Topic::ALL.iter().map(|t| t.name().to_owned()).collect(),
        topic: Topic::ALL
            .iter()
            .position(|&t| t == filters.topic)
            .unwrap_or_default(),
        linked_label: desk::NEWS_LINKED_ONLY.to_owned(),
        linked_only: filters.linked_only,
        body,
    }
}

impl ScreenPanel for NewsPanel {
    fn screen(&self, cx: &App) -> Screen {
        Screen::News(screen(self.filters, self.linked(cx)))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let filters = self.filters;
        match action {
            Action::Topic { index } => {
                if let Some(&topic) = Topic::ALL.get(index) {
                    self.set_filters(Filters { topic, ..filters }, cx);
                }
            }
            Action::LinkedOnly { on } => self.set_filters(
                Filters {
                    linked_only: on,
                    ..filters
                },
                cx,
            ),
            _ => {}
        }
    }
}

impl Render for NewsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &self.h.appearance,
            desk::WIDGET_NEWS,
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

    #[::core::prelude::v1::test]
    fn the_screen_makes_up_no_headline() {
        let filters = Filters {
            topic: Topic::Stocks,
            linked_only: true,
        };
        let news = screen(filters, None);
        assert_eq!(news.topics.len(), Topic::ALL.len());
        assert_eq!(news.topics[news.topic], Topic::Stocks.name());
        assert!(news.linked_only);
        assert_eq!(
            news.body,
            Stories::Empty {
                title: desk::NO_NEWS.to_owned(),
                detail: desk::NO_NEWS_DETAIL.to_owned(),
            }
        );
    }
}
