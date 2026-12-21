//! The host's colours as an NSH theme.
//!
//! NSH's components draw with shadcn/ui's tokens. The desk hands its own
//! palette over as a theme file of shadcn/ui's ([`theme_json`]), so a
//! screen inside the desk wears the desk's colours, and it adds two tokens
//! of FlintTrade's own: `up` (rises, profit, buying) and `down` (falls,
//! loss, selling).

use serde_json::{Map, Value, json};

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
        ("up", &tokens.up),
        ("down", &tokens.down),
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
        assert_eq!(theme.font_sans.as_deref(), Some("Inter"));
        assert_eq!(theme.font_mono, None);
        let band = theme.color("practice-band").expect("an extra token");
        assert_eq!(hex(band.dark), 0x7c_3a_ed);
    }
}
