//! The Assistant widget: a compact chat with a model the user runs in
//! Unsloth Studio. The status line (whether Studio can be reached, what it
//! is busy with, which model answers), the messages, and the message box
//! with Send, Stop and New chat.
//!
//! The host keeps the conversation and sends the whole widget each time it
//! changes: about every 50 ms while an answer streams in. The messages are
//! kept by their place, each following its own words, so a streamed token
//! changes only the last message's text, in place: its text view reads the
//! Markdown again from the blocks that can still change. The message box
//! is never drawn again, so it keeps its text, its caret and the focus;
//! the list follows the newest message.
//!
//! A press only asks the host: Send posts the box's text and the host says
//! whether it went ([`Assistant::cleared`] counts the sends it took, and the
//! box empties when that moves); Stop and New chat post their own acts.
//! The Assistant has no tools: its answers are text to read, never orders.

use nsh_base::text_view::{MarkdownOptions, text_view};
use nsh_base::{button, input, theme};
use nsh_core::SubmitBehavior;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::live_words;
use super::{Action, Tone, ink, post};
use crate::chrome::token;
use crate::icons::{Glyph, icon_in};
use crate::look::{LOOK_TOKENS, size};

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assistant {
    /// The status line: Studio's reach, what is busy, the model.
    pub status: String,
    /// Its colour.
    #[serde(default)]
    pub status_tone: Tone,
    /// The messages, oldest first.
    pub messages: Vec<Message>,
    /// What stands in their place while there are none.
    pub empty: Empty,
    /// The words in the empty box.
    pub hint: String,
    /// The buttons' words.
    pub labels: Labels,
    /// Send may be pressed once there is text in the box.
    pub can_send: bool,
    /// Stop may be pressed: an answer is being written.
    pub can_stop: bool,
    /// New chat may be pressed.
    pub can_new_chat: bool,
    /// How many messages the host has taken from the box: when it moves,
    /// the box empties.
    pub cleared: u64,
}

/// One message.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    /// `You` or `Assistant`.
    pub who: String,
    /// The user wrote it: it sits on the right, as plain text.
    pub mine: bool,
    /// What it says so far; an answer's is Markdown.
    pub text: String,
    /// A line under it (writing, stopped, what went wrong), in its colour.
    #[serde(default)]
    pub note: Option<(String, Tone)>,
    /// The model is still writing it.
    #[serde(default)]
    pub writing: bool,
}

/// The words while there are no messages.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Empty {
    /// The heading.
    pub heading: String,
    /// What the Assistant is.
    pub about: String,
    /// That it places no orders.
    pub no_orders: String,
}

/// The buttons' words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Labels {
    /// Send.
    pub send: String,
    /// Stop.
    pub stop: String,
    /// New chat.
    pub new_chat: String,
}

/// How a model's answer is read: no HTML, images or links, which would
/// show what the model chose to fetch or where to go; the end of a
/// streaming answer shown as if it were closed.
fn answer_options(writing: bool) -> MarkdownOptions {
    MarkdownOptions {
        math: false,
        html: false,
        images: false,
        links: false,
        streaming: writing,
        ..MarkdownOptions::default()
    }
}

/// The widget `a` holds, for the widget `key`.
pub(super) fn draw(key: String, a: Memo<Assistant>) -> AnyElement {
    let status = computed(move || a.with(|a| (a.status.clone(), a.status_tone)));
    let messages = computed(move || a.with(|a| a.messages.clone()));
    let any = computed(move || messages.with(|m| !m.is_empty()));
    let empty = computed(move || a.with(|a| a.empty.clone()));
    // What the list follows: a new message, or more words in the last.
    let grown =
        computed(move || messages.with(|m| (m.len(), m.last().map_or(0, |m| m.text.len()))));
    let list = element_ref();
    effect(move || {
        let _ = grown.get();
        list.scroll_to_end(false);
    });
    view()
        .size_full()
        .flex_col()
        .child(
            view()
                .flex_none()
                .flex_row()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .child(
                    text(move || status.get().0)
                        .test_id("assistant-status")
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .text_color(move || ink(status.get().1)),
                )
                .child(new_chat(key.clone(), a)),
        )
        .child(
            scroll()
                .test_id("assistant-messages")
                .element_ref(&list)
                .flex_1()
                .min_h_0()
                .child(dynamic(move || {
                    if !any.get() {
                        return no_messages(empty);
                    }
                    view()
                        .gap_2()
                        .p_2()
                        .child(each(
                            move || (0..messages.with(Vec::len)).collect::<Vec<_>>(),
                            |i: &usize| *i,
                            move |i, _| message(messages, i.get_untracked()),
                        ))
                        .into_element()
                })),
        )
        .child(compose(key, a))
        .into_element()
}

