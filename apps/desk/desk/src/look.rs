//! The desk's look: the view crate's theme applied to GPUI.
//!
//! [`colours`] maps a [`Palette`] onto the component library's colour slots
//! and [`apply`] installs it with the text size, the radii and the
//! typefaces: the interface face as the theme's font family and the
//! numbers face as its monospace family. Nothing else in the desk names a
//! colour or a family.

use flinttrade_ui::chart::ChartColours;
use flinttrade_ui::colour::{hsla, readable_on};
use flinttrade_view::theme::{DayResult, Palette, Rgba, palette_in, radius};
use gpui_kit::base::TypographyTokens;
use gpui_kit::component::{Theme, ThemeColor, ThemeMode};
use gpui_kit::{Anchor, App, px};

use crate::settings::Look;

/// The text size the theme's sizes are measured against.
const BASE_TEXT_PX: f32 = 16.0;

/// The component library's colours, as theme data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colours {
    /// The ground of panels.
    pub background: Rgba,
    /// Main text.
    pub foreground: Rgba,
    /// A quiet ground, such as an in-the-money cell.
    pub muted: Rgba,
    /// Secondary text.
    pub muted_foreground: Rgba,
    /// Hairlines.
    pub border: Rgba,
    /// Field borders.
    pub input: Rgba,
    /// The main action.
    pub primary: Rgba,
    /// The main action under the pointer.
    pub primary_hover: Rgba,
    /// Text on the main action.
    pub primary_foreground: Rgba,
    /// A quiet button.
    pub secondary: Rgba,
    /// Text on a quiet button.
    pub secondary_foreground: Rgba,
    /// A highlighted menu or list row.
    pub accent: Rgba,
    /// Menus and pop-ups.
    pub popover: Rgba,
    /// Rises, profit and the buy button.
    pub up: Rgba,
    /// Text on the rising colour.
    pub up_foreground: Rgba,
    /// Falls, loss and the sell button.
    pub down: Rgba,
    /// Text on the falling colour.
    pub down_foreground: Rgba,
    /// A warning.
    pub warning: Rgba,
    /// Text on a warning.
    pub warning_foreground: Rgba,
    /// The tab strip.
    pub tab_bar: Rgba,
    /// The chosen tab.
    pub tab_active: Rgba,
    /// A table's heading row.
    pub table_head: Rgba,
    /// A row under the pointer.
    pub row_hover: Rgba,
    /// A chosen item's wash.
    pub selection: Rgba,
    /// A focused item's ring.
    pub ring: Rgba,
    /// A link.
    pub link: Rgba,
    /// A rising candle in the component library's charts.
    pub chart_up: Rgba,
    /// A falling candle in the component library's charts.
    pub chart_down: Rgba,
    /// Chart grids.
    pub chart_grid: Rgba,
}

/// The component library's colours for `p`.
#[must_use]
pub fn colours(p: &Palette) -> Colours {
    let on_any = |ground| readable_on(ground, p.inverse, p.ink_inverse);
    let pick = |a: Rgba, b: Rgba| {
        if a.contrast(p.ink) >= b.contrast(p.ink) {
            a
        } else {
            b
        }
    };
    Colours {
        background: p.base,
        foreground: p.ink,
        muted: p.base_3,
        muted_foreground: p.ink_2,
        border: p.line_soft,
        input: p.line_strong,
        primary: p.accent,
        primary_hover: p.accent_hover,
        primary_foreground: on_any(p.accent),
        secondary: p.base_3,
        secondary_foreground: p.ink,
        accent: p.base_3,
        popover: pick(p.surface, p.base_2),
        up: p.up,
        up_foreground: on_any(p.up),
        down: p.down,
        down_foreground: on_any(p.down),
        warning: p.ink_warn,
        warning_foreground: on_any(p.ink_warn),
        tab_bar: p.base_2,
        tab_active: p.base,
        table_head: p.base_2,
        row_hover: p.base_3,
        selection: p.accent_soft,
        ring: p.border_accent,
        link: p.accent_2,
        chart_up: p.chart.up,
        chart_down: p.chart.down,
        chart_grid: p.chart.grid,
    }
}

