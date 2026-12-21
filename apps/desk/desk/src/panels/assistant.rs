//! The Assistant widget: a compact chat with a model that runs on this
//! computer in Unsloth Studio.
//!
//! It shows the desk's one conversation (the Studio window's Assistant tab
//! shows the same one), with its own message box: what is sent here appears
//! there, and the other way round. It chats with the model the Assistant
//! tab loaded, with the Assistant's key, which Studio lets only chat and
//! list models. Studio is reached only at the address and with the key the
//! Studio window connected with; the keys stay in memory there, and this
//! widget never sees them.
//!
//! Its screen is NSH's ([`crate::screen_host`]): the status line, the
//! messages, each answer read as Markdown, and the message box. While an
//! answer streams in, the conversation changes about every 50 ms and each
//! change sends the screen the conversation as it stands; the screen keeps
//! every message's node and changes only the last one's words, and never
//! draws the message box again.
//!
//! The Assistant has no tools. Its answers are text to read: it never
//! places, changes or cancels an order, and it cannot see the account. It
//! keeps its link colour, as every widget does, but nothing it says is
//! sent anywhere else.

use flinttrade_screens::tracking::{
    Action, Screen,
    assistant::{Assistant, Empty, Labels, Message},
};
use flinttrade_view::assistant::{self as model, ChatStatus, Turn, TurnState};
use flinttrade_view::{theme::LinkColour, words::assistant as w, words::desk};
use gpui_kit::component::{
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    menu::PopupMenu,
};
use gpui_kit::*;
use serde_json::Value;

use super::WidgetHandles;
use crate::screen_host::{self, Mount, ScreenPanel, tone};

/// The name the layout knows this panel by.
pub const NAME: &str = "Assistant";

/// The Assistant's screen: the conversation `turns` with `status`, the box
/// emptied `cleared` times.
#[must_use]
pub fn screen(status: &ChatStatus, turns: &[Turn], cleared: u64) -> Assistant {
    let line = model::status_line(status);
    // Send's other conditions: the screen adds that there is text.
    let buttons = model::chat_buttons(status, true, !turns.is_empty());
    let messages = model::message_rows(turns)
        .into_iter()
        .zip(turns)
        .map(|(row, turn)| Message {
            who: row.who.to_owned(),
            mine: row.mine,
            text: row.text,
            note: row.note.map(|note| (note, tone(row.tone))),
            writing: turn.state == TurnState::Writing,
        })
        .collect();
    Assistant {
        status: line.text,
        status_tone: tone(line.tone),
        messages,
        empty: Empty {
            heading: w::EMPTY.to_owned(),
            about: w::ABOUT.to_owned(),
            no_orders: w::NO_ORDERS.to_owned(),
        },
        hint: w::HINT.to_owned(),
        labels: Labels {
            send: w::SEND.to_owned(),
            stop: w::STOP.to_owned(),
            new_chat: w::NEW_CHAT.to_owned(),
        },
        can_send: buttons.send,
        can_stop: buttons.stop,
        can_new_chat: buttons.new_chat,
        cleared,
    }
}

