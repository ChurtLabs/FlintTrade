//! From the view crate's theme data to what GPUI paints with.
//!
//! The view crate keeps colours as 8-bit RGBA and gradients as data. These
//! helpers are the only place the desk turns them into GPUI values, so no
//! widget names a colour of its own.

use flinttrade_view::theme::{Paint, Rgba};
use gpui_kit::{Background, Hsla, linear_color_stop, linear_gradient, solid_background};

/// The GPUI colour for a theme colour.
#[must_use]
pub fn hsla(colour: Rgba) -> Hsla {
    gpui_kit::Rgba {
        r: f32::from(colour.r) / 255.0,
        g: f32::from(colour.g) / 255.0,
        b: f32::from(colour.b) / 255.0,
        a: f32::from(colour.a) / 255.0,
    }
    .into()
}

/// One end of a two-stop gradient: a colour and where it sits, 0 to 1.
pub type End = (Rgba, f32);

/// How a [`Paint`] is drawn with GPUI's two-stop gradients.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Fill {
    /// One colour.
    Solid(Rgba),
    /// A gradient at `angle` degrees (0 points up, 90 right, as CSS) between two ends.
    Linear {
        /// The direction in degrees.
        angle: f32,
        /// Where the gradient starts.
        from: End,
        /// Where it ends.
        to: End,
    },
}

/// The P&L theme's glow runs from the top-right corner towards the bottom left.
const CORNER_GLOW_ANGLE: f32 = 225.0;

/// How to draw `paint`. GPUI draws two stops, so a longer gradient keeps its
/// first and last stop; the P&L glow becomes a gradient from its corner.
#[must_use]
pub fn fill(paint: Paint) -> Fill {
    match paint {
        Paint::Solid { colour } => Fill::Solid(colour),
        Paint::Linear { angle, stops } => match (stops.first(), stops.last()) {
            (Some(first), Some(last)) if stops.len() > 1 => Fill::Linear {
                angle: f32::from(angle),
                from: (first.colour, f32::from(first.at) / 1000.0),
                to: (last.colour, f32::from(last.at) / 1000.0),
            },
            _ => Fill::Solid(paint.flat()),
        },
        Paint::CornerGlow { under, edge } => Fill::Linear {
            angle: CORNER_GLOW_ANGLE,
            from: (under, 0.0),
            to: (edge, 0.7),
        },
    }
}

/// The GPUI background for `paint`.
#[must_use]
pub fn background(paint: Paint) -> Background {
    match fill(paint) {
        Fill::Solid(colour) => solid_background(hsla(colour)),
        Fill::Linear { angle, from, to } => linear_gradient(
            angle,
            linear_color_stop(hsla(from.0), from.1),
            linear_color_stop(hsla(to.0), to.1),
        ),
    }
}

/// Whichever of `light` and `dark` reads better on `ground`, by WCAG contrast.
#[must_use]
pub fn readable_on(ground: Rgba, light: Rgba, dark: Rgba) -> Rgba {
    if light.contrast(ground) >= dark.contrast(ground) {
        light
    } else {
        dark
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::theme::{DayResult, ThemeId, palette, rgb, rgba};

    #[::core::prelude::v1::test]
    fn colours_keep_their_channels() {
        let c = gpui_kit::Rgba::from(hsla(rgb(0x04b488)));
        assert!((c.r - 4.0 / 255.0).abs() < 1e-3);
        assert!((c.g - 180.0 / 255.0).abs() < 1e-3);
        assert!((c.b - 136.0 / 255.0).abs() < 1e-3);
        assert!((c.a - 1.0).abs() < 1e-6);
        assert!((hsla(rgba(0xffffff15)).a - 0x15 as f32 / 255.0).abs() < 1e-6);
    }

    #[::core::prelude::v1::test]
    fn every_theme_page_becomes_a_fill() {
        for &theme in ThemeId::ALL {
            let p = palette(theme, DayResult::Profit);
            match (p.page, fill(p.page)) {
                (Paint::Solid { colour }, Fill::Solid(c)) => assert_eq!(colour, c),
                (Paint::Linear { stops, angle }, Fill::Linear { angle: a, from, to }) => {
                    assert_eq!(f32::from(angle), a);
                    assert_eq!(from.0, stops[0].colour);
                    assert_eq!(to.0, stops[stops.len() - 1].colour);
                    assert!(from.1 <= to.1 && to.1 <= 1.0);
                }
                (Paint::CornerGlow { under, edge }, Fill::Linear { from, to, .. }) => {
                    assert_eq!((from.0, to.0), (under, edge));
                }
                (paint, other) => panic!("{theme:?}: {paint:?} became {other:?}"),
            }
        }
    }

    #[::core::prelude::v1::test]
    fn readable_text_is_picked_by_contrast() {
        let (light, dark) = (rgb(0xf2f5f7), rgb(0x121212));
        assert_eq!(readable_on(rgb(0x04b488), light, dark), dark);
        assert_eq!(readable_on(rgb(0x060809), light, dark), light);
    }
}