impl Colours {
    /// Writes these colours into the component library's slots.
    pub fn install(&self, t: &mut ThemeColor) {
        let c = |rgba| hsla(rgba);
        t.background = c(self.background);
        t.foreground = c(self.foreground);
        t.muted = c(self.muted);
        t.muted_foreground = c(self.muted_foreground);
        t.border = c(self.border);
        t.input = c(self.input);
        t.caret = c(self.foreground);

        t.primary = c(self.primary);
        t.primary_hover = c(self.primary_hover);
        t.primary_active = c(self.primary_hover);
        t.primary_foreground = c(self.primary_foreground);
        t.button_primary = c(self.primary);
        t.button_primary_hover = c(self.primary_hover);
        t.button_primary_active = c(self.primary_hover);
        t.button_primary_foreground = c(self.primary_foreground);

        t.secondary = c(self.secondary);
        t.secondary_hover = c(self.row_hover);
        t.secondary_active = c(self.row_hover);
        t.secondary_foreground = c(self.secondary_foreground);
        t.button = c(self.secondary);
        t.button_hover = c(self.row_hover);
        t.button_active = c(self.row_hover);
        t.button_foreground = c(self.secondary_foreground);

        t.accent = c(self.accent);
        t.accent_foreground = c(self.foreground);
        t.popover = c(self.popover);
        t.popover_foreground = c(self.foreground);

        t.success = c(self.up);
        t.success_hover = c(self.up);
        t.success_active = c(self.up);
        t.success_foreground = c(self.up_foreground);
        t.button_success = c(self.up);
        t.button_success_hover = c(self.up);
        t.button_success_active = c(self.up);
        t.button_success_foreground = c(self.up_foreground);
        t.danger = c(self.down);
        t.danger_hover = c(self.down);
        t.danger_active = c(self.down);
        t.danger_foreground = c(self.down_foreground);
        t.button_danger = c(self.down);
        t.button_danger_hover = c(self.down);
        t.button_danger_active = c(self.down);
        t.button_danger_foreground = c(self.down_foreground);
        t.warning = c(self.warning);
        t.warning_foreground = c(self.warning_foreground);

        t.tab_bar = c(self.tab_bar);
        t.tab = c(self.tab_bar);
        t.tab_active = c(self.tab_active);
        t.tab_foreground = c(self.muted_foreground);
        t.tab_active_foreground = c(self.foreground);
        t.title_bar = c(self.background);
        t.title_bar_border = c(self.border);

        t.table = c(self.background);
        t.table_even = c(self.background);
        t.table_head = c(self.table_head);
        t.table_head_foreground = c(self.muted_foreground);
        t.table_hover = c(self.row_hover);
        t.table_active = c(self.selection);
        t.table_active_border = c(self.ring);
        t.table_row_border = c(self.border);

        t.list = c(self.background);
        t.list_even = c(self.background);
        t.list_head = c(self.table_head);
        t.list_hover = c(self.row_hover);
        t.list_active = c(self.selection);
        t.list_active_border = c(self.ring);

        t.selection = c(self.selection);
        t.ring = c(self.ring);
        t.drag_border = c(self.primary);
        t.drop_target = c(self.selection);
        t.link = c(self.link);
        t.link_hover = c(self.link);
        t.link_active = c(self.link);
        t.scrollbar_thumb = c(self.input);
        t.scrollbar_thumb_hover = c(self.muted_foreground);

        t.chart_bullish = c(self.chart_up);
        t.chart_bearish = c(self.chart_down);
        t.chart_grid = c(self.chart_grid);
    }
}

/// The first family of `wanted` that is installed, if any.
#[must_use]
pub fn pick_family(wanted: &[&str], installed: &[String]) -> Option<String> {
    wanted
        .iter()
        .find(|family| installed.iter().any(|name| name == *family))
        .map(|family| (*family).to_owned())
}

/// The families the theme draws with: interface text and numbers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Families {
    /// Labels, headings, menus and buttons: the theme's font family.
    pub interface: String,
    /// Prices, quantities and tables: the theme's monospace family, which
    /// the panels read through [`flinttrade_ui::widgets::numbers_family`].
    pub numbers: String,
}

/// The families `look` asks for. A shipped face that is not installed
/// (its files did not register) falls back to the system's font, given
/// here as `system` (interface) and `system_mono` (numbers).
#[must_use]
pub fn families(look: Look, installed: &[String], system: &str, system_mono: &str) -> Families {
    let pick = |wanted: Option<&str>, fallback: &str| {
        wanted
            .and_then(|family| pick_family(&[family], installed))
            .unwrap_or_else(|| fallback.to_owned())
    };
    Families {
        interface: pick(look.interface_face.family(), system),
        numbers: pick(look.numbers_face.family(), system_mono),
    }
}

/// Installs `look` for the day's result `day` (which only the P&L theme uses).
pub fn apply(look: Look, day: DayResult, cx: &mut App) {
    let p = palette_in(look.theme, day, look.move_colours);
    let mode = if look.theme.is_dark() {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    // Loading a mode resets the colours, so the palette goes in afterwards.
    Theme::change(mode, None, cx);
    let installed = cx.text_system().all_font_names();
    // The component library's own defaults stand for the system's fonts;
    // it resolves them to an installed family itself.
    let system = TypographyTokens::default();
    let families = families(look, &installed, &system.sans, &system.mono);
    let colours = colours(&p);
    Theme::update(cx, |t| {
        colours.install(&mut t.colors);
        t.font_size = px(look.text_size.scale(BASE_TEXT_PX));
        t.radius = px(radius::MD);
        t.radius_lg = px(radius::LG);
        // At the top right a toast would cover the kill switch's open menu,
        // just after an order.
        t.notification.placement = Anchor::TopCenter;
        t.font_family = families.interface.into();
        t.mono_font_family = families.numbers.into();
    });
}

/// The look and the day's result, shared by every panel. Panels observe it
/// to repaint in a new theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Appearance {
    /// The chosen theme and text size.
    pub look: Look,
    /// The day's result, which tints the P&L theme.
    pub day: DayResult,
}

