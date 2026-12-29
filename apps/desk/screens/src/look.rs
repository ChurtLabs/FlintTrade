//! The desk's look as NSH tokens, classes and sizes, worked out from a
//! theme's palette ([`flinttrade_view::theme::Palette`]) alone. Nothing here
//! knows GPUI, so every platform NSH draws on (iOS, Android, macOS, Windows,
//! Linux, GPUI, the terminal and the web) takes the same five themes from the
//! same place.
//!
//! The GPUI desk builds its token file from GPUI Kit's theme and adds
//! [`extra`]: the colours of the bars, tabs, panes, menus and badges, which
//! GPUI Kit has no names for. A host without GPUI takes everything from
//! [`tokens`].

use crate::shell::{PRACTICE_BAND_TOKEN, PRACTICE_FRAME_TOKEN, PRACTICE_INK_TOKEN};
use crate::theme::{self, CHART_TOKENS, Tokens, heat_ink_token, heat_token, link_token};
use flinttrade_view::theme::{LinkColour, Paint, Palette, PracticeLook, Rgba, rgb, type_faces};
use serde::{Deserialize, Serialize};

/// The sizes of the window's parts, in points at the standard text size.
pub mod size {
    /// The top bar's height.
    pub const TOP_BAR: f32 = 48.0;
    /// The room between the dock and the window's sides and bottom.
    pub const DOCK_INSET: f32 = 6.0;
    /// The gap between two panes, which is also where they are resized.
    pub const SPLIT: f32 = 4.0;
    /// A pane's corner radius.
    pub const PANE_RADIUS: f32 = 6.0;
    /// The height of a pane's strip of tabs.
    pub const TAB_STRIP: f32 = 32.0;
    /// The height of a pill in a widget.
    pub const PILL: f32 = 28.0;
    /// The height of a round button or a pill on the top bar.
    pub const BAR_PILL: f32 = 32.0;
    /// The height of the price ticker under the top bar.
    pub const TICKER: f32 = 32.0;
    /// A menu's narrowest width.
    pub const MENU_WIDTH: f32 = 160.0;
    /// The height of a menu's row.
    pub const MENU_ROW: f32 = 32.0;
    /// A picker card's width.
    pub const CARD_WIDTH: f32 = 220.0;
    /// The height of the small drawing of a layout on a picker card.
    pub const CARD_THUMB: f32 = 124.0;
    /// Windows narrower than this are laid out as on a phone.
    pub const PHONE: f32 = 640.0;
}

/// The names of the look's own colour tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LookTokens {
    /// A layout tab at rest.
    pub tab: &'static str,
    /// A layout tab under the pointer.
    pub tab_hover: &'static str,
    /// The layout tab on show.
    pub tab_active: &'static str,
    /// The soft glow round the layout tab on show.
    pub tab_glow: &'static str,
    /// The tab on show in a pane that holds more than one.
    pub pane_tab: &'static str,
    /// The hairline round a pane.
    pub pane_line: &'static str,
    /// A pill (a rounded button on a bar) at rest.
    pub pill: &'static str,
    /// A pill under the pointer.
    pub pill_hover: &'static str,
    /// An add button at rest.
    pub add: &'static str,
    /// An add button under the pointer.
    pub add_hover: &'static str,
    /// The ground of a window of its own, such as Settings.
    pub window: &'static str,
    /// A menu's ground.
    pub menu: &'static str,
    /// The line round a menu, and between its parts.
    pub menu_line: &'static str,
    /// A menu's row under the pointer.
    pub menu_hover: &'static str,
    /// A card's ground.
    pub card: &'static str,
    /// The line round a card.
    pub card_line: &'static str,
    /// The gap between two panes under the pointer.
    pub grip: &'static str,
    /// The veil behind a drawer or a sheet.
    pub overlay: &'static str,
    /// The faintest words.
    pub faint: &'static str,
    /// The ground of a badge that says all is well.
    pub good_soft: &'static str,
    /// The ground of a badge that asks for attention.
    pub warn_soft: &'static str,
    /// The ground of a badge that reports a fault.
    pub bad_soft: &'static str,
    /// The ground of a badge that marks a choice.
    pub accent_soft: &'static str,
    /// The ground of an option in the money.
    pub in_money: &'static str,
    /// A chosen tool or switch on a chart.
    pub chart_on: &'static str,
    /// Its icon or words.
    pub chart_on_ink: &'static str,
    /// A chart's control under the pointer.
    pub chart_hover: &'static str,
    /// The gaps between a chart's strips.
    pub chart_band: &'static str,
    /// A chart's Buy button.
    pub chart_buy: &'static str,
    /// Its words.
    pub chart_buy_ink: &'static str,
}

