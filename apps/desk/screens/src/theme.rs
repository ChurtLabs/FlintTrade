//! The host's colours as an NSH theme.
//!
//! NSH's components draw with shadcn/ui's tokens. The desk hands its own
//! palette over as a theme file of shadcn/ui's ([`theme_json`]), so a
//! screen inside the desk wears the desk's colours, and it adds tokens of
//! FlintTrade's own: `up` (rises, profit, buying) and `down` (falls, loss,
//! selling), `good`, `warn` and `bad` (a state: working, to be checked,
//! refused), a token per link colour ([`link_token`]) and a token per
//! heatmap step and its text ([`heat_token`], [`heat_ink_token`]), and the
//! small plots' colours ([`CHART_TOKENS`]).

use serde_json::{Map, Value, json};

/// The token of rises, profit and buying.
pub const UP_TOKEN: &str = "up";
/// The token of falls, loss and selling.
pub const DOWN_TOKEN: &str = "down";
/// The token of a state that is working, or done.
pub const GOOD_TOKEN: &str = "good";
/// The token of a state to be checked.
pub const WARN_TOKEN: &str = "warn";
/// The token of a state that is not working, or refused.
pub const BAD_TOKEN: &str = "bad";

/// The plots' and the candle chart's tokens, which the host adds to
/// [`Tokens::extra`]: the plot's ground at its top and bottom, the grid,
/// the axis labels, lines and text drawn in ink, dimmed ones, the axes'
/// ground, the crosshair and the last price's tag.
pub const CHART_TOKENS: ChartTokens = ChartTokens {
    plot_top: "chart-plot-top",
    plot_bottom: "chart-plot-bottom",
    grid: "chart-grid",
    axis: "chart-axis",
    ink: "chart-ink",
    dim: "chart-dim",
    paper: "chart-paper",
    cross: "chart-cross",
    chip: "chart-chip",
};

/// The names of the small plots' tokens.
#[derive(Clone, Copy, Debug)]
pub struct ChartTokens {
    /// The plot's ground at its top.
    pub plot_top: &'static str,
    /// The plot's ground at its bottom.
    pub plot_bottom: &'static str,
    /// The grid.
    pub grid: &'static str,
    /// The axis labels.
    pub axis: &'static str,
    /// Lines and words drawn in ink.
    pub ink: &'static str,
    /// Dimmed lines and words.
    pub dim: &'static str,
    /// The axes' ground.
    pub paper: &'static str,
    /// The crosshair.
    pub cross: &'static str,
    /// The ground of the last price's tag.
    pub chip: &'static str,
}

/// The token of a link colour, by the name the layout file gives it
/// (`blue`, `purple`): `link-blue`. The host adds one per colour to
/// [`Tokens::extra`].
#[must_use]
pub fn link_token(colour: &str) -> String {
    format!("link-{colour}")
}

/// The token of the heatmap's step `step` (0, a big fall, to 6, a big
/// rise): `heat-3`. The host adds one per step to [`Tokens::extra`].
#[must_use]
pub fn heat_token(step: usize) -> String {
    format!("heat-{step}")
}

/// The token of the text on the heatmap's step `step`: `heat-ink-3`.
#[must_use]
pub fn heat_ink_token(step: usize) -> String {
    format!("heat-ink-{step}")
}

/// The host's colours, each a CSS colour such as `#1f6feb`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tokens {
    /// The ground of panels.
    pub background: String,
    /// Main text.
    pub foreground: String,
    /// A quiet ground, such as an in-the-money cell.
    pub muted: String,
    /// Secondary text.
    pub muted_foreground: String,
    /// Hairlines.
    pub border: String,
    /// Field borders.
    pub input: String,
    /// The main action.
    pub primary: String,
    /// Text on the main action.
    pub primary_foreground: String,
    /// A quiet button.
    pub secondary: String,
    /// Text on a quiet button.
    pub secondary_foreground: String,
    /// A highlighted row.
    pub accent: String,
    /// Menus and pop-ups.
    pub popover: String,
    /// Rises, profit and buying.
    pub up: String,
    /// Falls, loss and selling.
    pub down: String,
    /// A state that is working, or done.
    pub good: String,
    /// A state to be checked.
    pub warn: String,
    /// A state that is not working, or refused.
    pub bad: String,
    /// The interface typeface, if the host has one.
    pub font_sans: Option<String>,
    /// The numbers typeface, if the host has one.
    pub font_mono: Option<String>,
    /// Colour tokens of the host's own beyond these, by name, such as the
    /// Practice frame's ([`crate::shell::PRACTICE_FRAME_TOKEN`]).
    pub extra: Vec<(String, String)>,
}