/// The heading and what the Assistant is, in place of the messages.
fn no_messages(empty: Memo<Empty>) -> AnyElement {
    let quiet = |words: String| {
        text(words)
            .max_w(px(360.0))
            .text_center()
            .text_xs()
            .text_color(move || theme().muted_foreground)
    };
    dynamic(move || {
        let e = empty.get();
        view()
            .test_id("assistant-empty")
            .size_full()
            .items_center()
            .justify_center()
            .gap_2()
            .p_4()
            .child(icon_in(Glyph::Model, 32.0, move || {
                theme().muted_foreground
            }))
            .child(
                text(e.heading)
                    .text_xl()
                    .text_center()
                    .text_color(move || theme().foreground),
            )
            .child(quiet(e.about))
            .child(quiet(e.no_orders))
            .into_element()
    })
}

/// Message `i`, following its own words: drawn again only if who wrote it
/// changes, never for more words.
fn message(messages: Memo<Vec<Message>>, i: usize) -> AnyElement {
    let m = computed(move || messages.with(|m| m.get(i).cloned().unwrap_or_default()));
    let mine = computed(move || m.with(|m| m.mine));
    let who = computed(move || m.with(|m| m.who.clone()));
    let note = computed(move || m.with(|m| m.note.clone()));
    view()
        .test_id(&format!("assistant-message-{i}"))
        .w_full()
        .gap_0p5()
        .child(dynamic(move || {
            let mine = mine.get();
            let words = computed(move || m.with(|m| m.text.clone()));
            let writing = computed(move || m.with(|m| m.writing));
            let bubble = view()
                .test_id(&format!("assistant-text-{i}"))
                .max_w(relative(0.95))
                .px_3()
                .py_2()
                .rounded_lg()
                .border_1()
                .border_color(move || token(LOOK_TOKENS.card_line))
                .bg(move || {
                    if mine {
                        token(LOOK_TOKENS.accent_soft)
                    } else {
                        token(LOOK_TOKENS.card)
                    }
                });
            let bubble = if mine {
                bubble.child(
                    text(move || words.get())
                        .selectable(true)
                        .text_sm()
                        .text_color(move || theme().foreground),
                )
            } else {
                bubble.child(
                    text_view()
                        .markdown(move || Some(SharedString::from(words.get())))
                        .options(move || answer_options(writing.get()))
                        .selectable(true)
                        .gap_1()
                        .text_sm()
                        .text_color(move || theme().foreground),
                )
            };
            view()
                .w_full()
                .when(mine, View::items_end)
                .when(!mine, View::items_start)
                .child(
                    text(move || who.get())
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .child(bubble)
                .into_element()
        }))
        .child(dynamic(move || {
            note.get().map(|(words, tone)| {
                text(words)
                    .text_xs()
                    .text_color(move || ink(tone))
                    .into_element()
            })
        }))
        .into_element()
}

/// Starts over with an empty chat.
fn new_chat(key: String, a: Memo<Assistant>) -> AnyElement {
    let can = computed(move || a.with(|a| a.can_new_chat));
    let colour = move || {
        if can.get() {
            theme().foreground
        } else {
            token(LOOK_TOKENS.faint)
        }
    };
    button()
        .test_id("assistant-new-chat")
        .disabled(move || !can.get())
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(size::PILL))
        .px_3()
        .rounded_full()
        .bg(move || token(LOOK_TOKENS.pill))
        .hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
        .on_press(move || post(&key, Action::NewChat))
        .child(live_words(
            move || a.with(|a| a.labels.new_chat.clone()),
            colour,
        ))
        .into_element()
}

