//! The safety widget: the desk's kill switch, the MTM breaker against the
//! day's loss limit and the limits the desk order gate enforces, as cards;
//! in Practice, the Practice account's card above them.
//!
//! The host words every card. The kill switch's switch only posts
//! [`Action::KillSwitch`](super::Action::KillSwitch): the host turns the
//! desk's switch through its order gate, and the card shows what the gate
//! then says.

use nsh_base::theme;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Action, Tone, ink, labelled_switch, numbers, post};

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
    /// The kill switch, with what pressing it does.
    Switch {
        /// What pressing it does: Turn on, Turn off.
        label: String,
        /// It is on.
        on: bool,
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
            .child(dynamic(move || {
                cards
                    .get()
                    .into_iter()
                    .map(|c| card(&k1, c))
                    .collect::<Vec<_>>()
            }))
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
            .children(card.badge.map(|badge| {
                let tone = badge.tone;
                text(badge.text)
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || ink(tone))
            }))
    };
    view()
        .gap_1()
        .p_2()
        .rounded_lg()
        .border_1()
        .border_color(move || {
            if alert {
                ink(Tone::Bad)
            } else {
                theme().border
            }
        })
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
        Line::Switch { label, on } => {
            let key = key.to_owned();
            view()
                .flex_row()
                .items_center()
                .child(labelled_switch(
                    label,
                    move || on,
                    move |next| post(&key, Action::KillSwitch { on: next }),
                ))
                .into_element()
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_name_themselves_in_words() {
        let line = Line::Switch {
            label: "Turn on".into(),
            on: false,
        };
        assert_eq!(
            serde_json::to_value(&line).unwrap(),
            serde_json::json!({ "line": "switch", "label": "Turn on", "on": false })
        );
    }
}
