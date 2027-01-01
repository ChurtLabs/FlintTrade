//! The desk's look as data: five colour themes, six text sizes, five link
//! colours, the typefaces with the interface and numbers choices, and the
//! corner radii.
//!
//! The native desk paints with these values and the web client writes them
//! out as CSS variables, so both clients share one set of numbers. Nothing
//! here draws anything, which keeps the crate free of UI code and wasm-clean.
//!
//! Colours are stored as 8-bit RGBA. Where the design uses a gradient, the
//! gradient is kept as data ([`Paint`]) so each client can draw it its own
//! way.

use flinttrade_core::codes::UnknownCode;
use serde::{Deserialize, Serialize};

/// Declares a small code enum with `ALL`, `code` and `from_code`, matching
/// the codes in `flinttrade_core::codes`.
macro_rules! view_codes {
    (
        $(#[$meta:meta])*
        $name:ident, $kind:literal {
            $( $(#[$vmeta:meta])* $variant:ident => $code:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum $name {
            $( $(#[$vmeta])* #[serde(rename = $code)] $variant ),+
        }

        impl $name {
            /// Every variant, in the order the picker shows them.
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            /// The stable code for this value, as saved in settings.
            #[must_use]
            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code),+ }
            }

            /// Parses a code exactly as [`Self::code`] writes it.
            ///
            /// # Errors
            ///
            /// [`UnknownCode`] when `code` is not one of [`Self::ALL`]'s codes.
            pub fn from_code(code: &str) -> Result<Self, UnknownCode> {
                match code {
                    $($code => Ok(Self::$variant),)+
                    _ => Err(UnknownCode { kind: $kind, value: code.to_owned() }),
                }
            }
        }
    };
}

view_codes! {
    /// The colour theme.
    ThemeId, "theme" {
        /// The first look: a deep teal page under smoked panes. The default.
        #[default]
        Matte => "matte",
        /// See-through panes and brighter rising and falling colours.
        Glass => "glass",
        /// A flat near-black page.
        Dark => "dark",
        /// Dark, with a glow in the top corner that takes the colour of the day's result.
        PnlBased => "pnl",
        /// Light page and white panes.
        Light => "light",
    }
}

view_codes! {
    /// The text size setting. Everything measured in text units scales with it.
    TextSize, "text_size" {
        /// 75%.
        Compact => "xs",
        /// 87.5%.
        Dense => "sm",
        /// 100%, the default.
        #[default]
        Standard => "base",
        /// 107.5%.
        Comfortable => "lg",
        /// 112.5%.
        Relaxed => "xl",
        /// 125%.
        Spacious => "2xl",
    }
}

view_codes! {
    /// A link colour. Widgets on the same colour follow the same instrument.
    LinkColour, "link_colour" {
        /// Blue.
        Blue => "blue",
        /// Orange.
        Orange => "orange",
        /// Purple.
        Purple => "purple",
        /// Green.
        Green => "green",
        /// Yellow.
        Yellow => "yellow",
        /// Not linked: the widget keeps its own instrument. The default.
        #[default]
        Unlinked => "none",
    }
}

view_codes! {
    /// The colours of a rise and a fall, a profit and a loss, a buy and a
    /// sell.
    MoveColours, "move_colours" {
        /// Green and red. The default.
        #[default]
        GreenRed => "green_red",
        /// Blue and orange, which most people who cannot tell green from
        /// red can tell apart.
        BlueOrange => "blue_orange",
    }
}

view_codes! {
    /// The typeface for interface text: labels, headings, menus and buttons.
    InterfaceFace, "interface_face" {
        /// Barlow, which the desk ships. The default.
        #[default]
        Barlow => "barlow",
        /// The operating system's own interface font.
        System => "system",
    }
}

view_codes! {
    /// The typeface for numbers: prices, quantities, the option chain,
    /// the order ticket and the chart's axes.
    NumbersFace, "numbers_face" {
        /// Barlow with digits of one width, the same face as the interface
        /// text. The default.
        #[default]
        Barlow => "barlow",
        /// Geist Mono, which the desk ships. Every digit has the same width,
        /// so columns of prices line up.
        GeistMono => "geist_mono",
        /// The operating system's own monospace font.
        SystemMono => "system_mono",
    }
}

impl InterfaceFace {
    /// The family to draw with, or `None` for the system's own font.
    #[must_use]
    pub const fn family(self) -> Option<&'static str> {
        match self {
            Self::Barlow => Some(type_faces::BARLOW),
            Self::System => None,
        }
    }
}

impl NumbersFace {
    /// The family to draw with, or `None` for the system's own monospace font.
    #[must_use]
    pub const fn family(self) -> Option<&'static str> {
        match self {
            Self::Barlow => Some(type_faces::BARLOW),
            Self::GeistMono => Some(type_faces::GEIST_MONO),
            Self::SystemMono => None,
        }
    }
}

