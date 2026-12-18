//! The placeholder for a widget that is not built yet. A template that
//! names one shows this in its place, and the layout keeps it, so the
//! widget appears there once it is built: a layout saved with a
//! placeholder for a widget built since opens the widget itself. Every
//! widget is built now, so the placeholder only stands in for a widget
//! name this desk does not know.

use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _,
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    v_flex,
};
use gpui_kit::*;
use serde_json::Value;

use crate::{look::Appearance, widgets::WidgetKind};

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
            focus: cx.focus_handle(),
        }
    }

    fn name(&self) -> &'static str {
        self.kind.map_or(desk::COMING_IN_PHASE_7, WidgetKind::name)
    }
}

impl EventEmitter<PanelEvent> for ComingPanel {}
impl Focusable for ComingPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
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
impl Render for ComingPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_1()
            .p_4()
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.name()),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.warning)
                    .child(desk::COMING_IN_PHASE_7),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::COMING_DETAIL),
            )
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
}
