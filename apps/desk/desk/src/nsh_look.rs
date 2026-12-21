//! The desk's colours and typefaces for NSH screens: the GPUI Kit theme in
//! effect, the chart's rise and fall colours and, in Practice, the Practice
//! frame's colours, as an NSH theme file ([`flinttrade_screens::theme`]).

use flinttrade_screens::shell::{PRACTICE_BAND_TOKEN, PRACTICE_FRAME_TOKEN, PRACTICE_INK_TOKEN};
use flinttrade_screens::theme::Tokens;
use flinttrade_ui::colour;
use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::theme::PracticeLook;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::look::Appearance;

/// `c` as a CSS colour, `#rrggbb` or `#rrggbbaa`.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
#[must_use]
pub fn css(c: Hsla) -> String {
    let c = c.to_rgb();
    let [r, g, b, a] = [c.r, c.g, c.b, c.a].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
    if a == u8::MAX {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// The desk's colours now, with the Practice frame's when `practice` is
/// given.
#[must_use]
pub fn tokens(appearance: &Appearance, practice: Option<PracticeLook>, cx: &App) -> Tokens {
    let theme = cx.theme();
    let colours = appearance.chart_colours();
    let extra = practice
        .map(|look| {
            vec![
                (
                    PRACTICE_FRAME_TOKEN.to_owned(),
                    css(colour::hsla(look.frame)),
                ),
                (PRACTICE_BAND_TOKEN.to_owned(), css(colour::hsla(look.band))),
                (
                    PRACTICE_INK_TOKEN.to_owned(),
                    css(colour::hsla(look.band_ink)),
                ),
            ]
        })
        .unwrap_or_default();
    Tokens {
        background: css(theme.background),
        foreground: css(theme.foreground),
        muted: css(theme.muted),
        muted_foreground: css(theme.muted_foreground),
        border: css(theme.border),
        input: css(theme.input),
        primary: css(theme.primary),
        primary_foreground: css(theme.primary_foreground),
        secondary: css(theme.secondary),
        secondary_foreground: css(theme.secondary_foreground),
        accent: css(theme.accent),
        popover: css(theme.popover),
        up: css(colours.up),
        down: css(colours.down),
        font_sans: Some(theme.font_family.to_string()),
        font_mono: Some(numbers_family(cx).to_string()),
        extra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn colours_are_written_as_css() {
        assert_eq!(css(hsla(0., 0., 1., 1.)), "#ffffff");
        assert_eq!(css(hsla(0., 0., 0., 0.5)), "#00000080");
    }
}