impl TextSize {
    /// The scale in tenths of a per cent of the standard size (1000 is 100%).
    #[must_use]
    pub const fn per_mille(self) -> u16 {
        match self {
            Self::Compact => 750,
            Self::Dense => 875,
            Self::Standard => 1000,
            Self::Comfortable => 1075,
            Self::Relaxed => 1125,
            Self::Spacious => 1250,
        }
    }

    /// `px` scaled by this size, for a 16 px root size.
    #[must_use]
    pub fn scale(self, px: f32) -> f32 {
        px * f32::from(self.per_mille()) / 1000.0
    }
}

impl ThemeId {
    /// Whether the theme is drawn light on dark (`false` only for Light).
    #[must_use]
    pub const fn is_dark(self) -> bool {
        !matches!(self, Self::Light)
    }
}

/// An 8-bit colour with alpha.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgba {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
    /// Alpha, 255 for opaque.
    pub a: u8,
}

/// An opaque colour from `0xRRGGBB`.
#[must_use]
pub const fn rgb(hex: u32) -> Rgba {
    Rgba {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
        a: 0xff,
    }
}

/// A colour with alpha from `0xRRGGBBAA`.
#[must_use]
pub const fn rgba(hex: u32) -> Rgba {
    Rgba {
        r: (hex >> 24) as u8,
        g: (hex >> 16) as u8,
        b: (hex >> 8) as u8,
        a: hex as u8,
    }
}