/// The look's own colour tokens, by name.
pub const LOOK_TOKENS: LookTokens = LookTokens {
    tab: "look-tab",
    tab_hover: "look-tab-hover",
    tab_active: "look-tab-active",
    tab_glow: "look-tab-glow",
    pane_tab: "look-pane-tab",
    pane_line: "look-pane-line",
    pill: "look-pill",
    pill_hover: "look-pill-hover",
    add: "look-add",
    add_hover: "look-add-hover",
    window: "look-window",
    menu: "look-menu",
    menu_line: "look-menu-line",
    menu_hover: "look-menu-hover",
    card: "look-card",
    card_line: "look-card-line",
    grip: "look-grip",
    overlay: "look-overlay",
    faint: "look-faint",
    good_soft: "look-good-soft",
    warn_soft: "look-warn-soft",
    bad_soft: "look-bad-soft",
    accent_soft: "look-accent-soft",
    in_money: "look-in-money",
    chart_on: "chart-on",
    chart_on_ink: "chart-on-ink",
    chart_hover: "chart-hover",
    chart_band: "chart-band",
    chart_buy: "chart-buy",
    chart_buy_ink: "chart-buy-ink",
};

/// The wash laid over the top bar in Practice.
pub const PRACTICE_TINT_TOKEN: &str = "practice-tint";

/// How many tints the brokers' badges share.
pub const BROKER_TINTS: usize = 6;

/// The brokers' badge colours. None of them is a colour the themes give a
/// meaning: not a rise, a fall, a warning, the accent or Practice's violet.
const BROKER_HUES: [Rgba; BROKER_TINTS] = [
    rgb(0x5b8def),
    rgb(0x3fb6d3),
    rgb(0x7b94a8),
    rgb(0xb79b6c),
    rgb(0xc77d9b),
    rgb(0xc48a63),
];

/// How many colours the chart's indicators have.
pub const STUDY_COLOURS: usize = 5;

/// The indicators' line colours on a dark chart and on a light one. None is
/// a rise's or a fall's.
const STUDY_HUES: [(Rgba, Rgba); STUDY_COLOURS] = [
    (rgb(0x5ec8f2), rgb(0x0b7fab)),
    (rgb(0xf5b94d), rgb(0xa86400)),
    (rgb(0xb59cff), rgb(0x6a48d7)),
    (rgb(0xf08bc0), rgb(0xb8327d)),
    (rgb(0x9aa9c7), rgb(0x56657f)),
];

/// The token for the line of indicator `step` (0 to 4).
#[must_use]
pub fn study_token(step: usize) -> String {
    format!("chart-study-{step}")
}

/// The token for the ground of badge tint `step` (0 to 5).
#[must_use]
pub fn broker_token(step: usize) -> String {
    format!("broker-{step}")
}

/// The token for the letters on badge tint `step`.
#[must_use]
pub fn broker_ink_token(step: usize) -> String {
    format!("broker-ink-{step}")
}