/// The message box with Send in it, never drawn again: the box keeps its
/// text, caret and focus while the messages change. Stop stands beside
/// Send while an answer is being written.
fn compose(key: String, a: Memo<Assistant>) -> AnyElement {
    let draft = signal(String::new());
    let can_send = computed(move || a.with(|a| a.can_send));
    let can_stop = computed(move || a.with(|a| a.can_stop));
    let labels = computed(move || a.with(|a| a.labels.clone()));
    let hint = computed(move || a.with(|a| a.hint.clone()));
    // The box empties once the host has taken what it held.
    let cleared = computed(move || a.with(|a| a.cleared));
    let seen = signal(cleared.get_untracked());
    effect(move || {
        let now = cleared.get();
        if now != seen.get_untracked() {
            seen.set(now);
            draft.set(String::new());
        }
    });
    let sendable = move || can_send.get() && !draft.with(|d| d.trim().is_empty());
    let send = {
        let key = key.clone();
        move || {
            if can_send.get_untracked() {
                let text = draft.get_untracked();
                if !text.trim().is_empty() {
                    post(&key, Action::Send { text });
                }
            }
        }
    };
    let send_box = send.clone();
    let round = |id: &str| {
        button()
            .test_id(id)
            .flex_none()
            .size(px(32.0))
            .items_center()
            .justify_center()
            .rounded_full()
    };
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .m_2()
        .pl_4()
        .pr_1()
        .h(px(42.0))
        .rounded_full()
        .border_1()
        .border_color(move || token(LOOK_TOKENS.card_line))
        .focus_within(|s| s.border_color(move || theme().ring))
        .bg(move || token(LOOK_TOKENS.pill))
        .child(
            input()
                .test_id("assistant-box")
                .value(move || draft.get())
                .placeholder(move || hint.get())
                .submit_behavior(SubmitBehavior::Submit)
                .flex_1()
                .min_w_0()
                .h(px(28.0))
                .bg(AdaptiveColor::TRANSPARENT)
                .text_sm()
                .text_color(move || theme().foreground)
                .on_change(move |typed: &str| draft.set(typed.to_owned()))
                .on_submit(move |_: &str| send_box()),
        )
        .child(dynamic(move || {
            can_stop.get().then(|| {
                let key = key.clone();
                round("assistant-stop")
                    .accessibility_label(labels.with(|l| l.stop.clone()))
                    .bg(move || token(LOOK_TOKENS.pill_hover))
                    .on_press(move || post(&key, Action::Stop))
                    .child(icon_in(Glyph::Stop, 16.0, move || theme().foreground))
                    .into_element()
            })
        }))
        .child(
            round("assistant-send")
                .accessibility_label(move || {
                    Some(SharedString::from(labels.with(|l| l.send.clone())))
                })
                .disabled(move || !sendable())
                .bg(move || {
                    if sendable() {
                        theme().foreground
                    } else {
                        token(LOOK_TOKENS.pill)
                    }
                })
                .on_press(send)
                .child(icon_in(Glyph::Send, 16.0, move || {
                    if sendable() {
                        theme().background
                    } else {
                        theme().muted_foreground
                    }
                })),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_widget_round_trips_through_json() {
        let a = Assistant {
            status: "Ready: qwen".into(),
            status_tone: Tone::Good,
            messages: vec![
                Message {
                    who: "You".into(),
                    mine: true,
                    text: "What is a straddle?".into(),
                    ..Message::default()
                },
                Message {
                    who: "Assistant".into(),
                    text: "A **straddle** is".into(),
                    note: Some(("Writing…".into(), Tone::Plain)),
                    writing: true,
                    ..Message::default()
                },
            ],
            can_stop: true,
            cleared: 1,
            ..Assistant::default()
        };
        let value = serde_json::to_value(&a).unwrap();
        assert_eq!(value["messages"][1]["note"][1], "plain");
        assert_eq!(serde_json::from_value::<Assistant>(value).unwrap(), a);
    }

    #[test]
    fn presses_name_themselves_in_words() {
        assert_eq!(
            serde_json::to_value(Action::Send { text: "hi".into() }).unwrap(),
            json!({ "action": "send", "text": "hi" })
        );
        assert_eq!(
            serde_json::to_value(Action::NewChat).unwrap(),
            json!({ "action": "new_chat" })
        );
    }

    #[test]
    fn answers_show_no_html_images_or_links() {
        let o = answer_options(true);
        assert!(!o.html && !o.images && !o.links && o.streaming);
        assert!(!answer_options(false).streaming);
    }
}
