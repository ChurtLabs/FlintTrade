//! The calculator widget: a display over a pad of five keys a row, that
//! also takes the keyboard while it has the focus. The host keeps the sum
//! and works it out exactly; a key pressed or typed is posted
//! ([`Action::Key`](super::Action::Key), [`Action::Typed`](super::Action::Typed))
//! and the display shows what the host sends back.

use nsh_base::{button, theme};
use nsh_core::keyboard::KeyEvent;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Action, Tone, ink, numbers, post};
use crate::chrome::token;
use crate::look::LOOK_TOKENS;
use crate::parts;

/// Keys a row.
pub const ROW: usize = 5;

/// What the widget draws.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Calculator {
    /// The number shown, or why there is none.
    pub display: String,
    /// The small line: the sum worked out, or the one being keyed.
    pub note: String,
    /// The last sum had no answer: the display says why, in the alarm's
    /// colour.
    pub failed: bool,
    /// The pad, row by row, [`ROW`] keys a row.
    pub keys: Vec<PadKey>,
    /// What the widget is for, at its foot.
    pub detail: String,
}

/// One key of the pad.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PadKey {
    /// What it shows.
    pub label: String,
    /// How it looks.
    #[serde(default)]
    pub look: KeyLook,
    /// It takes two keys' room.
    #[serde(default)]
    pub wide: bool,
    /// What screen readers say, when its label is a sign.
    #[serde(default)]
    pub tip: Option<String>,
}

/// How a key looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyLook {
    /// Outlined.
    #[default]
    Outline,
    /// The main colour: equals.
    Primary,
    /// The alarm's colour: clear.
    Danger,
}

/// The size of a display of `length` characters: large while it is short.
const fn digits(length: usize) -> f32 {
    match length {
        0..=7 => 52.0,
        8..=11 => 36.0,
        _ => 24.0,
    }
}

/// The calculator screen `calc` holds, for the widget `key`.
pub(super) fn draw(key: String, calc: Memo<Calculator>) -> AnyElement {
    let failed = computed(move || calc.with(|c| c.failed));
    let keys = computed(move || calc.with(|c| c.keys.clone()));
    let (k1, k2) = (key.clone(), key);
    // The keyboard carries on from the widget after a key is pressed.
    let me = element_ref();
    let display = view()
        .flex_grow(2.0)
        .basis(px(0.0))
        .items_end()
        .justify_end()
        .gap_0p5()
        .min_h(px(84.0))
        .px_3()
        .py_3()
        .rounded_lg()
        .bg(move || token(LOOK_TOKENS.card))
        .child(
            scroll().horizontal().w_full().child(
                text(move || calc.with(|c| c.display.clone()))
                    .test_id("calc-value")
                    .w_full()
                    .text_right()
                    .text_size(move || px(calc.with(|c| digits(c.display.chars().count()))))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_family(numbers)
                    .tabular_nums()
                    .text_color(move || {
                        if failed.get() {
                            ink(Tone::Bad)
                        } else {
                            theme().foreground
                        }
                    }),
            ),
        )
        .child(
            scroll().horizontal().w_full().child(
                text(move || calc.with(|c| c.note.clone()))
                    .test_id("calc-note")
                    .w_full()
                    .text_right()
                    .text_sm()
                    .font_family(numbers)
                    .text_color(move || theme().muted_foreground),
            ),
        );
    let pad = view()
        .flex_grow(3.0)
        .basis(px(0.0))
        .min_h(px(150.0))
        .gap_1()
        .child(dynamic(move || {
            let keys = keys.get();
            keys.chunks(ROW)
                .enumerate()
                .map(|(r, row)| {
                    let k1 = k1.clone();
                    view()
                        .flex_1()
                        .flex_row()
                        .gap_1()
                        .children(row.iter().enumerate().map(move |(c, pad_key)| {
                            pad_button(&k1, r * ROW + c, pad_key.clone(), me)
                        }))
                        .into_element()
                })
                .collect::<Vec<_>>()
        }));
    view()
        .test_id("calculator")
        .element_ref(&me)
        .size_full()
        .gap_1p5()
        .p_2()
        .focusable(true)
        .border_1()
        .border_color(AdaptiveColor::TRANSPARENT)
        .focus_within(|s| s.border_color(move || theme().ring))
        .on_key_down(move |e: &KeyEvent| {
            let m = e.modifiers;
            post(
                &k2,
                Action::Typed {
                    key: e.key.to_string(),
                    held: m.ctrl || m.alt || m.cmd,
                },
            );
        })
        .child(display)
        .child(pad)
        .child(
            text(move || calc.with(|c| c.detail.clone()))
                .flex_none()
                .text_xs()
                .text_color(move || theme().muted_foreground),
        )
        .into_element()
}

/// One key of the pad, the `index`th.
fn pad_button(key: &str, index: usize, pad_key: PadKey, me: ElementRef) -> AnyElement {
    let key = key.to_owned();
    let look = pad_key.look;
    let ground = move || match look {
        KeyLook::Primary => theme().foreground,
        KeyLook::Danger => parts::soft(Tone::Bad),
        KeyLook::Outline => token(LOOK_TOKENS.pill),
    };
    let label_ink = move || match look {
        KeyLook::Primary => theme().background,
        KeyLook::Danger => ink(Tone::Bad),
        KeyLook::Outline => theme().foreground,
    };
    view()
        .flex_1()
        .when(pad_key.wide, |v| v.flex_grow(2.0))
        .h_full()
        .min_w_0()
        .child(
            button()
                .test_id(&format!("calc-key-{index}"))
                .accessibility_label(pad_key.tip.clone().unwrap_or(pad_key.label.clone()))
                .size_full()
                .items_center()
                .justify_center()
                .rounded_lg()
                .bg(ground)
                .when(look == KeyLook::Outline, |b| {
                    b.hover(|s| s.bg(move || token(LOOK_TOKENS.pill_hover)))
                })
                .focusable(false)
                .active(|s| s.bg(move || theme().accent))
                .on_press(move || {
                    me.focus();
                    post(&key, Action::Key { index });
                })
                .child(
                    text(pad_key.label)
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_family(numbers)
                        .text_color(label_ink),
                ),
        )
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_default_to_outlined() {
        let key: PadKey = serde_json::from_value(serde_json::json!({ "label": "7" })).unwrap();
        assert_eq!(key.look, KeyLook::Outline);
        assert!(!key.wide);
    }
}