impl Rgba {
    /// The colour as `#rrggbb`, or `#rrggbbaa` when it is not opaque.
    #[must_use]
    pub fn hex(self) -> String {
        if self.a == 0xff {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    /// Relative luminance as WCAG 2 defines it, ignoring alpha.
    #[must_use]
    pub fn luminance(self) -> f64 {
        fn channel(value: u8) -> f64 {
            let c = f64::from(value) / 255.0;
            if c <= 0.040_45 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// The WCAG 2 contrast ratio between two opaque colours.
    #[must_use]
    pub fn contrast(self, other: Self) -> f64 {
        let (a, b) = (self.luminance(), other.luminance());
        let (light, dark) = if a > b { (a, b) } else { (b, a) };
        (light + 0.05) / (dark + 0.05)
    }
}

/// One colour stop of a gradient: a colour at a position in thousandths of the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Stop {
    /// The colour.
    pub colour: Rgba,
    /// Where it sits, 0 at the start and 1000 at the end.
    pub at: u16,
}

/// How a surface is filled.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Paint {
    /// One colour.
    Solid {
        /// The colour.
        colour: Rgba,
    },
    /// A straight gradient at `angle` degrees, measured as CSS does (0 points up, 90 right).
    Linear {
        /// The direction in degrees.
        angle: u16,
        /// The stops, in order.
        stops: &'static [Stop],
    },
    /// The P&L theme's page: a veil that is clear in the top right corner and
    /// darkens to the page colour, laid over `under`.
    CornerGlow {
        /// The colour that shows through the clear corner.
        under: Rgba,
        /// The colour the veil reaches at its edge.
        edge: Rgba,
    },
}

impl Paint {
    /// The colour a client should use where it can only fill with one colour:
    /// the solid colour, a gradient's first stop, or the glow's edge.
    #[must_use]
    pub fn flat(self) -> Rgba {
        match self {
            Self::Solid { colour } => colour,
            Self::Linear { stops, .. } => stops.first().map_or(rgba(0), |stop| stop.colour),
            Self::CornerGlow { edge, .. } => edge,
        }
    }
}

const fn stop(colour: Rgba, at: u16) -> Stop {
    Stop { colour, at }
}

/// The colours of the price charts, which keep a palette of their own in each theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ChartPalette {
    /// The bars, the tool column and the axes.
    pub paper: Rgba,
    /// The plot's ground at the top.
    pub plot_top: Rgba,
    /// The plot's ground at the bottom.
    pub plot_bottom: Rgba,
    /// The gaps between the chart's pieces.
    pub band: Rgba,
    /// A control under the pointer.
    pub hover: Rgba,
    /// Thin separators.
    pub rule: Rgba,
    /// A chosen tool or switch.
    pub on: Rgba,
    /// Text on a chosen tool.
    pub on_ink: Rgba,
    /// Text.
    pub ink: Rgba,
    /// Axis labels.
    pub axis_ink: Rgba,
    /// Dimmed text.
    pub dim: Rgba,
    /// The grid.
    pub grid: Rgba,
    /// The crosshair.
    pub cross: Rgba,
    /// The wash behind the legend.
    pub veil: Rgba,
    /// A rising candle.
    pub up: Rgba,
    /// A falling candle.
    pub down: Rgba,
    /// The buy button.
    pub buy: Rgba,
    /// Text on the buy button.
    pub buy_ink: Rgba,
    /// The outline of the chosen pane.
    pub pick: Rgba,
    /// Small chips on the chart.
    pub chip: Rgba,
}

/// Every colour of one theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Palette {
    /// Which theme this is.
    pub theme: ThemeId,
    /// The page behind everything.
    pub page: Paint,
    /// A pane in the dock.
    pub pane: Paint,
    /// A divider between rows.
    pub divider: Paint,
    /// The plain ground the page falls back to.
    pub base: Rgba,
    /// A raised ground.
    pub base_2: Rgba,
    /// A ground raised further.
    pub base_3: Rgba,
    /// Solid panels such as the widgets panel.
    pub surface: Rgba,
    /// The opposite of the ground, for inverted chips.
    pub inverse: Rgba,
    /// Main text.
    pub ink: Rgba,
    /// Secondary text.
    pub ink_2: Rgba,
    /// Faint text.
    pub ink_3: Rgba,
    /// Text on [`Self::inverse`].
    pub ink_inverse: Rgba,
    /// A warning in text.
    pub ink_warn: Rgba,
    /// A price that rose, and profit.
    pub up: Rgba,
    /// A price that fell, and loss.
    pub down: Rgba,
    /// The accent, for the main action.
    pub accent: Rgba,
    /// The accent under the pointer.
    pub accent_hover: Rgba,
    /// The second accent.
    pub accent_2: Rgba,
    /// Hairlines.
    pub line: Rgba,
    /// Strong lines, such as a focused field.
    pub line_strong: Rgba,
    /// Soft lines.
    pub line_soft: Rgba,
    /// The border of a chosen item.
    pub border_accent: Rgba,
    /// The border of a surface.
    pub border_surface: Rgba,
    /// Menus and pop-ups.
    pub popup: Rgba,
    /// Cards.
    pub card: Rgba,
    /// Panels.
    pub panel: Rgba,
    /// A soft wash behind a rise.
    pub up_soft: Rgba,
    /// A soft wash behind a fall.
    pub down_soft: Rgba,
    /// A soft wash of the accent.
    pub accent_soft: Rgba,
    /// A row under the pointer.
    pub row_hover: Rgba,
    /// A tab at rest.
    pub tab_idle: Rgba,
    /// A tab under the pointer.
    pub tab_hover: Rgba,
    /// The chosen tab.
    pub tab_active: Rgba,
    /// A pill at rest.
    pub pill: Rgba,
    /// A pill under the pointer.
    pub pill_hover: Rgba,
    /// The veil behind a dialog.
    pub overlay: Rgba,
    /// The link colours, in [`LinkColour::ALL`]'s order.
    pub links: [Rgba; 6],
    /// The price charts' colours.
    pub chart: ChartPalette,
}

impl Palette {
    /// The colour for a link colour.
    #[must_use]
    pub const fn link(&self, link: LinkColour) -> Rgba {
        self.links[link as usize]
    }
}

/// How every window of the desk looks while Practice is in effect: a frame
/// round the window, a band across its top that says Practice, and a tint
/// on the top bar. The colour is a violet no other part of any theme uses
/// for meaning (not a rise, a fall, the accent, a warning or a link colour),
/// so a Practice window is never taken for Live. Live has no look of its
/// own: [`mode_look`] gives none for it, and the theme stays as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PracticeLook {
    /// The frame round the window, and the band's edge.
    pub frame: Rgba,
    /// The band's ground.
    pub band: Rgba,
    /// The band's words.
    pub band_ink: Rgba,
    /// A wash of the frame colour laid over the top bar.
    pub bar_tint: Rgba,
}

/// The Practice look in `theme`.
#[must_use]
pub const fn practice_look(theme: ThemeId) -> PracticeLook {
    if theme.is_dark() {
        PracticeLook {
            frame: rgb(0x8f7dff),
            band: rgb(0x34297f),
            band_ink: rgb(0xf3f0ff),
            bar_tint: rgba(0x8f7dff33),
        }
    } else {
        PracticeLook {
            frame: rgb(0x3f37c9),
            band: rgb(0x3f37c9),
            band_ink: rgb(0xffffff),
            bar_tint: rgba(0x3f37c924),
        }
    }
}