/// The badge tint of the broker called `name`: always the same for the same
/// name, whatever other brokers there are.
#[must_use]
pub fn broker_tint(name: &str) -> usize {
    let sum = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .fold(7_u32, |sum, c| {
            sum.wrapping_mul(31).wrapping_add(u32::from(c))
        });
    sum as usize % BROKER_TINTS
}

/// The one or two letters on a broker's badge: the first letters of its first
/// two words, or the first two letters of a single word.
#[must_use]
pub fn initials(name: &str) -> String {
    let mut words = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let Some(first) = words.next() else {
        return String::new();
    };
    match words.next() {
        Some(second) => first
            .chars()
            .take(1)
            .chain(second.chars().take(1))
            .flat_map(char::to_uppercase)
            .collect(),
        None => first
            .chars()
            .take(2)
            .enumerate()
            .flat_map(|(at, c)| {
                let upper: Vec<char> = if at == 0 {
                    c.to_uppercase().collect()
                } else {
                    c.to_lowercase().collect()
                };
                upper
            })
            .collect(),
    }
}

/// The grounds that are more than one colour, as style classes: the page's
/// gradient or corner glow, a pane's smoked ground and the like.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Grounds {
    /// The page behind everything (empty: the theme's background).
    pub page: String,
    /// A pane of the dock.
    pub pane: String,
    /// The hairline under a pane's tabs, which fades out to the right.
    pub divider: String,
    /// The small drawing of a layout on a picker card.
    pub thumb: String,
}

/// The grounds of `palette`.
#[must_use]
pub fn grounds(palette: &Palette) -> Grounds {
    Grounds {
        page: css(&palette.page),
        pane: css(&palette.pane),
        divider: css(&palette.divider),
        thumb: match palette.page {
            Paint::Linear { stops, .. } => css(&Paint::Linear { angle: 119, stops }),
            other => css(&other),
        },
    }
}

/// `paint` as a style class.
#[must_use]
pub fn css(paint: &Paint) -> String {
    match *paint {
        Paint::Solid { colour } => format!("bg-[{}]", colour.hex()),
        Paint::Linear { angle, stops } => {
            let stops: Vec<String> = stops
                .iter()
                .map(|stop| format!("{}_{}%", stop.colour.hex(), f32::from(stop.at) / 10.0))
                .collect();
            format!("bg-[linear-gradient({angle}deg,{})]", stops.join(","))
        }
        // The glow sits in the top right corner and is gone well before the
        // far one, so only that corner carries the day's colour.
        Paint::CornerGlow { under, edge } => format!(
            "bg-[radial-gradient(circle_at_100%_0%,{}_0%,{}_70%)]",
            under.hex(),
            edge.hex()
        ),
    }
}

/// Of `light` and `dark`, the one that reads better on `ground`.
#[must_use]
pub fn readable_on(ground: Rgba, light: Rgba, dark: Rgba) -> Rgba {
    if light.contrast(ground) >= dark.contrast(ground) {
        light
    } else {
        dark
    }
}

/// `strength` parts in 100 of `toward` over `from`, opaque.
fn mix(from: Rgba, toward: Rgba, strength: u8) -> Rgba {
    let part = |a: u8, b: u8| {
        let strength = u16::from(strength.min(100));
        let sum = u16::from(a) * (100 - strength) + u16::from(b) * strength;
        u8::try_from((sum + 50) / 100).unwrap_or(u8::MAX)
    };
    Rgba {
        r: part(from.r, toward.r),
        g: part(from.g, toward.g),
        b: part(from.b, toward.b),
        a: u8::MAX,
    }
}

/// `colour` with `alpha` in place of its own.
const fn tint(colour: Rgba, alpha: u8) -> Rgba {
    Rgba { a: alpha, ..colour }
}

