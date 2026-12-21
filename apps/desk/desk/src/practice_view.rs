//! The note the scalper, the option chain and the basket show in Practice,
//! that orders there are simulated in the engine's Practice account. The
//! Positions, Orders and Safety widgets'
//! Practice figures are [`crate::practice_sheet`]'s, drawn by their NSH
//! screens ([`crate::screen_host`]). Nothing here places an order.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

/// A strip across the top of a widget that says `text`.
pub fn banner(text: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .px_2()
        .py_1()
        .text_xs()
        .border_b_1()
        .border_color(theme.border)
        .text_color(theme.warning)
        .child(text)
}