/// The look a window takes in `mode`: the Practice look in Practice, and
/// none with no mode or in Live, which keep the theme's own look.
#[must_use]
pub fn mode_look(
    mode: Option<flinttrade_core::codes::Mode>,
    theme: ThemeId,
) -> Option<PracticeLook> {
    (mode == Some(flinttrade_core::codes::Mode::Practice)).then(|| practice_look(theme))
}

/// The day's result, which tints the P&L theme's page. The other themes ignore it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DayResult {
    /// No trades yet, or flat.
    #[default]
    None,
    /// In profit.
    Profit,
    /// In loss.
    Loss,
}

const DARK_LINKS: [Rgba; 6] = [
    rgb(0x00fff7),
    rgb(0xff845b),
    rgb(0xd260ff),
    rgb(0xa5ffbe),
    rgb(0xf6ff96),
    rgb(0xbfbfbf),
];

const LIGHT_LINKS: [Rgba; 6] = [
    rgb(0x00b3ad),
    rgb(0xe65c2a),
    rgb(0xa64dce),
    rgb(0x42c96a),
    rgb(0xd4c73d),
    rgb(0x737373),
];

const MATTE_CHART: ChartPalette = ChartPalette {
    paper: rgb(0x1a2022),
    plot_top: rgb(0x1e3238),
    plot_bottom: rgb(0x162328),
    band: rgb(0x313e42),
    hover: rgb(0x313e42),
    rule: rgb(0x5b6682),
    on: rgb(0x4f5c79),
    on_ink: rgb(0xffffff),
    ink: rgb(0xd1d9dd),
    axis_ink: rgb(0xbac5cb),
    dim: rgb(0x757c7f),
    grid: rgba(0xf2f5f60f),
    cross: rgb(0x758696),
    veil: rgba(0x1e323880),
    up: rgb(0xa6da74),
    down: rgb(0xfe5659),
    buy: rgb(0xa6da74),
    buy_ink: rgb(0x353839),
    pick: rgb(0x143eb2),
    chip: rgb(0x2a3338),
};

const GLASS_CHART: ChartPalette = ChartPalette {
    plot_top: rgb(0x1a2022),
    plot_bottom: rgb(0x1a2022),
    grid: rgb(0x262c2e),
    veil: rgba(0x1a202280),
    up: rgb(0x8be51d),
    down: rgb(0xf73030),
    ..MATTE_CHART
};

const NEUTRAL_CHART: ChartPalette = ChartPalette {
    paper: rgb(0x141617),
    plot_top: rgb(0x141617),
    plot_bottom: rgb(0x141617),
    band: rgb(0x383839),
    hover: rgb(0x383839),
    rule: rgb(0x515152),
    on: rgb(0x444445),
    ink: rgb(0xced1d2),
    axis_ink: rgb(0xb5b7b8),
    grid: rgb(0x202223),
    veil: rgba(0x14161780),
    chip: rgb(0x2c2d2e),
    ..MATTE_CHART
};

const LIGHT_CHART: ChartPalette = ChartPalette {
    paper: rgb(0xffffff),
    plot_top: rgb(0xffffff),
    plot_bottom: rgb(0xffffff),
    band: rgb(0xdddee1),
    hover: rgb(0xeeeff0),
    rule: rgb(0xdddee1),
    on: rgb(0xdddee1),
    on_ink: rgb(0x323338),
    ink: rgb(0x323338),
    axis_ink: rgb(0x323338),
    dim: rgb(0xa9abb0),
    grid: rgb(0xf3f3f3),
    cross: rgb(0x9598a1),
    veil: rgba(0xffffff80),
    up: rgb(0x29af63),
    down: rgb(0xfe5659),
    buy: rgb(0x29af63),
    buy_ink: rgb(0xf2f5f7),
    pick: rgb(0x4d7cff),
    chip: rgb(0xeeeff0),
};