/// The colours of the bars, tabs, panes, menus and badges, by token name.
#[must_use]
pub fn extra(palette: &Palette) -> Vec<(String, String)> {
    let dark = palette.theme.is_dark();
    let names = LOOK_TOKENS;
    let white = rgb(0xffffff);
    let black = rgb(0x000000);
    // Lifts on a dark ground are white, on a light one black.
    let lift = |on_dark: u8, on_light: u8| {
        if dark {
            tint(white, on_dark)
        } else {
            tint(black, on_light)
        }
    };
    let mut all: Vec<(String, String)> = [
        (names.tab, palette.tab_idle),
        (names.tab_hover, palette.tab_hover),
        (names.tab_active, palette.tab_active),
        (
            names.tab_glow,
            if dark {
                tint(rgb(0xaed778), 0x1a)
            } else {
                tint(palette.up, 0x1f)
            },
        ),
        (names.pane_tab, lift(0x26, 0x0d)),
        (names.pane_line, lift(0x0a, 0x12)),
        (names.pill, palette.pill),
        (names.pill_hover, palette.pill_hover),
        (names.add, lift(0x08, 0x10)),
        (names.add_hover, lift(0x10, 0x20)),
        (
            names.window,
            // A light window's buttons are the colour of the light desk.
            if dark { palette.base } else { palette.surface },
        ),
        (
            names.menu,
            if dark {
                palette.base_2
            } else {
                palette.surface
            },
        ),
        (names.menu_line, palette.line),
        (names.menu_hover, tint(palette.inverse, 0x1a)),
        (names.card, palette.card),
        (names.card_line, palette.line),
        (names.grip, palette.line_strong),
        (names.overlay, palette.overlay),
        (names.faint, palette.ink_3),
        (names.good_soft, tint(palette.up, 0x24)),
        (names.warn_soft, tint(palette.ink_warn, 0x24)),
        (names.bad_soft, tint(palette.down, 0x24)),
        (names.accent_soft, tint(palette.accent, 0x24)),
        (
            names.in_money,
            tint(rgb(0xfcce00), if dark { 0x1f } else { 0x2e }),
        ),
    ]
    .map(|(name, colour)| (name.to_owned(), colour.hex()))
    .to_vec();
    for (step, (on_dark, on_light)) in STUDY_HUES.into_iter().enumerate() {
        let hue = if dark { on_dark } else { on_light };
        all.push((study_token(step), hue.hex()));
    }
    let chart = &palette.chart;
    all.extend([
        (names.chart_on.to_owned(), chart.on.hex()),
        (names.chart_on_ink.to_owned(), chart.on_ink.hex()),
        (names.chart_hover.to_owned(), chart.hover.hex()),
        (names.chart_band.to_owned(), chart.band.hex()),
        (names.chart_buy.to_owned(), chart.buy.hex()),
        (names.chart_buy_ink.to_owned(), chart.buy_ink.hex()),
    ]);
    for (step, hue) in BROKER_HUES.into_iter().enumerate() {
        let ground = mix(palette.base_2, hue, 30);
        let letters = if dark {
            mix(hue, white, 55)
        } else {
            mix(hue, black, 55)
        };
        all.push((broker_token(step), ground.hex()));
        all.push((broker_ink_token(step), letters.hex()));
    }
    all
}

/// The heatmap's seven steps, from the deepest fall to the strongest rise:
/// how strong the colour is over the raised ground, and which way it goes.
const HEAT: [(u8, bool); 7] = [
    (100, false),
    (65, false),
    (35, false),
    (0, true),
    (35, true),
    (65, true),
    (100, true),
];

