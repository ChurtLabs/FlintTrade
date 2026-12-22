//! The chart colours, taken from the theme's chart palette, and the
//! candles a chart draws.
//!
//! The candle chart itself is drawn by an NSH screen now
//! (`flinttrade_screens::tracking::candles`, its zoom, pan and drawings in
//! `flinttrade_desk_core::chart_view`), as are the options widgets'
//! plots; the journal window's plots still paint with these colours and
//! round their prices with [`decimal`].

use flinttrade_view::theme::ChartPalette;
use gpui_kit::Hsla;

use crate::colour::hsla;

// The candles and the price as a decimal hold no GPUI, so they live in the
// desk's core; the chart reads them from there.
pub use flinttrade_desk_core::candles::{Candle, PRICE_PLACES, Series, decimal};

/// The chart's colours, taken from the theme's chart palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChartColours {
    /// The plot's ground at the top.
    pub plot_top: Hsla,
    /// The plot's ground at the bottom.
    pub plot_bottom: Hsla,
    /// The axes' ground.
    pub paper: Hsla,
    /// A rising candle.
    pub up: Hsla,
    /// A falling candle.
    pub down: Hsla,
    /// The grid.
    pub grid: Hsla,
    /// Axis labels.
    pub axis: Hsla,
    /// The crosshair.
    pub cross: Hsla,
    /// Text and drawings.
    pub ink: Hsla,
    /// Dimmed text.
    pub dim: Hsla,
    /// The ground of a price tag.
    pub chip: Hsla,
}

impl ChartColours {
    /// The chart colours of a theme.
    #[must_use]
    pub fn from_palette(p: &ChartPalette) -> Self {
        Self {
            plot_top: hsla(p.plot_top),
            plot_bottom: hsla(p.plot_bottom),
            paper: hsla(p.paper),
            up: hsla(p.up),
            down: hsla(p.down),
            grid: hsla(p.grid),
            axis: hsla(p.axis_ink),
            cross: hsla(p.cross),
            ink: hsla(p.ink),
            dim: hsla(p.dim),
            chip: hsla(p.chip),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::Decimal;
    use flinttrade_view::theme::{DayResult, ThemeId, palette};

    #[::core::prelude::v1::test]
    fn chart_colours_come_from_the_theme() {
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::None).chart;
            let c = ChartColours::from_palette(&p);
            assert_eq!(c.up, hsla(p.up));
            assert_eq!(c.down, hsla(p.down));
            assert_eq!(c.grid, hsla(p.grid));
            assert_ne!(c.up, c.down);
        }
    }

    #[::core::prelude::v1::test]
    fn prices_round_to_two_places() {
        assert_eq!(decimal(0.1 + 0.2), Decimal::new(30, 2));
    }
}