const MATTE: Palette = Palette {
    theme: ThemeId::Matte,
    page: Paint::Linear {
        angle: 107,
        stops: &[stop(rgb(0x1e3237), 0), stop(rgb(0x060809), 800)],
    },
    pane: Paint::Linear {
        angle: 104,
        stops: &[stop(rgba(0x15181980), 9), stop(rgba(0x00000080), 991)],
    },
    divider: Paint::Linear {
        angle: 90,
        stops: &[stop(rgba(0xffffff0f), 600), stop(rgba(0xffffff00), 1000)],
    },
    base: rgb(0x060809),
    base_2: rgb(0x1b1b1b),
    base_3: rgb(0x252525),
    surface: rgb(0x121212),
    inverse: rgb(0xf2f5f7),
    ink: rgb(0xf2f5f7),
    ink_2: rgb(0x989ea0),
    ink_3: rgb(0x696e70),
    ink_inverse: rgb(0x121212),
    ink_warn: rgb(0xe7a71e),
    up: rgb(0xa6da74),
    down: rgb(0xfe5659),
    accent: rgb(0x04b488),
    accent_hover: rgb(0x00a87d),
    accent_2: rgb(0x617bff),
    line: rgba(0xffffff15),
    line_strong: rgb(0x6a7072),
    line_soft: rgb(0x383838),
    border_accent: rgb(0xb7bcc4),
    border_surface: rgb(0x6a7072),
    popup: rgba(0xffffff12),
    card: rgba(0xffffff12),
    panel: rgb(0x121212),
    up_soft: rgb(0x0f251d),
    down_soft: rgb(0x35110e),
    accent_soft: rgb(0x161d3a),
    row_hover: rgba(0x06080966),
    tab_idle: rgba(0xffffff14),
    tab_hover: rgba(0xffffff1f),
    tab_active: rgb(0x000000),
    pill: rgba(0xffffff1a),
    pill_hover: rgba(0xffffff26),
    overlay: rgba(0x060909b3),
    links: DARK_LINKS,
    chart: MATTE_CHART,
};

const SMOKED_PANE: Paint = Paint::Linear {
    angle: 180,
    stops: &[stop(rgba(0x9f9f9f1a), 0), stop(rgba(0x39393933), 1000)],
};

const GLASS: Palette = Palette {
    theme: ThemeId::Glass,
    page: Paint::Linear {
        angle: 180,
        stops: &[
            stop(rgb(0x1e3237), 4),
            stop(rgb(0x132023), 144),
            stop(rgb(0x070b0c), 390),
            stop(rgb(0x050809), 1000),
        ],
    },
    pane: SMOKED_PANE,
    divider: Paint::Linear {
        angle: 90,
        stops: &[stop(rgba(0xffffff33), 0), stop(rgba(0xffffff0d), 500)],
    },
    panel: rgba(0xffffff12),
    up: rgb(0x8be51d),
    down: rgb(0xf73030),
    chart: GLASS_CHART,
    ..MATTE
};

const DARK: Palette = Palette {
    theme: ThemeId::Dark,
    page: Paint::Solid {
        colour: rgb(0x060809),
    },
    pane: SMOKED_PANE,
    divider: Paint::Linear {
        angle: 90,
        stops: &[stop(rgba(0xffffff0d), 0), stop(rgba(0xffffff0d), 500)],
    },
    border_surface: rgb(0x000c11),
    base_2: rgb(0x1e2224),
    base_3: rgb(0x2b2e2f),
    chart: NEUTRAL_CHART,
    ..MATTE
};

const PNL_BASED: Palette = Palette {
    theme: ThemeId::PnlBased,
    page: Paint::CornerGlow {
        under: rgb(0x353535),
        edge: rgb(0x060809),
    },
    chart: NEUTRAL_CHART,
    ..MATTE
};

const LIGHT: Palette = Palette {
    theme: ThemeId::Light,
    page: Paint::Solid {
        colour: rgb(0xe9eef0),
    },
    pane: Paint::Solid {
        colour: rgb(0xffffff),
    },
    divider: Paint::Linear {
        angle: 90,
        stops: &[stop(rgb(0xf0f0f0), 0), stop(rgb(0xf0f0f0), 500)],
    },
    base: rgb(0xe9eef0),
    base_2: rgb(0xffffff),
    base_3: rgb(0xffffff),
    surface: rgb(0xf7f7f7),
    inverse: rgb(0x121212),
    ink: rgb(0x353839),
    ink_2: rgb(0x7f8283),
    ink_3: rgb(0x898c8e),
    ink_inverse: rgb(0xffffff),
    ink_warn: rgb(0x9a6700),
    up: rgb(0x15803d),
    down: rgb(0xd32f34),
    line: rgb(0xe7e8e9),
    line_soft: rgb(0xe4e4e4),
    border_accent: rgb(0x79b0c5),
    popup: rgb(0xf7f7f7),
    card: rgb(0xf7f7f7),
    panel: rgb(0xf7f7f7),
    up_soft: rgb(0xe3f4ea),
    down_soft: rgb(0xfde6e6),
    accent_soft: rgb(0xe6ebff),
    row_hover: rgba(0xe9eef066),
    tab_idle: rgba(0x0000000a),
    tab_hover: rgba(0x00000014),
    tab_active: rgb(0xffffff),
    pill: rgb(0xe9eef0),
    pill_hover: rgba(0x1212121a),
    links: LIGHT_LINKS,
    chart: LIGHT_CHART,
    ..MATTE
};