/// Every token a screen reads, from `palette` alone, and Practice's own
/// colours where the window is in Practice.
#[must_use]
pub fn tokens(palette: &Palette, practice: Option<&PracticeLook>) -> Tokens {
    let on = |ground: Rgba| readable_on(ground, palette.inverse, palette.ink_inverse).hex();
    let popover = {
        let (surface, base) = (palette.surface, palette.base_2);
        if palette.ink.contrast(surface) >= palette.ink.contrast(base) {
            surface
        } else {
            base
        }
    };
    let chart = &palette.chart;
    let names = CHART_TOKENS;
    let mut more: Vec<(String, String)> = LinkColour::ALL
        .iter()
        .copied()
        .filter(|colour| *colour != LinkColour::Unlinked)
        .filter_map(|colour| {
            let name = serde_json::to_value(colour).ok()?.as_str()?.to_owned();
            Some((link_token(&name), palette.link(colour).hex()))
        })
        .collect();
    for (step, (strength, rising)) in HEAT.into_iter().enumerate() {
        let toward = if rising { palette.up } else { palette.down };
        let tile = mix(palette.base_2, toward, strength);
        more.push((heat_token(step), tile.hex()));
        more.push((
            heat_ink_token(step),
            readable_on(tile, rgb(0xffffff), rgb(0x000000)).hex(),
        ));
    }
    more.extend(
        [
            (names.plot_top, chart.plot_top),
            (names.plot_bottom, chart.plot_bottom),
            (names.grid, chart.grid),
            (names.axis, chart.axis_ink),
            (names.ink, chart.ink),
            (names.dim, chart.dim),
            (names.paper, chart.paper),
            (names.cross, chart.cross),
            (names.chip, chart.chip),
        ]
        .map(|(name, colour)| (name.to_owned(), colour.hex())),
    );
    more.extend(extra(palette));
    if let Some(look) = practice {
        more.extend(
            [
                (PRACTICE_FRAME_TOKEN, look.frame),
                (PRACTICE_BAND_TOKEN, look.band),
                (PRACTICE_INK_TOKEN, look.band_ink),
                (PRACTICE_TINT_TOKEN, look.bar_tint),
            ]
            .map(|(name, colour)| (name.to_owned(), colour.hex())),
        );
    }
    Tokens {
        background: palette.base.hex(),
        foreground: palette.ink.hex(),
        muted: palette.base_3.hex(),
        muted_foreground: palette.ink_2.hex(),
        border: palette.line_soft.hex(),
        input: palette.line_strong.hex(),
        primary: palette.accent.hex(),
        primary_foreground: on(palette.accent),
        secondary: palette.base_3.hex(),
        secondary_foreground: palette.ink.hex(),
        accent: palette.base_3.hex(),
        popover: popover.hex(),
        up: chart.up.hex(),
        down: chart.down.hex(),
        good: palette.up.hex(),
        warn: palette.ink_warn.hex(),
        bad: palette.down.hex(),
        font_sans: Some(type_faces::BARLOW.to_owned()),
        font_mono: Some(type_faces::BARLOW.to_owned()),
        extra: more,
    }
}

