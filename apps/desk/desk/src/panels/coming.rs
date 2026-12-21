//! The placeholder for a widget that is not built yet. A template that
//! names one shows this in its place, and the layout keeps it, so the
//! widget appears there once it is built: a layout saved with a
//! placeholder for a widget built since opens the widget itself. Every
//! widget is built now, so the placeholder only stands in for a widget
//! name this desk does not know. Its screen is NSH's
//! ([`crate::screen_host`]), a page ([`page`]) with nothing to press.

use flinttrade_screens::tracking::{Action, Screen, Tone, page::Page};
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState};
use gpui_kit::*;
use serde_json::Value;

use crate::{
    look::Appearance,
    page::Builder,
    screen_host::{self, Mount, ScreenPanel},
    widgets::WidgetKind,
};

/// The widget a placeholder stands for, from its saved state, built or
/// not.
#[must_use]
pub fn named_widget(saved: Option<&Value>) -> Option<WidgetKind> {
    serde_json::from_value(saved?.get("widget")?.clone()).ok()
}

/// The widget a placeholder stands for, from its saved state, while it is
/// not built.
#[must_use]
pub fn saved_widget(saved: Option<&Value>) -> Option<WidgetKind> {
    named_widget(saved).filter(|kind| !kind.built())
}

/// A widget that is not built yet.
pub struct ComingPanel {
    kind: Option<WidgetKind>,
    saved: Value,
    link: LinkColour,
    appearance: Entity<Appearance>,
    mount: Option<Mount>,
    focus: FocusHandle,
}

impl ComingPanel {
    /// The placeholder restored from `saved`.
    pub fn new(
        appearance: Entity<Appearance>,
        saved: Option<&Value>,
        default_link: LinkColour,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        Self {
            kind: saved_widget(saved),
            saved: saved.cloned().unwrap_or(Value::Null),
            link: super::saved_link(saved, default_link),
            appearance,
            mount: None,
            focus: cx.focus_handle(),
        }
    }

    fn name(&self) -> &'static str {
        self.kind.map_or(desk::COMING_IN_PHASE_7, WidgetKind::name)
    }
}

impl EventEmitter<PanelEvent> for ComingPanel {}
impl Focusable for ComingPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
    }
}
impl BasePanel for ComingPanel {
    fn panel_name(&self) -> &'static str {
        crate::widgets::COMING_PANEL
    }
    fn dump(&self, _: &App) -> PanelState {
        // Written back as it was read, so nothing about it is lost.
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(self.saved.clone());
        state
    }
}
impl Panel for ComingPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(self.name(), self.link, &self.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(self.name().into())
    }
}
/// The placeholder's page: the widget's name, that it is not built, and
/// that the layout keeps it.
#[must_use]
pub fn page(name: &str) -> Page {
    let mut b = Builder::widget();
    b.empty("name", name, desk::COMING_DETAIL)
        .small("coming", desk::COMING_IN_PHASE_7, Tone::Warn);
    b.finish()
}

impl ScreenPanel for ComingPanel {
    fn screen(&self, _: &App) -> Screen {
        Screen::Page(Box::new(page(self.name())))
    }

    /// Nothing on it presses.
    fn act(&mut self, _: Action, _: &mut Window, _: &mut Context<'_, Self>) {}
}

impl Render for ComingPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let mut mount = self.mount.take();
        let appearance = self.appearance.clone();
        let name = self.name();
        let shown = screen_host::mounted(self, &mut mount, &appearance, name, window, cx);
        self.mount = mount;
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[::core::prelude::v1::test]
    fn a_placeholder_names_its_widget() {
        // A built widget, an unknown one or none at all: no name.
        assert_eq!(saved_widget(Some(&json!({ "widget": "chart" }))), None);
        assert_eq!(
            saved_widget(Some(&json!({ "widget": "open_interest" }))),
            None
        );
        // A placeholder saved before its widget was built still names it,
        // so the layout can open the widget in its place.
        assert_eq!(
            named_widget(Some(&json!({ "widget": "open_interest", "link": "blue" }))),
            Some(WidgetKind::OpenInterest)
        );
        // The tracking widgets and the utilities are built now, so a layout
        // that kept their placeholders opens them.
        for (code, kind) in [
            ("positions", WidgetKind::Positions),
            ("orders", WidgetKind::Orders),
            ("watchlists", WidgetKind::Watchlists),
            ("news", WidgetKind::News),
            ("heatmap", WidgetKind::Heatmap),
            ("assistant", WidgetKind::Assistant),
            ("pomodoro", WidgetKind::Pomodoro),
            ("calculator", WidgetKind::Calculator),
            ("video", WidgetKind::Video),
        ] {
            let saved = json!({ "widget": code, "link": "green" });
            assert_eq!(named_widget(Some(&saved)), Some(kind));
            assert_eq!(saved_widget(Some(&saved)), None);
        }
        assert_eq!(named_widget(Some(&json!({ "widget": "radar" }))), None);
        assert_eq!(saved_widget(Some(&json!({ "widget": "radar" }))), None);
        assert_eq!(saved_widget(Some(&Value::Null)), None);
        assert_eq!(saved_widget(None), None);
    }

    #[::core::prelude::v1::test]
    fn the_placeholder_names_its_widget_and_says_it_is_not_built() {
        use flinttrade_screens::tracking::page::Part;
        let shown = page(desk::COMING_IN_PHASE_7);
        assert!(matches!(
            &shown.blocks[0].part,
            Part::Empty { detail, .. } if detail == desk::COMING_DETAIL
        ));
        assert!(matches!(
            &shown.blocks[1].part,
            Part::Text {
                tone: Tone::Warn,
                ..
            }
        ));
    }
}