/// The palette for `theme`. `day` tints the P&L theme and is ignored by the rest.
#[must_use]
pub const fn palette(theme: ThemeId, day: DayResult) -> Palette {
    match theme {
        ThemeId::Matte => MATTE,
        ThemeId::Glass => GLASS,
        ThemeId::Dark => DARK,
        ThemeId::Light => LIGHT,
        ThemeId::PnlBased => {
            let under = match day {
                DayResult::None => rgb(0x353535),
                DayResult::Profit => rgb(0x2f4134),
                DayResult::Loss => rgb(0x412628),
            };
            Palette {
                page: Paint::CornerGlow {
                    under,
                    edge: rgb(0x060809),
                },
                ..PNL_BASED
            }
        }
    }
}

/// The palette for `theme` with a rise and a fall in `moves`.
#[must_use]
pub const fn palette_in(theme: ThemeId, day: DayResult, moves: MoveColours) -> Palette {
    let mut p = palette(theme, day);
    if matches!(moves, MoveColours::GreenRed) {
        return p;
    }
    let (up, down);
    if theme.is_dark() {
        (up, down) = (rgb(0x6cb6ff), rgb(0xff9340));
        (p.up_soft, p.down_soft) = (rgb(0x0e2036), rgb(0x36200d));
        p.chart.buy_ink = rgb(0x10202e);
    } else {
        (up, down) = (rgb(0x1b62c4), rgb(0xb04a06));
        (p.up_soft, p.down_soft) = (rgb(0xe3edfb), rgb(0xfdecdd));
        p.chart.buy_ink = rgb(0xffffff);
    }
    (p.up, p.down) = (up, down);
    (p.chart.up, p.chart.down, p.chart.buy) = (up, down, up);
    if let (ThemeId::PnlBased, DayResult::Profit | DayResult::Loss) = (theme, day) {
        p.page = Paint::CornerGlow {
            under: match day {
                DayResult::Loss => rgb(0x47311f),
                _ => rgb(0x26374a),
            },
            edge: rgb(0x060809),
        };
    }
    p
}

/// The three typefaces, each with the families to fall back to.
///
/// All three are under the SIL Open Font License, so the app can ship them.
pub mod type_faces {
    /// Barlow's family name, as its font files name it.
    pub const BARLOW: &str = "Barlow";
    /// Geist Mono's family name, as its font files name it.
    pub const GEIST_MONO: &str = "Geist Mono";

    /// Body text: labels, tables and menus.
    pub const BODY: &[&str] = &[BARLOW, "Roboto Flex"];
    /// Large figures: prices, the clock and headings.
    pub const DISPLAY: &[&str] = &["Roboto Flex", BARLOW];
    /// Codes and anything that must line up character by character.
    pub const MONO: &[&str] = &[GEIST_MONO];

    /// Regular body weight.
    pub const WEIGHT_NORMAL: u16 = 435;
    /// Medium body weight.
    pub const WEIGHT_MEDIUM: u16 = 535;
    /// Semibold.
    pub const WEIGHT_SEMIBOLD: u16 = 600;
    /// Bold, kept for the few bold figures.
    pub const WEIGHT_BOLD: u16 = 700;
}

/// Corner radii in pixels at the standard text size.
pub mod radius {
    /// Small: chips and inputs.
    pub const SM: f32 = 4.0;
    /// Medium: buttons.
    pub const MD: f32 = 6.0;
    /// Large: panes.
    pub const LG: f32 = 8.0;
    /// Extra large: dialogs.
    pub const XL: f32 = 12.0;
    /// The largest: the widgets panel.
    pub const XXL: f32 = 16.0;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip<T: Copy + PartialEq + std::fmt::Debug>(
        all: &[T],
        code: fn(T) -> &'static str,
        parse: fn(&str) -> Result<T, UnknownCode>,
    ) {
        for &value in all {
            assert_eq!(parse(code(value)), Ok(value));
        }
        assert!(parse("nope").is_err());
    }

    #[test]
    fn codes_round_trip() {
        round_trip(ThemeId::ALL, ThemeId::code, ThemeId::from_code);
        round_trip(TextSize::ALL, TextSize::code, TextSize::from_code);
        round_trip(LinkColour::ALL, LinkColour::code, LinkColour::from_code);
        round_trip(
            InterfaceFace::ALL,
            InterfaceFace::code,
            InterfaceFace::from_code,
        );
        round_trip(NumbersFace::ALL, NumbersFace::code, NumbersFace::from_code);
    }