/// The NSH theme file for `palette`: what a host without GPUI gives NSH.
#[must_use]
pub fn theme_file(palette: &Palette, practice: Option<&PracticeLook>) -> String {
    theme::theme_json(&tokens(palette, practice))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::theme::{DayResult, ThemeId, palette, practice_look};

    /// `top` as it shows over an opaque `under`.
    fn over(top: Rgba, under: Rgba) -> Rgba {
        let strength = u8::try_from(u16::from(top.a) * 100 / 255).unwrap_or(100);
        mix(under, tint(top, u8::MAX), strength)
    }

    fn value(all: &[(String, String)], name: &str) -> String {
        all.iter()
            .find(|(key, _)| key == name)
            .map(|(_, colour)| colour.clone())
            .unwrap_or_default()
    }

    /// A `#rrggbb` or `#rrggbbaa` colour.
    fn read(hex: &str) -> Rgba {
        let digits = hex.trim_start_matches('#');
        let part = |at: usize| {
            digits
                .get(at..at + 2)
                .and_then(|two| u8::from_str_radix(two, 16).ok())
        };
        Rgba {
            r: part(0).unwrap_or(0),
            g: part(2).unwrap_or(0),
            b: part(4).unwrap_or(0),
            a: part(6).unwrap_or(u8::MAX),
        }
    }

    #[test]
    fn every_theme_gives_nsh_a_theme_file_it_takes() {
        for theme in ThemeId::ALL {
            let look = palette(*theme, DayResult::None);
            let practice = practice_look(*theme);
            let file = theme_file(&look, Some(&practice));
            let read = nsh_base::Theme::from_json(&file);
            assert!(read.is_ok(), "{theme:?}: {:?}", read.err());
            let Ok(read) = read else { continue };
            for (name, _) in tokens(&look, Some(&practice)).extra {
                assert!(read.color(&name).is_some(), "{theme:?} has no {name}");
            }
        }
    }

    #[test]
    fn words_read_on_their_ground_in_every_theme() {
        for theme in ThemeId::ALL {
            let look = palette(*theme, DayResult::None);
            let all = tokens(&look, None);
            assert!(look.ink.contrast(look.base) >= 7.0, "{theme:?}: words");
            assert!(
                read(&all.primary_foreground).contrast(look.accent) >= 3.0,
                "{theme:?}: a chosen button"
            );
            let menu = read(&value(&all.extra, LOOK_TOKENS.menu));
            assert!(look.ink.contrast(menu) >= 7.0, "{theme:?}: a menu");
            // The tab on show sits on the page, or on its own opaque ground.
            let tab = over(read(&value(&all.extra, LOOK_TOKENS.tab_active)), look.base);
            assert!(look.ink.contrast(tab) >= 7.0, "{theme:?}: the tab on show");
            for step in 0..BROKER_TINTS {
                let ground = read(&value(&all.extra, &broker_token(step)));
                let letters = read(&value(&all.extra, &broker_ink_token(step)));
                assert!(
                    letters.contrast(ground) >= 4.5,
                    "{theme:?}: broker tint {step} is {:.2}",
                    letters.contrast(ground)
                );
            }
            for step in 0..HEAT.len() {
                let ground = read(&value(&all.extra, &heat_token(step)));
                let ink = read(&value(&all.extra, &heat_ink_token(step)));
                assert!(ink.contrast(ground) >= 4.5, "{theme:?}: heat step {step}");
            }
        }
    }

    #[test]
    fn grounds_are_classes_nsh_reads() {
        let matte = grounds(&palette(ThemeId::Matte, DayResult::None));
        assert_eq!(
            matte.page,
            "bg-[linear-gradient(107deg,#1e3237_0%,#060809_80%)]"
        );
        assert_eq!(
            matte.pane,
            "bg-[linear-gradient(104deg,#15181980_0.9%,#00000080_99.1%)]"
        );
        assert_eq!(
            matte.thumb,
            "bg-[linear-gradient(119deg,#1e3237_0%,#060809_80%)]"
        );
        let light = grounds(&palette(ThemeId::Light, DayResult::None));
        assert_eq!(light.pane, "bg-[#ffffff]");
    }

    #[test]
    fn only_the_day_theme_follows_the_days_result() {
        for theme in ThemeId::ALL {
            let quiet = grounds(&palette(*theme, DayResult::None)).page;
            let gain = grounds(&palette(*theme, DayResult::Profit)).page;
            let loss = grounds(&palette(*theme, DayResult::Loss)).page;
            let follows = *theme == ThemeId::PnlBased;
            assert_eq!(quiet != gain, follows, "{theme:?}");
            assert_eq!(quiet != loss, follows, "{theme:?}");
            assert_eq!(gain != loss, follows, "{theme:?}");
        }
    }

    #[test]
    fn a_broker_keeps_its_badge() {
        assert_eq!(initials("Dhan"), "Dh");
        assert_eq!(initials("Kotak Neo"), "KN");
        assert_eq!(initials("5paisa"), "5p");
        assert_eq!(initials("  "), "");
        assert_eq!(broker_tint("Kotak Neo"), broker_tint("kotakneo"));
        assert!(broker_tint("Dhan") < BROKER_TINTS);
        assert!(broker_tint("") < BROKER_TINTS);
    }
}
