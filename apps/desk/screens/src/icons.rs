//! The desk's icons: simple line drawings of our own on a 24-point grid,
//! kept as SVG markup so NSH ([`icon`]) and the GPUI desk
//! ([`Glyph::markup`]) draw the same ones.
//!
//! Every line is drawn in the colour of the text around it. An icon that
//! stands alone on a button gets its name from the button, never from here.

use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;

/// Declares the icons: each one's name and the shapes it is drawn with.
macro_rules! glyphs {
    ($($(#[$doc:meta])* $name:ident => $shapes:literal,)+) => {
        /// An icon.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Glyph {
            $($(#[$doc])* $name,)+
        }

        impl Glyph {
            /// Every icon.
            pub const ALL: &[Self] = &[$(Self::$name,)+];

            /// The icon as SVG markup, its lines in `currentColor`.
            #[must_use]
            pub const fn markup(self) -> &'static str {
                match self {
                    $(Self::$name => concat!(
                        r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" "#,
                        r#"viewBox="0 0 24 24" fill="none" stroke="currentColor" "#,
                        r#"stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#,
                        $shapes,
                        "</svg>",
                    ),)+
                }
            }
        }
    };
}

glyphs! {
    /// A plus: adds something.
    Plus => r#"<path d="M12 5v14M5 12h14"/>"#,
    /// A minus: one fewer.
    Minus => r#"<path d="M5 12h14"/>"#,
    /// A cross: closes something.
    Close => r#"<path d="M6 6l12 12M18 6L6 18"/>"#,
    /// A tick.
    Check => r#"<path d="M5 12.5l4.5 4.5L19 7.5"/>"#,
    /// An arrow up: sends what was written.
    Send => r#"<path d="M12 19V5.5M6 11.5l6-6 6 6"/>"#,
    /// A triangle: starts.
    Play => r#"<path d="M8 5.5l10.5 6.5L8 18.5z"/>"#,
    /// Two bars: pauses.
    Pause => r#"<path d="M9 6v12M15 6v12" stroke-width="2.4"/>"#,
    /// A square: back to the start.
    Stop => r#"<rect x="6.5" y="6.5" width="11" height="11" rx="2.5"/>"#,
    /// A triangle against a bar: on to the next.
    Skip => r#"<path d="M6.5 6l8.5 6-8.5 6zM18 6v12"/>"#,
    /// A small arrowhead down: a list opens below.
    Down => r#"<path d="M7 10l5 5 5-5"/>"#,
    /// Arrowheads up and down: changes one step at a time.
    UpDown => r#"<path d="M8 9.5l4-4 4 4M8 14.5l4 4 4-4"/>"#,
    /// A tick: done, or chosen.
    Tick => r#"<path d="M6 12.5l4 4 8-9"/>"#,
    /// Three dots: more to choose from.
    More => r#"<path d="M5.5 12h.01M12 12h.01M18.5 12h.01" stroke-width="2.6"/>"#,
    /// Two corners apart: makes a pane fill the window.
    Expand => r#"<path d="M14 5h5v5M10 19H5v-5"/>"#,
    /// Two halves either side of a dot: widgets that follow each other.
    Linked => r#"<path d="M9 6.5L3.5 12 9 17.5M15 6.5l5.5 5.5-5.5 5.5"/><path d="M12 9.2l2.8 2.8-2.8 2.8L9.2 12z" fill="currentColor"/>"#,
    /// A looking glass.
    Search => r#"<circle cx="11" cy="11" r="6"/><path d="M15.5 15.5L20 20"/>"#,
    /// An i in a ring: what a figure means and where it comes from.
    Info => r#"<circle cx="12" cy="12" r="8.5"/><path d="M12 11v5M12 8h.01"/>"#,
    /// A triangle with a mark: something needs attention.
    Warning => r#"<path d="M12 4.5L21 19.5H3z"/><path d="M12 10.5v4M12 17h.01"/>"#,
    /// Two sliders: a widget's own settings.
    Sliders => r#"<path d="M4 8h8M18 8h2M4 16h2M12 16h8"/><circle cx="15" cy="8" r="2.5"/><circle cx="9" cy="16" r="2.5"/>"#,
    /// A cog of six teeth.
    Settings => r#"<path d="M12 3.5l7.4 4.25v8.5L12 20.5l-7.4-4.25v-8.5z"/><circle cx="12" cy="12" r="3"/>"#,
    /// Four tiles: the tools.
    Tools => r#"<rect x="4.5" y="4.5" width="6" height="6" rx="1.8"/><rect x="13.5" y="4.5" width="6" height="6" rx="1.8"/><rect x="4.5" y="13.5" width="6" height="6" rx="1.8"/><rect x="13.5" y="13.5" width="6" height="6" rx="1.8"/>"#,
    /// A bolt: does something at once.
    Bolt => r#"<path d="M13 3L6 13.5h5L10.5 21 18 10.5h-5.2z" fill="currentColor" stroke="none"/>"#,
    /// A bell: the notices.
    Bell => r#"<path d="M6.5 16.5V11a5.5 5.5 0 0111 0v5.5l1.5 1.5H5z"/><path d="M10.5 20.5h3"/>"#,
    /// A ring broken by a line: the kill switch.
    Power => r#"<path d="M12 4v7.5M7.3 7.3a7 7 0 109.4 0"/>"#,
    /// A basket: orders gathered to go together.
    Basket => r#"<path d="M4 10h16l-1.7 9H5.7zM8 10l3-5.5M16 10l-3-5.5M10 13.5v2.5M14 13.5v2.5"/>"#,
    /// A clock face.
    Clock => r#"<circle cx="12" cy="12" r="8"/><path d="M12 7.5V12l3 2"/>"#,
    /// A closed lock.
    Lock => r#"<rect x="5.5" y="11" width="13" height="8.5" rx="2"/><path d="M8.5 11V8a3.5 3.5 0 017 0v3"/>"#,
    /// A crosshair.
    Crosshair => r#"<path d="M12 3.5v6M12 14.5v6M3.5 12h6M14.5 12h6"/>"#,
    /// Four arrows: drags the chart.
    Pan => r#"<path d="M12 4v16M4 12h16M9.5 6.5L12 4l2.5 2.5M9.5 17.5L12 20l2.5-2.5M6.5 9.5L4 12l2.5 2.5M17.5 9.5L20 12l-2.5 2.5"/>"#,
    /// A line between two points.
    TrendLine => r#"<path d="M7.3 16.7l9.4-9.4"/><circle cx="6" cy="18" r="1.8"/><circle cx="18" cy="6" r="1.8"/>"#,
    /// A level line through a point.
    LevelLine => r#"<path d="M3.5 12h6.2M14.3 12h6.2"/><circle cx="12" cy="12" r="2"/>"#,
    /// A line that runs on from a point.
    Ray => r#"<path d="M7.4 16.8L20 5.5"/><circle cx="6" cy="18" r="1.8"/><circle cx="13" cy="11.7" r="1.8"/>"#,
    /// A box between two corners.
    Rect => r#"<path d="M7.8 6.5h8.7M17.8 7.8v8.4M16.2 17.5H7.8M6.2 16.2V7.8"/><circle cx="6.2" cy="6.5" r="1.6"/><circle cx="17.8" cy="17.5" r="1.6"/>"#,
    /// Four level lines, two of them dotted at an end.
    Levels => r#"<path d="M3.5 6h14M3.5 10h17M3.5 14h17M6.5 18h14"/><circle cx="19" cy="6" r="1.6"/><circle cx="5" cy="18" r="1.6"/>"#,
    /// Two lines that cross.
    Compare => r#"<path d="M3.5 16.5L9 9l4.5 4L20.5 5"/><path d="M3.5 8l5.5 6.5 5-3 6.5 6.5" stroke-opacity=".55"/>"#,
    /// A ruler.
    Ruler => r#"<path d="M15.5 3.8l4.7 4.7L8.5 20.2l-4.7-4.7z"/><path d="M12.6 6.7l2 2M9.7 9.6l2.6 2.6M6.8 12.5l2 2"/>"#,
    /// A magnet.
    Magnet => r#"<path d="M5.5 12V5h4v7a2.5 2.5 0 005 0V5h4v7a6.5 6.5 0 01-13 0zM5.5 8.5h4M14.5 8.5h4"/>"#,
    /// An open eye.
    Eye => r#"<path d="M3 12s3.2-5.8 9-5.8S21 12 21 12s-3.2 5.8-9 5.8S3 12 3 12z"/><circle cx="12" cy="12" r="2.6"/>"#,
    /// An eye struck through.
    EyeOff => r#"<path d="M3 12s3.2-5.8 9-5.8S21 12 21 12s-3.2 5.8-9 5.8S3 12 3 12zM5 19L19 5"/>"#,
    /// An arrow round to the left: takes a change back.
    Undo => r#"<path d="M8.5 5.5L4.5 9.5l4 4"/><path d="M4.5 9.5h9a5 5 0 010 10H10"/>"#,
    /// An arrow round to the right: makes it again.
    Redo => r#"<path d="M15.5 5.5l4 4-4 4"/><path d="M19.5 9.5h-9a5 5 0 000 10H14"/>"#,
    /// An f and an x: the indicators.
    Formula => r#"<path d="M14 4.8c-2.6-1-4 .2-4.4 2.7L7.7 17.6c-.3 1.7-1.3 2.6-2.9 2.3M6.3 10.5h6.2M14.2 13.5l5 6M19.2 13.5l-5 6"/>"#,
    /// A rising line.
    LineChart => r#"<path d="M3.5 17l5.2-6 4 3.6L20.5 6"/>"#,
    /// A rising line over a filled ground.
    AreaChart => r#"<path d="M3.5 16l5.2-6 4 3.6L20.5 5.5"/><path d="M3.5 19.5V16l5.2-6 4 3.6 7.8-8.1v14z" fill="currentColor" fill-opacity=".25" stroke="none"/>"#,
    /// Two candles in outline.
    Hollow => r#"<path d="M8 3.5v3M8 15.5v5M16 5v4.5M16 17.5V21"/><rect x="5.8" y="6.5" width="4.4" height="9"/><rect x="13.8" y="9.5" width="4.4" height="8" fill="currentColor"/>"#,
    /// A bin.
    Bin => r#"<path d="M5 7.5h14M9.5 7.5V5h5v2.5M7 7.5l.8 12h8.4l.8-12M10.5 11v5M13.5 11v5"/>"#,
    /// An arrow to a bar: on to the newest candle.
    Latest => r#"<path d="M5 12h9.5M11 8l4 4-4 4M19 6v12"/>"#,
    /// Two candles.
    Candles => r#"<path d="M8 4v3M8 15v4M16 6v4M16 17v3"/><rect x="5.8" y="7" width="4.4" height="8" rx=".8"/><rect x="13.8" y="10" width="4.4" height="7" rx=".8"/>"#,
    /// A spark of four points: a model's view.
    Model => r#"<path d="M12 4l1.9 6.1L20 12l-6.1 1.9L12 20l-1.9-6.1L4 12l6.1-1.9z"/>"#,
    /// Rising bars: the profit and loss.
    Bars => r#"<path d="M5 19.5v-5M9.7 19.5V11M14.3 19.5v-6M19 19.5V5.5"/>"#,
    /// An open box: nothing here yet.
    Box => r#"<path d="M12 3.8l7.5 4.1v8.2L12 20.2l-7.5-4.1V7.9z"/><path d="M4.5 7.9L12 12l7.5-4.1M12 12v8.2"/>"#,
    /// A parcel standing open: no orders yet.
    Parcel => r#"<g stroke-width=".7"><path d="M12 10.4l6.6-2.6v8.4L12 19.4l-6.6-3.2V7.8zM12 10.4v9"/><path d="M5.4 7.8l-2.6 2.1 6.7 2.9 2.5-2.4 2.5 2.4 6.7-2.9-2.6-2.1L12 5.4z"/><path d="M11.6 6.9l-.9-2.6 1.6-2 1.8.7.1 1.9-1.4 2"/><circle cx="12.7" cy="3.9" r=".35"/></g>"#,
    /// Boxes within a box over water: no positions yet.
    Stacked => r#"<g stroke-width=".7"><path d="M12 3.6l6.8 3.3v7.4L12 17.8l-6.8-3.5V6.9zM5.2 6.9L12 10.3l6.8-3.4M12 10.3v7.5"/><path d="M6.7 9.5l3.7 1.9v3.7l-3.7-1.9zM3 12.4h1.2M19.8 12.4H21"/><path d="M6.6 20.4c.9-.9 1.8-.9 2.7 0s1.8.9 2.7 0 1.8-.9 2.7 0 1.8.9 2.7 0"/></g>"#,
    /// A pair of field glasses: nothing watched yet.
    Glasses => r#"<g stroke-width=".7"><circle cx="6.2" cy="12.6" r="3.4"/><circle cx="6.2" cy="12.6" r="1.7"/><circle cx="14" cy="12.6" r="3.4"/><circle cx="14" cy="12.6" r="1.7"/><path d="M9.3 11.2c.5-.4 1-.4 1.6 0M6.2 9.2h9.2c3 0 5.4 2.6 6.1 5.1.3 1-.3 1.7-1.2 1.7H14M2.4 17.4h19.2"/></g>"#,
    /// An arrow out and round: exits.
    Exit => r#"<path d="M10 5H5.5v14H10M9.5 12H20M16 8l4 4-4 4"/>"#,
}

/// `glyph` at `side` points a side, in the colour of the text around it.
pub fn icon(glyph: Glyph, side: f32) -> impl IntoElement {
    svg(ImageSrc::svg_markup(glyph.markup()))
        .flex_none()
        .size(px(side))
}

/// `glyph` at `side` points a side, in `colour`.
pub fn icon_in(
    glyph: Glyph,
    side: f32,
    colour: impl Fn() -> AdaptiveColor + 'static,
) -> impl IntoElement {
    svg(ImageSrc::svg_markup(glyph.markup()))
        .flex_none()
        .size(px(side))
        .text_color(colour)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_whole_markup_in_the_text_colour() {
        for glyph in Glyph::ALL {
            let markup = glyph.markup();
            assert!(markup.starts_with("<svg") && markup.ends_with("</svg>"));
            assert!(markup.contains("currentColor"), "{glyph:?}");
            assert!(!markup.contains('#'), "{glyph:?} names a colour");
            assert_eq!(markup.matches('"').count() % 2, 0, "{glyph:?}");
        }
    }
}