    #[test]
    fn the_shipped_faces_are_the_defaults() {
        assert_eq!(InterfaceFace::default(), InterfaceFace::Barlow);
        assert_eq!(NumbersFace::default(), NumbersFace::Barlow);
        assert_eq!(NumbersFace::Barlow.family(), Some("Barlow"));
        assert_eq!(InterfaceFace::Barlow.family(), Some("Barlow"));
        assert_eq!(InterfaceFace::System.family(), None);
        assert_eq!(NumbersFace::GeistMono.family(), Some("Geist Mono"));
        assert_eq!(NumbersFace::SystemMono.family(), None);
        // The fallback lists start with the faces the desk ships.
        assert_eq!(type_faces::BODY[0], type_faces::BARLOW);
        assert_eq!(type_faces::MONO[0], type_faces::GEIST_MONO);
        assert_eq!(InterfaceFace::Barlow.code(), "barlow");
        assert_eq!(NumbersFace::SystemMono.code(), "system_mono");
    }

    #[test]
    fn hex_reads_both_forms() {
        assert_eq!(
            rgb(0x060809),
            Rgba {
                r: 6,
                g: 8,
                b: 9,
                a: 255
            }
        );
        assert_eq!(
            rgba(0xffffff15),
            Rgba {
                r: 255,
                g: 255,
                b: 255,
                a: 0x15
            }
        );
        assert_eq!(rgb(0x04b488).hex(), "#04b488");
        assert_eq!(rgba(0x060909b3).hex(), "#060909b3");
    }