/// `tokens` as a theme file of shadcn/ui's, for
/// `AppView::set_theme_json`. The host's palette already follows its
/// light or dark mode, so the same colours go to both.
#[must_use]
pub fn theme_json(tokens: &Tokens) -> String {
    let mut colours = Map::new();
    for (key, value) in [
        ("background", &tokens.background),
        ("foreground", &tokens.foreground),
        ("card", &tokens.background),
        ("card-foreground", &tokens.foreground),
        ("popover", &tokens.popover),
        ("popover-foreground", &tokens.foreground),
        ("muted", &tokens.muted),
        ("muted-foreground", &tokens.muted_foreground),
        ("border", &tokens.border),
        ("input", &tokens.input),
        ("ring", &tokens.primary),
        ("primary", &tokens.primary),
        ("primary-foreground", &tokens.primary_foreground),
        ("secondary", &tokens.secondary),
        ("secondary-foreground", &tokens.secondary_foreground),
        ("accent", &tokens.accent),
        ("accent-foreground", &tokens.foreground),
        ("destructive", &tokens.down),
        (UP_TOKEN, &tokens.up),
        (DOWN_TOKEN, &tokens.down),
        (GOOD_TOKEN, &tokens.good),
        (WARN_TOKEN, &tokens.warn),
        (BAD_TOKEN, &tokens.bad),
    ] {
        colours.insert(key.to_owned(), Value::String(value.clone()));
    }
    for (key, value) in &tokens.extra {
        colours.insert(key.clone(), Value::String(value.clone()));
    }
    let mut faces = Map::new();
    if let Some(sans) = &tokens.font_sans {
        faces.insert("font-sans".to_owned(), Value::String(sans.clone()));
    }
    if let Some(mono) = &tokens.font_mono {
        faces.insert("font-mono".to_owned(), Value::String(mono.clone()));
    }
    json!({ "cssVars": { "theme": faces, "light": colours.clone(), "dark": colours } }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Tokens {
        Tokens {
            background: "#101418".into(),
            foreground: "#e6e9ee".into(),
            muted: "#1c232b".into(),
            muted_foreground: "#9aa4b1".into(),
            border: "#2a333d".into(),
            input: "#34404c".into(),
            primary: "#3b82f6".into(),
            primary_foreground: "#ffffff".into(),
            secondary: "#1f2933".into(),
            secondary_foreground: "#e6e9ee".into(),
            accent: "#22303d".into(),
            popover: "#151b21".into(),
            up: "#16a34a".into(),
            down: "#dc2626".into(),
            good: "#22c55e".into(),
            warn: "#f59e0b".into(),
            bad: "#ef4444".into(),
            font_sans: Some("Inter".into()),
            font_mono: None,
            extra: vec![("practice-band".into(), "#7c3aed".into())],
        }
    }

    #[test]
    fn nsh_reads_the_desk_colours_in_both_modes() {
        let theme = nsh_base::Theme::from_json(&theme_json(&sample())).expect("theme parses");
        let hex = |c: nsh_core::Hsla| {
            let c: nsh_core::Rgba = c.into();
            let [r, g, b] = [c.r, c.g, c.b].map(|v| (v * 255.0).round() as u32);
            (r << 16) | (g << 8) | b
        };
        assert_eq!(hex(theme.primary.light), 0x3b_82_f6);
        assert_eq!(hex(theme.primary.dark), 0x3b_82_f6);
        assert_eq!(hex(theme.background.dark), 0x10_14_18);
        let up = theme.color("up").expect("up token");
        assert_eq!(hex(up.light), 0x16_a3_4a);
        let down = theme.color("down").expect("down token");
        assert_eq!(hex(down.dark), 0xdc_26_26);
        let warn = theme.color(WARN_TOKEN).expect("warn token");
        assert_eq!(hex(warn.light), 0xf5_9e_0b);
        assert_eq!(link_token("purple"), "link-purple");
        assert_eq!(heat_token(0), "heat-0");
        assert_eq!(heat_ink_token(6), "heat-ink-6");
        assert_eq!(theme.font_sans.as_deref(), Some("Inter"));
        assert_eq!(theme.font_mono, None);
        let band = theme.color("practice-band").expect("an extra token");
        assert_eq!(hex(band.dark), 0x7c_3a_ed);
    }
}
