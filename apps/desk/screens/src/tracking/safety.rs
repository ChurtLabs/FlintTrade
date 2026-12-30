//! The safety widget: the desk's kill switch, the MTM breaker against the
//! day's loss limit and the limits the desk order gate enforces, as cards;
//! in Practice, the Practice account's card above them.
//!
//! The host words every card. The kill switch's buttons only post
//! [`Action::KillSwitch`](super::Action::KillSwitch): the host presses the
//! switch through its order gate, and the card shows what the gate then
//! says.

use nsh_base::{button, theme};
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Action, Tone, ink, numbers, post};
use crate::parts;

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Safety {
    /// The Practice account's card, in Practice.
    pub practice: Option<Card>,
    /// The desk's cards: the kill switch, the breaker and the limits.
    pub cards: Vec<Card>,
    /// What the widget is for, at its foot.
    pub detail: String,
}

/// A card.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Card {
    /// Its title.
    pub title: String,
    /// The account's card: its title is a heading with when it was read,
    /// over a line, rather than a small capital label.
    #[serde(default)]
    pub account: bool,
    /// When its figures were read.
    #[serde(default)]
    pub read_at: Option<String>,
    /// A word at the title's right end: the breaker's state.
    #[serde(default)]
    pub badge: Option<Word>,
    /// Drawn with an alarm's border: the switch is on, the breaker tripped.
    #[serde(default)]
    pub alert: bool,
    /// Its lines.
    pub lines: Vec<Line>,
}

/// A word in a colour.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Word {
    /// The word.
    pub text: String,
    /// Its colour.
    #[serde(default)]
    pub tone: Tone,
}

/// What a button of the kill switch asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KillPress {
    /// Stop new orders.
    Stop,
    /// Stop new orders and close everything.
    Close,
    /// Take new orders again.
    TurnOff,
}

/// A button of the kill switch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KillButton {
    /// Its words.
    pub label: String,
    /// What it asks for.
    pub press: KillPress,
}

/// One line of a card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "line", rename_all = "snake_case")]
pub enum Line {
    /// A label on the left and its value on the right.
    Figure {
        /// The label.
        label: String,
        /// The value.
        value: String,
        /// The value's colour.
        #[serde(default)]
        tone: Tone,
        /// The value is a word, not a figure: not in the numbers typeface.
        #[serde(default)]
        word: bool,
    },
    /// A quiet line of text.
    Note {
        /// The text.
        text: String,
        /// Small, as a card's explanation.
        #[serde(default)]
        small: bool,
    },
    /// The kill switch's buttons.
    KillSwitch {
        /// Each button, in order.
        buttons: Vec<KillButton>,
    },
    /// A bar filled to `share` (0 to 1).
    Bar {
        /// How full.
        share: f32,
        /// The fill's colour.
        tone: Tone,
    },
}

/// The safety screen `safety` holds, for the widget `key`.
pub(super) fn draw(key: String, safety: Memo<Safety>) -> AnyElement {
    let practice = computed(move || safety.with(|s| s.practice.clone()));
    let cards = computed(move || safety.with(|s| s.cards.clone()));
    let (k1, k2) = (key.clone(), key);
    let desk = scroll().test_id("safety").flex_1().min_h_0().child(
        view()
            .gap_2()
            .p_2()
            // Each card on its own: a loss that moves with the prices leaves
            // the kill switch's buttons where they are, or one replaced
            // under a press would never hear it.
            .child(each(
                move || cards.with(|c| (0..c.len()).collect::<Vec<_>>()),
                |i: &usize| *i,
                move |i, _| {
                    let key = k1.clone();
                    let one = computed(move || cards.with(|c| c.get(i.get()).cloned()));
                    dynamic(move || one.get().map(|c| card(&key, c)))
                },
            ))
            .child(
                text(move || safety.with(|s| s.detail.clone()))
                    .text_xs()
                    .text_color(move || theme().muted_foreground),
            ),
    );
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            practice
                .get()
                .map(|c| view().flex_none().p_2().child(card(&k2, c)))
        }))
        .child(desk)
        .into_element()
}

/// One card.
fn card(key: &str, card: Card) -> AnyElement {
    let alert = card.alert;
    let title = if card.account {
        view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .pb_1()
            .border_b_1()
            .border_color(move || theme().border)
            .child(
                text(card.title)
                    .flex_grow(1.0)
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().foreground),
            )
            .children(card.read_at.map(|at| {
                text(at)
                    .text_xs()
                    .text_color(move || theme().muted_foreground)
            }))
    } else {
        view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .child(
                text(card.title.to_uppercase())
                    .flex_grow(1.0)
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || theme().muted_foreground),
            )
            .children(card.badge.map(|badge| parts::chip(badge.text, badge.tone)))
    };
    parts::card(alert)
        .child(title)
        .children(card.lines.into_iter().map(|l| line(key, l)))
        .into_element()
}

/// One line of a card.
fn line(key: &str, line: Line) -> AnyElement {
    match line {
        Line::Figure {
            label,
            value,
            tone,
            word,
        } => view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_x_2()
            .child(
                text(label)
                    .flex_grow(1.0)
                    .text_sm()
                    .text_color(move || theme().foreground),
            )
            .child(
                text(value)
                    .text_sm()
                    .text_right()
                    .when(!word, |t| t.font_family(numbers).tabular_nums())
                    .text_color(move || ink(tone)),
            )
            .into_element(),
        Line::Note { text: words, small } => text(words)
            .when(small, |t| t.text_xs())
            .when(!small, |t| t.text_sm())
            .text_color(move || theme().muted_foreground)
            .into_element(),
        Line::KillSwitch { buttons } => view()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_2()
            .children(buttons.into_iter().map(|b| kill_button(key, b)))
            .into_element(),
        Line::Bar { share, tone } => view()
            .h(px(6.0))
            .w_full()
            .rounded_full()
            .bg(move || theme().secondary)
            .child(
                view()
                    .h_full()
                    .rounded_full()
                    .bg(move || ink(tone))
                    .w(relative(share.clamp(0.0, 1.0))),
            )
            .into_element(),
    }
}

/// A button of the kill switch: the two that stop orders in the alarm's
/// colour.
fn kill_button(key: &str, kill: KillButton) -> AnyElement {
    let key = key.to_owned();
    let KillButton { label, press } = kill;
    let alarm = press != KillPress::TurnOff;
    button()
        .accessibility_label(label.clone())
        .rounded_full()
        .px_3()
        .py_1()
        .border_1()
        .border_color(move || {
            if alarm {
                ink(Tone::Bad)
            } else {
                theme().border
            }
        })
        .hover(|s| s.bg(move || theme().accent))
        .active(|s| s.bg(move || theme().accent))
        .on_press(move || post(&key, Action::KillSwitch { press }))
        .child(text(label).text_sm().text_color(move || {
            if alarm {
                ink(Tone::Bad)
            } else {
                theme().foreground
            }
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_name_themselves_in_words() {
        let line = Line::KillSwitch {
            buttons: vec![KillButton {
                label: "Stop new orders".into(),
                press: KillPress::Stop,
            }],
        };
        assert_eq!(
            serde_json::to_value(&line).unwrap(),
            serde_json::json!({
                "line": "kill_switch",
                "buttons": [{ "label": "Stop new orders", "press": "stop" }],
            })
        );
    }
}