    #[test]
    fn every_theme_is_its_own() {
        for &theme in ThemeId::ALL {
            assert_eq!(palette(theme, DayResult::None).theme, theme);
        }
        let all: Vec<Palette> = ThemeId::ALL
            .iter()
            .map(|&theme| palette(theme, DayResult::None))
            .collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a, b);
            }
        }
    }

    #[test]
    fn only_light_is_light() {
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::None);
            assert_eq!(
                theme.is_dark(),
                p.ink.luminance() > p.base.luminance(),
                "{theme:?}"
            );
        }
    }

    #[test]
    fn main_text_is_readable_on_every_ground() {
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::None);
            for ground in [p.base, p.surface, p.page.flat()] {
                let ratio = p.ink.contrast(ground);
                assert!(
                    ratio >= 7.0,
                    "{theme:?}: ink on {} is {ratio:.2}",
                    ground.hex()
                );
            }
            let ratio = p.chart.ink.contrast(p.chart.paper);
            assert!(ratio >= 7.0, "{theme:?}: chart ink is {ratio:.2}");
        }
    }

    // WCAG asks 3:1 for coloured shapes. Every theme's rise and fall clear it.
    // Light's price chart keeps a brighter pair for its candles, which falls
    // short: rise #29af63 is 2.4:1 on the page and 2.8:1 on the chart's white,
    // fall #fe5659 2.7:1 and 3.1:1. docs/RUST.md says so.
    #[test]
    fn rises_and_falls_stand_apart_from_the_ground() {
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::None);
            let candles = if theme.is_dark() { 3.0 } else { 2.4 };
            for (colour, floor) in [
                (p.up, 3.0),
                (p.down, 3.0),
                (p.chart.up, candles),
                (p.chart.down, candles),
            ] {
                assert!(
                    colour.contrast(p.base) >= floor,
                    "{theme:?}: {}",
                    colour.hex()
                );
            }
            assert_ne!(p.up, p.down);
        }
    }

    #[test]
    fn the_pnl_page_follows_the_day() {
        let glow = |day| match palette(ThemeId::PnlBased, day).page {
            Paint::CornerGlow { under, .. } => under,
            other => panic!("{other:?}"),
        };
        assert_eq!(glow(DayResult::None), rgb(0x353535));
        assert_eq!(glow(DayResult::Profit), rgb(0x2f4134));
        assert_eq!(glow(DayResult::Loss), rgb(0x412628));
        assert_eq!(
            palette(ThemeId::Matte, DayResult::Loss),
            palette(ThemeId::Matte, DayResult::None)
        );
    }

    #[test]
    fn link_colours_are_distinct_in_every_theme() {
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::None);
            for (i, &a) in LinkColour::ALL.iter().enumerate() {
                for &b in &LinkColour::ALL[i + 1..] {
                    assert_ne!(p.link(a), p.link(b), "{theme:?}");
                }
            }
        }
    }

    /// Where `colour` sits on the colour wheel, in degrees.
    fn hue(colour: Rgba) -> f64 {
        let (r, g, b) = (
            f64::from(colour.r) / 255.0,
            f64::from(colour.g) / 255.0,
            f64::from(colour.b) / 255.0,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let span = max - min;
        if span == 0.0 {
            return 0.0;
        }
        let h = if max == r {
            ((g - b) / span).rem_euclid(6.0)
        } else if max == g {
            (b - r) / span + 2.0
        } else {
            (r - g) / span + 4.0
        };
        h * 60.0
    }

    fn hue_gap(a: Rgba, b: Rgba) -> f64 {
        let d = (hue(a) - hue(b)).abs();
        d.min(360.0 - d)
    }

    #[test]
    fn practice_stands_apart_in_every_theme() {
        use flinttrade_core::codes::Mode;
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::None);
            let look = practice_look(theme);
            // Only Practice takes it; Live and no mode keep the theme.
            assert_eq!(mode_look(Some(Mode::Practice), theme), Some(look));
            assert_eq!(mode_look(Some(Mode::Live), theme), None);
            assert_eq!(mode_look(None, theme), None);
            // The band's words are easy to read, the frame stands off the
            // ground, and the tint is a wash, not a fill.
            let ratio = look.band_ink.contrast(look.band);
            assert!(ratio >= 7.0, "{theme:?}: band words {ratio:.2}");
            for ground in [p.base, p.surface, p.page.flat()] {
                let ratio = look.frame.contrast(ground);
                assert!(
                    ratio >= 3.0,
                    "{theme:?}: frame on {} {ratio:.2}",
                    ground.hex()
                );
            }
            assert!(look.bar_tint.a > 0 && look.bar_tint.a < 0x40);
            // A colour of its own: far on the wheel from a rise, a fall, the
            // accent, a warning and every link colour.
            let mut others = vec![p.up, p.down, p.accent, p.ink_warn, p.chart.up, p.chart.down];
            others.extend(
                LinkColour::ALL
                    .iter()
                    .filter(|&&l| l != LinkColour::Unlinked)
                    .map(|&l| p.link(l)),
            );
            for other in others {
                let gap = hue_gap(look.frame, other);
                assert!(
                    gap >= 30.0,
                    "{theme:?}: {} near {} ({gap:.0})",
                    look.frame.hex(),
                    other.hex()
                );
            }
        }
        // Dark themes share one look, as Light has its own.
        assert_eq!(practice_look(ThemeId::Matte), practice_look(ThemeId::Dark));
        assert_ne!(practice_look(ThemeId::Matte), practice_look(ThemeId::Light));
    }

    #[test]
    fn blue_and_orange_change_only_the_moves_and_stay_readable() {
        for &theme in ThemeId::ALL {
            let day = DayResult::None;
            let usual = palette(theme, day);
            assert_eq!(palette_in(theme, day, MoveColours::GreenRed), usual);
            let p = palette_in(theme, day, MoveColours::BlueOrange);
            assert_ne!(p.up, usual.up);
            assert_ne!(p.down, usual.down);
            assert_eq!(
                (p.base, p.ink, p.accent),
                (usual.base, usual.ink, usual.accent)
            );
            assert_eq!(
                (p.chart.up, p.chart.down, p.chart.buy),
                (p.up, p.down, p.up)
            );
            for ink in [p.up, p.down] {
                let grounds = [p.base, p.panel, p.chart.plot_top];
                // A see-through ground lies over the base, which is checked.
                for ground in grounds.into_iter().filter(|ground| ground.a == 255) {
                    assert!(
                        ink.contrast(ground) >= 4.5,
                        "{theme:?}: {} on {}",
                        ink.hex(),
                        ground.hex()
                    );
                }
            }
            // A blue and an orange: one has more blue, the other more red.
            assert!(p.up.b > p.up.r && p.down.r > p.down.b);
        }
        let loss = palette_in(ThemeId::PnlBased, DayResult::Loss, MoveColours::BlueOrange);
        assert_ne!(loss.page, palette(ThemeId::PnlBased, DayResult::Loss).page);
    }

    #[test]
    fn text_sizes_scale_in_order() {
        assert_eq!(TextSize::default().scale(16.0), 16.0);
        assert_eq!(TextSize::Compact.scale(16.0), 12.0);
        assert_eq!(TextSize::Spacious.scale(16.0), 20.0);
        let scales: Vec<u16> = TextSize::ALL.iter().map(|size| size.per_mille()).collect();
        assert!(scales.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn gradient_stops_run_forwards() {
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::Profit);
            for paint in [p.page, p.pane, p.divider] {
                if let Paint::Linear { stops, angle } = paint {
                    assert!(angle < 360);
                    assert!(!stops.is_empty());
                    assert!(stops.windows(2).all(|pair| pair[0].at <= pair[1].at));
                    assert!(stops.iter().all(|stop| stop.at <= 1000));
                }
            }
        }
    }

    #[test]
    fn palettes_serialise_with_codes() {
        let json = serde_json::to_value(palette(ThemeId::PnlBased, DayResult::Loss)).unwrap();
        assert_eq!(json["theme"], "pnl");
        assert_eq!(json["page"]["kind"], "corner_glow");
    }
}
