//! The assistant widget's shell. The assistant arrives with the Studio, so
//! for now the widget shows its frame: an empty message list that says so,
//! and a message box and send button that are switched off. It never makes
//! up a reply. It keeps its link colour, so it will follow the linked
//! instrument once it can answer.

use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex,
    input::{Input, InputState},
    menu::PopupMenu,
    v_flex,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;

/// The name the layout knows this panel by.
pub const NAME: &str = "Assistant";

/// The assistant panel.
pub struct AssistantPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The message box, made on the first draw, when there is a window.
    input: Option<Entity<InputState>>,
    focus: FocusHandle,
    _subs: Vec<Subscription>,
}

impl AssistantPanel {
    /// An assistant widget restored from `saved`, or a new one on
    /// `default_link`.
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
            input: None,
            focus: cx.focus_handle(),
            _subs: subs,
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

impl EventEmitter<PanelEvent> for AssistantPanel {}
impl Focusable for AssistantPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for AssistantPanel {
    fn panel_name(&self) -> &'static str {
        NAME
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(super::with_link(Value::Null, self.link));
        state
    }
}
impl Panel for AssistantPanel {
    fn title(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        super::title(desk::WIDGET_ASSISTANT, self.link, &self.h.appearance, cx)
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some(desk::WIDGET_ASSISTANT.into())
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

impl Render for AssistantPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let input = self
            .input
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder(desk::ASSISTANT_HINT))
            })
            .clone();
        let messages = v_flex()
            .id("assistant-messages")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .items_center()
            .justify_center()
            .gap_1()
            .p_4()
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(gpui_kit::component::Icon::new(IconName::Bot).large()),
            )
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(desk::ASSISTANT_COMING),
            )
            .child(
                div()
                    .max_w(px(360.))
                    .text_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(desk::ASSISTANT_COMING_DETAIL),
            );
        let compose = h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1p5()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .child(Input::new(&input).small().disabled(true)),
            )
            .child(
                Button::new("assistant-send")
                    .small()
                    .primary()
                    .icon(IconName::ArrowRight)
                    .disabled(true),
            );
        v_flex().size_full().child(messages).child(compose)
    }
}