impl Appearance {
    /// The palette to paint with.
    #[must_use]
    pub const fn palette(&self) -> Palette {
        palette_in(self.look.theme, self.day, self.look.move_colours)
    }

    /// The chart's colours.
    #[must_use]
    pub fn chart_colours(&self) -> ChartColours {
        ChartColours::from_palette(&self.palette().chart)
    }

    /// The text scale, 1 at the standard size.
    #[must_use]
    pub fn text_scale(&self) -> f32 {
        text_scale(self.look)
    }
}

/// The text scale for a look, 1 at the standard size.
#[must_use]
pub fn text_scale(look: Look) -> f32 {
    look.text_size.scale(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::theme::{MoveColours, TextSize, ThemeId, palette};

    #[::core::prelude::v1::test]
    fn every_slot_comes_from_the_palette() {
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::None);
            let c = colours(&p);
            assert_eq!(c.background, p.base, "{theme:?}");
            assert_eq!(c.up, p.up);
            assert_eq!(c.down, p.down);
            assert_eq!(c.primary, p.accent);
            assert_eq!(c.chart_up, p.chart.up);
            assert_eq!(c.chart_down, p.chart.down);
            assert_eq!(c.warning, p.ink_warn);
        }
    }

    #[::core::prelude::v1::test]
    fn text_is_readable_on_its_ground() {
        let all = ThemeId::ALL
            .iter()
            .flat_map(|&theme| MoveColours::ALL.iter().map(move |&moves| (theme, moves)));
        for (theme, moves) in all {
            let c = colours(&palette_in(theme, DayResult::None, moves));
            assert!(c.foreground.contrast(c.background) >= 7.0, "{theme:?}");
            for (ground, ink) in [
                (c.primary, c.primary_foreground),
                (c.up, c.up_foreground),
                (c.down, c.down_foreground),
                (c.warning, c.warning_foreground),
            ] {
                assert!(
                    ink.contrast(ground) >= 3.0,
                    "{theme:?}: {} on {}",
                    ink.hex(),
                    ground.hex()
                );
            }
        }
    }

    #[::core::prelude::v1::test]
    fn installed_slots_match_the_mapping() {
        let p = palette(ThemeId::Glass, DayResult::None);
        let c = colours(&p);
        let mut t = *ThemeColor::dark();
        c.install(&mut t);
        assert_eq!(t.background, hsla(p.base));
        assert_eq!(t.button_success, hsla(p.up));
        assert_eq!(t.button_danger, hsla(p.down));
        assert_eq!(t.chart_bullish, hsla(p.chart.up));
        assert_eq!(t.primary, hsla(p.accent));
    }

    #[::core::prelude::v1::test]
    fn the_first_installed_family_wins() {
        let installed = vec!["Inter".to_owned(), "Roboto Flex".to_owned()];
        assert_eq!(
            pick_family(&["Barlow", "Roboto Flex"], &installed),
            Some("Roboto Flex".to_owned())
        );
        assert_eq!(pick_family(&["Geist Mono"], &installed), None);
    }

    #[::core::prelude::v1::test]
    fn the_chosen_faces_become_the_theme_families() {
        use flinttrade_view::theme::{InterfaceFace, NumbersFace};
        let installed = vec!["Barlow".to_owned(), "Geist Mono".to_owned()];
        let pick = |look| families(look, &installed, ".SystemUIFont", "Sys Mono");
        // The defaults are the shipped faces.
        assert_eq!(
            pick(Look::default()),
            Families {
                interface: "Barlow".to_owned(),
                numbers: "Barlow".to_owned(),
            }
        );
        let system = Look {
            interface_face: InterfaceFace::System,
            numbers_face: NumbersFace::SystemMono,
            ..Look::default()
        };
        assert_eq!(
            pick(system),
            Families {
                interface: ".SystemUIFont".to_owned(),
                numbers: "Sys Mono".to_owned(),
            }
        );
        // Each choice is independent.
        let mixed = Look {
            numbers_face: NumbersFace::SystemMono,
            ..Look::default()
        };
        assert_eq!(pick(mixed).interface, "Barlow");
        assert_eq!(pick(mixed).numbers, "Sys Mono");
        // A shipped face that did not register falls back to the system's.
        let none = families(Look::default(), &[], ".SystemUIFont", "Sys Mono");
        assert_eq!(none.interface, ".SystemUIFont");
        assert_eq!(none.numbers, "Sys Mono");
    }

    #[::core::prelude::v1::test]
    fn text_scales_with_the_size_setting() {
        let look = |text_size| Look {
            theme: ThemeId::Matte,
            text_size,
            ..Look::default()
        };
        assert_eq!(text_scale(look(TextSize::Standard)), 1.0);
        assert_eq!(text_scale(look(TextSize::Compact)), 0.75);
        assert_eq!(text_scale(look(TextSize::Spacious)), 1.25);
    }
}