/// The assistant panel.
pub struct AssistantPanel {
    h: WidgetHandles,
    link: LinkColour,
    /// How many messages this widget's box sent: its screen empties the
    /// box when this moves.
    cleared: u64,
    mount: Option<Mount>,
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
            cx.observe(&h.assistant, |_, _, cx| cx.notify()),
            cx.observe(&h.appearance, |_, _, cx| cx.notify()),
        ];
        Self {
            h: h.clone(),
            link: super::saved_link(saved, default_link),
            cleared: 0,
            mount: None,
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

impl ScreenPanel for AssistantPanel {
    fn screen(&self, cx: &App) -> Screen {
        let conversation = self.h.assistant.read(cx);
        Screen::Assistant(Box::new(screen(
            &conversation.status(),
            conversation.turns(),
            self.cleared,
        )))
    }

    fn act(&mut self, action: Action, _: &mut Window, cx: &mut Context<'_, Self>) {
        let conversation = self.h.assistant.clone();
        match action {
            Action::Send { text } => {
                if conversation.update(cx, |c, cx| c.send(&text, cx)) {
                    self.cleared += 1;
                    cx.notify();
                }
            }
            Action::Stop => conversation.update(cx, |c, cx| c.stop(cx)),
            Action::NewChat => conversation.update(cx, |c, cx| c.new_chat(cx)),
            _ => {}
        }
    }
}

impl EventEmitter<PanelEvent> for AssistantPanel {}
impl Focusable for AssistantPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.mount
            .as_ref()
            .map_or_else(|| self.focus.clone(), |m| m.focus_handle(cx))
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
        let mut mount = self.mount.take();
        let appearance = self.h.appearance.clone();
        let shown = screen_host::mounted(
            self,
            &mut mount,
            &appearance,
            desk::WIDGET_ASSISTANT,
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
    use flinttrade_screens::tracking::Tone;
    use flinttrade_view::assistant::{Activity, Problem, Reach, Speaker};

    fn ready() -> ChatStatus {
        ChatStatus {
            reach: Reach::Ready,
            model: Some("qwen3-4b".to_owned()),
            model_loaded: true,
            activity: Activity::Idle,
            problem: None,
        }
    }

    #[::core::prelude::v1::test]
    fn an_empty_chat_says_what_the_assistant_is_and_who_answers() {
        let shown = screen(&ready(), &[], 0);
        assert!(shown.messages.is_empty());
        assert_eq!(shown.status, model::status_line(&ready()).text);
        assert_eq!(shown.status_tone, Tone::Good);
        assert_eq!(shown.empty.heading, w::EMPTY);
        assert_eq!(shown.empty.no_orders, w::NO_ORDERS);
        assert_eq!(shown.hint, w::HINT);
        // Send waits only for text; nothing to stop or clear.
        assert!(shown.can_send && !shown.can_stop && !shown.can_new_chat);
        // Not connected: nothing can be sent, and the line says so.
        let away = screen(&ChatStatus::default(), &[], 0);
        assert!(!away.can_send);
        assert_eq!(away.status, w::NOT_CONNECTED);
        assert_eq!(away.status_tone, Tone::Warn);
    }

    #[::core::prelude::v1::test]
    fn a_streaming_answer_is_marked_and_only_stop_is_live() {
        let writing = ChatStatus {
            activity: Activity::Writing,
            ..ready()
        };
        let mut answer = Turn::writing();
        answer.text.push_str("A **straddle** buys");
        let turns = [Turn::yours("What is a straddle?"), answer];
        let shown = screen(&writing, &turns, 3);
        assert_eq!(shown.cleared, 3);
        assert_eq!(shown.messages.len(), 2);
        let (you, it) = (&shown.messages[0], &shown.messages[1]);
        assert!(you.mine && !you.writing && you.note.is_none());
        assert_eq!(you.who, w::YOU);
        assert!(!it.mine && it.writing);
        assert_eq!(it.who, w::ASSISTANT);
        assert_eq!(it.text, "A **straddle** buys");
        assert_eq!(it.note, Some((w::WRITING.to_owned(), Tone::Plain)));
        assert!(shown.can_stop && !shown.can_send && !shown.can_new_chat);
    }

    #[::core::prelude::v1::test]
    fn a_stopped_or_failed_answer_says_so_in_its_colour() {
        let stopped = Turn {
            speaker: Speaker::Assistant,
            text: "Partly".to_owned(),
            state: TurnState::Stopped,
        };
        let failed = Turn {
            speaker: Speaker::Assistant,
            text: String::new(),
            state: TurnState::Failed(Problem::BrokeOff),
        };
        let shown = screen(&ready(), &[Turn::yours("a"), stopped, failed], 0);
        assert_eq!(
            shown.messages[1].note,
            Some((w::STOPPED.to_owned(), Tone::Warn))
        );
        assert_eq!(
            shown.messages[2].note,
            Some((Problem::BrokeOff.sentence(), Tone::Bad))
        );
        assert!(shown.messages.iter().all(|m| !m.writing));
        assert!(shown.can_new_chat);
    }
}
