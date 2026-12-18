//! The Assistant widget: a compact chat with a model that runs on this
//! computer in Unsloth Studio.
//!
//! It shows the desk's one conversation (the Studio window's Assistant tab
//! shows the same one), with its own message box: what is sent here appears
//! there, and the other way round. It chats with the model the Assistant
//! tab loaded, with the Assistant's key, which Studio lets only chat and
//! list models.
//!
//! The Assistant has no tools. Its answers are text to read: it never
//! places, changes or cancels an order, and it cannot see the account. It
//! keeps its link colour, as every widget does, but nothing it says is
//! sent anywhere else.
use flinttrade_view::{theme::LinkColour, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::assistant_view::ChatBox;

/// The name the layout knows this panel by.
pub const NAME: &str = "Assistant";

/// The assistant panel.
pub struct AssistantPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// The message box, made on the first draw, when there is a window.
    chat: Option<ChatBox>,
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
            chat: None,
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
        if self.chat.is_none() {
            let (chat, subs) = ChatBox::new(self.h.assistant.clone(), window, cx);
            self.chat = Some(chat);
            self._subs.extend(subs);
        }
        match &self.chat {
            Some(chat) => chat.render("assistant-chat", true, cx),
            None => div().into_any_element(),
        }
    }
}
