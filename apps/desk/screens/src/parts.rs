//! The small parts every screen shares: a chip, a state's dot, a broker's
//! badge, a card and a section's heading.
//!
//! They carry the look of the tools the desk has and a one-broker terminal
//! doesn't: which broker a row belongs to, whether an account can trade, what
//! mode the desk is in. A colour never stands alone: every state is said in
//! words as well.

use nsh_base::theme;
use nsh_core::prelude::*;

use crate::chrome::token;
use crate::look::{LOOK_TOKENS, broker_ink_token, broker_tint, broker_token, initials};
use crate::tracking::{Tone, ink};

/// The soft ground a state is written on.
#[must_use]
pub fn soft(tone: Tone) -> AdaptiveColor {
    match tone {
        Tone::Good | Tone::Up => token(LOOK_TOKENS.good_soft),
        Tone::Warn => token(LOOK_TOKENS.warn_soft),
        Tone::Bad | Tone::Down => token(LOOK_TOKENS.bad_soft),
        Tone::Plain | Tone::Muted => token(LOOK_TOKENS.pill),
    }
}

/// A round chip: a state or a kind in a word or two, on its soft ground.
pub fn chip(words: impl Into<String>, tone: Tone) -> AnyElement {
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .px_2()
        .py_0p5()
        .rounded_full()
        .bg(move || soft(tone))
        .child(
            text(words.into())
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(move || ink(tone)),
        )
        .into_element()
}

/// The small round light beside a state's words.
pub fn dot(tone: Tone) -> AnyElement {
    view()
        .flex_none()
        .w(px(6.0))
        .h(px(6.0))
        .rounded_full()
        .bg(move || ink(tone))
        .into_element()
}

/// A broker's badge: its initials on its own tint. It is the same on every
/// screen, so a row's broker can be told at a glance. It is no logo.
pub fn broker_badge(name: &str) -> AnyElement {
    let step = broker_tint(name);
    let (ground, letters) = (broker_token(step), broker_ink_token(step));
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(18.0))
        .min_w(px(18.0))
        .px_1()
        .rounded_sm()
        .bg(move || theme().color(&ground).unwrap_or(theme().muted))
        .child(
            text(initials(name))
                .text_size(px(10.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || theme().color(&letters).unwrap_or(theme().foreground)),
        )
        .into_element()
}

/// The heading of a part of a screen.
pub fn heading(words: impl Into<String>) -> AnyElement {
    text(words.into())
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || theme().foreground)
        .into_element()
}

/// The ground of a card: raised a little, with a hairline and 8-point
/// corners. A card that warns has its hairline in the colour of a loss.
pub fn card(alert: bool) -> nsh_core::element::View {
    view()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_lg()
        .border_1()
        .border_color(move || {
            if alert {
                ink(Tone::Bad)
            } else {
                token(LOOK_TOKENS.card_line)
            }
        })
        .bg(move || token(LOOK_TOKENS.card))
}
