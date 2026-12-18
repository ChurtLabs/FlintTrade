//! The Assistant's chat, drawn: the status line, the messages and the
//! message box with Send, Stop and New chat.
//!
//! The Studio window's Assistant tab and the Assistant widget both draw the
//! one [`Conversation`] with these, each with its own message box and its
//! own scroll position. Every word comes from
//! [`flinttrade_view::words::assistant`] and the rows from
//! [`flinttrade_view::assistant`]. Nothing here places an order: the only
//! things a button can do are send text, stop an answer and clear the chat.

use flinttrade_view::assistant::{self as model, ChatButtons, MessageRow, StatusLine};
use flinttrade_view::system::Tone;
use flinttrade_view::words::assistant as w;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::{prelude::FluentBuilder as _, *};

use crate::studio::chat::Conversation;

/// One view's hold on the conversation: its message box and its scroll.
pub struct ChatBox {
    /// The conversation it shows.
    pub conversation: Entity<Conversation>,
    /// Its own message box.
    pub input: Entity<InputState>,
    /// Its own scroll position, kept at the newest message.
    pub scroll: ScrollHandle,
}

impl ChatBox {
    /// A message box on `conversation`, for the view `V` that owns it:
    /// Enter sends, typing redraws the buttons, and the messages follow the
    /// newest.
    pub fn new<V: 'static>(
        conversation: Entity<Conversation>,
        window: &mut Window,
        cx: &mut Context<'_, V>,
    ) -> (Self, Vec<Subscription>) {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(w::HINT));
        let scroll = ScrollHandle::new();
        let subs = vec![
            cx.subscribe_in(&input, window, {
                let conversation = conversation.clone();
                move |_: &mut V, input, ev: &InputEvent, window, cx| match ev {
                    InputEvent::PressEnter { .. } => send(&conversation, input, window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            }),
            cx.observe(&conversation, {
                let scroll = scroll.clone();
                move |_: &mut V, _, cx| {
                    scroll.scroll_to_bottom();
                    cx.notify();
                }
            }),
        ];
        (
            Self {
                conversation,
                input,
                scroll,
            },
            subs,
        )
    }

    /// The status line, the messages and the message box. `compact` is the
    /// widget's smaller drawing.
    pub fn render(&self, id: &'static str, compact: bool, cx: &App) -> AnyElement {
        let conversation = self.conversation.read(cx);
        let status = conversation.status();
        let rows = model::message_rows(conversation.turns());
        let has_text = !self.input.read(cx).value().trim().is_empty();
        let buttons = model::chat_buttons(&status, has_text, !rows.is_empty());
        let line = model::status_line(&status);
        v_flex()
            .size_full()
            .min_h_0()
            .child(status_bar(&line, compact, cx))
            .child(messages(id, &rows, &self.scroll, compact, cx))
            .child(self.compose(id, buttons, compact, cx))
            .into_any_element()
    }

    fn compose(
        &self,
        id: &'static str,
        buttons: ChatButtons,
        compact: bool,
        cx: &App,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let send_button = {
            let (conversation, input) = (self.conversation.clone(), self.input.clone());
            Button::new((id, 0_usize))
                .small()
                .primary()
                .when(compact, |b| b.icon(IconName::ArrowRight))
                .when(!compact, |b| b.label(w::SEND))
                .disabled(!buttons.send)
                .on_click(move |_, window, cx| send(&conversation, &input, window, cx))
        };
        let stop_button = {
            let conversation = self.conversation.clone();
            Button::new((id, 1_usize))
                .small()
                .outline()
                .label(w::STOP)
                .disabled(!buttons.stop)
                .on_click(move |_, _, cx| conversation.update(cx, |c, cx| c.stop(cx)))
        };
        let new_chat = {
            let conversation = self.conversation.clone();
            Button::new((id, 2_usize))
                .small()
                .ghost()
                .label(w::NEW_CHAT)
                .disabled(!buttons.new_chat)
                .on_click(move |_, _, cx| conversation.update(cx, |c, cx| c.new_chat(cx)))
        };
        h_flex()
            .flex_none()
            .gap_1()
            .px_2()
            .py_1p5()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.input).small()),
            )
            .child(send_button)
            .when(buttons.stop, |row| row.child(stop_button))
            .child(new_chat)
    }
}

/// Sends what the box holds and empties it when it went.
fn send(
    conversation: &Entity<Conversation>,
    input: &Entity<InputState>,
    window: &mut Window,
    cx: &mut App,
) {
    let text = input.read(cx).value().to_string();
    if conversation.update(cx, |c, cx| c.send(&text, cx)) {
        input.update(cx, |state, cx| state.set_value("", window, cx));
    }
}

fn tone_colour(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::Plain => theme.muted_foreground,
        Tone::Good => theme.success,
        Tone::Warn => theme.warning,
        Tone::Bad => theme.danger,
    }
}

fn status_bar(line: &StatusLine, compact: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .flex_none()
        .px_2()
        .py_1()
        .gap_0p5()
        .border_b_1()
        .border_color(theme.border)
        .text_xs()
        .child(
            div()
                .text_color(tone_colour(line.tone, cx))
                .child(line.text.clone()),
        )
        .when(!compact, |this| {
            this.child(div().text_color(theme.muted_foreground).child(w::NO_ORDERS))
        })
}

fn messages(
    id: &'static str,
    rows: &[MessageRow],
    scroll: &ScrollHandle,
    compact: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let list = v_flex()
        .id(id)
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(scroll)
        .gap_2()
        .p_2();
    if rows.is_empty() {
        return list
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(gpui_kit::component::Icon::new(IconName::Bot).large()),
            )
            .child(
                div()
                    .text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(w::EMPTY),
            )
            .child(
                div()
                    .max_w(px(360.))
                    .text_center()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(w::ABOUT),
            )
            .when(compact, |this| {
                this.child(
                    div()
                        .max_w(px(360.))
                        .text_center()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(w::NO_ORDERS),
                )
            });
    }
    list.children(rows.iter().map(|row| {
        let bubble = if row.mine {
            theme.secondary
        } else {
            theme.background
        };
        v_flex()
            .w_full()
            .when(row.mine, |this| this.items_end())
            .when(!row.mine, |this| this.items_start())
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(row.who),
            )
            .child(
                div()
                    .max_w(relative(if compact { 0.95 } else { 0.85 }))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(bubble)
                    .text_sm()
                    .child(row.text.clone()),
            )
            .when_some(row.note.clone(), |this, note| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(tone_colour(row.tone, cx))
                        .child(note),
                )
            })
    }))
}
