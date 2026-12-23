//! The desk's colours and typefaces for NSH screens: the GPUI Kit theme in
//! effect, the chart's rise and fall colours, the link colours, the
//! heatmap's steps, the small plots' colours and, in Practice, the Practice frame's colours, as an
//! NSH theme file ([`flinttrade_screens::theme`]). The colours of the bars,
//! tabs, panes, menus and badges come from the palette, as they do on every
//! other platform ([`flinttrade_screens::look`]).

use flinttrade_screens::look::PRACTICE_TINT_TOKEN;
use flinttrade_screens::shell::{PRACTICE_BAND_TOKEN, PRACTICE_FRAME_TOKEN, PRACTICE_INK_TOKEN};
use flinttrade_screens::theme::{Tokens, heat_ink_token, heat_token};
use flinttrade_ui::colour;
use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::theme::{LinkColour, PracticeLook};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use crate::heatmap_view::Bucket;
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

/// The desk's colours now, with a token per link colour, and the Practice
/// frame's when `practice` is given.
#[must_use]
pub fn tokens(appearance: &Appearance, practice: Option<PracticeLook>, cx: &App) -> Tokens {
    let theme = cx.theme();
    let colours = appearance.chart_colours();
    let palette = appearance.palette();
    let links = LinkColour::ALL.iter().filter_map(|&c| {
        Some((
            crate::screen_host::link_token(c)?,
            css(colour::hsla(palette.link(c))),
        ))
    });
    let mut extra: Vec<(String, String)> = links.collect();
    // The heatmap's steps and the text on them.
    for (i, step) in Bucket::ALL.iter().enumerate() {
        extra.push((heat_token(i), css(colour::hsla(step.colour(&palette)))));
        extra.push((heat_ink_token(i), css(colour::hsla(step.ink(&palette)))));
    }
    // The plots' and the candle chart's colours.
    let chart = flinttrade_screens::theme::CHART_TOKENS;
    for (token, colour) in [
        (chart.plot_top, colours.plot_top),
        (chart.plot_bottom, colours.plot_bottom),
        (chart.grid, colours.grid),
        (chart.axis, colours.axis),
        (chart.ink, colours.ink),
        (chart.dim, colours.dim),
        (chart.paper, colours.paper),
        (chart.cross, colours.cross),
        (chart.chip, colours.chip),
    ] {
        extra.push((token.to_owned(), css(colour)));
    }
    extra.extend(flinttrade_screens::look::extra(&palette));
    extra.extend(practice.into_iter().flat_map(|look| {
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
            (
                PRACTICE_TINT_TOKEN.to_owned(),
                css(colour::hsla(look.bar_tint)),
            ),
        ]
    }));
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
        good: css(theme.success),
        warn: css(theme.warning),
        bad: css(theme.danger),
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
