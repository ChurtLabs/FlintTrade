//! Small plots for the options widgets: lines over a shared x axis, and
//! bars in slots, each with marker lines. They hold no state and take
//! their labels already in words, so a widget formats every figure with
//! `flinttrade_view::en_in` before it hands it over.

use std::rc::Rc;

use gpui_kit::*;

use crate::{chart::ChartColours, widgets::numbers_family};

const LABEL_PX: f32 = 10.5;
const AXIS_W: f32 = 64.0;
const BOTTOM_H: f32 = 18.0;
const TOP_H: f32 = 16.0;
const DASH: f32 = 5.0;

/// Writes an axis figure in words.
pub type Format = Rc<dyn Fn(f64) -> String>;

/// One line of a line plot.
#[derive(Clone)]
pub struct Line {
    /// One value per x slot; `None` leaves a gap.
    pub values: Vec<Option<f64>>,
    /// Its colour.
    pub colour: Hsla,
    /// Drawn dashed.
    pub dashed: bool,
    /// Read against the right axis instead of the left.
    pub right: bool,
    /// Drawn as dots, not joined.
    pub dots: bool,
}

impl Line {
    /// A solid line on the left axis.
    #[must_use]
    pub fn new(values: Vec<Option<f64>>, colour: Hsla) -> Self {
        Self {
            values,
            colour,
            dashed: false,
            right: false,
            dots: false,
        }
    }

    /// The same line, dashed.
    #[must_use]
    pub fn dashed(mut self) -> Self {
        self.dashed = true;
        self
    }

    /// The same line, on the right axis.
    #[must_use]
    pub fn right(mut self) -> Self {
        self.right = true;
        self
    }

    /// The same values, as dots.
    #[must_use]
    pub fn dots(mut self) -> Self {
        self.dots = true;
        self
    }
}

/// A set of bars, one per slot, beside the other sets in the slot.
#[derive(Clone)]
pub struct Bars {
    /// One value per slot.
    pub values: Vec<Option<f64>>,
    /// The colour of a bar at or above zero.
    pub colour: Hsla,
    /// The colour of a bar below zero.
    pub below: Hsla,
}

/// A dashed marker line across the plot, with its label.
#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// Where: a slot position (fractional) for an upright mark, a value
    /// for a level one.
    pub at: f64,
    /// Its colour.
    pub colour: Hsla,
    /// Its label, in words.
    pub label: String,
    /// A level read against the right axis.
    pub right: bool,
}

/// What a plot draws.
#[derive(Clone)]
pub enum Body {
    /// Lines over `slots` x positions, first to last edge to edge.
    Lines(Vec<Line>),
    /// Bars in `slots`, each set side by side in its slot.
    Bars(Vec<Bars>),
}

/// A plot: lines or bars over slots, with axes and marker lines.
#[derive(Clone, IntoElement)]
pub struct Plot {
    id: ElementId,
    body: Body,
    slots: usize,
    x_labels: Vec<(f64, String)>,
    upright: Vec<Mark>,
    levels: Vec<Mark>,
    left: Format,
    right: Option<Format>,
    min_span: f64,
    colours: ChartColours,
    scale: f32,
}

impl Plot {
    /// A plot of `body` over `slots` positions, its left axis written with
    /// `left`.
    pub fn new(
        id: impl Into<ElementId>,
        body: Body,
        slots: usize,
        left: Format,
        colours: ChartColours,
    ) -> Self {
        Self {
            id: id.into(),
            body,
            slots,
            x_labels: Vec::new(),
            upright: Vec::new(),
            levels: Vec::new(),
            left,
            right: None,
            min_span: 0.0,
            colours,
            scale: 1.0,
        }
    }

    /// Labels under the plot, at slot positions.
    #[must_use]
    pub fn x_labels(mut self, labels: Vec<(f64, String)>) -> Self {
        self.x_labels = labels;
        self
    }

    /// Upright marker lines at slot positions.
    #[must_use]
    pub fn upright(mut self, marks: Vec<Mark>) -> Self {
        self.upright = marks;
        self
    }

    /// Level marker lines at values.
    #[must_use]
    pub fn levels(mut self, marks: Vec<Mark>) -> Self {
        self.levels = marks;
        self
    }

    /// A right axis, written with `format`, for lines marked right.
    #[must_use]
    pub fn right_axis(mut self, format: Format) -> Self {
        self.right = Some(format);
        self
    }

    /// The left axis covers at least `span`, so a nearly flat line is not
    /// blown up into noise.
    #[must_use]
    pub const fn min_span(mut self, span: f64) -> Self {
        self.min_span = span;
        self
    }

    /// The text size, as the desk's text scale.
    #[must_use]
    pub const fn text_scale(mut self, scale: f32) -> Self {
        self.scale = scale;
        self
    }
}

impl RenderOnce for Plot {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .id(self.id.clone())
            .size_full()
            .font_family(numbers_family(cx))
            .child(
                canvas(
                    |bounds, _, _| bounds,
                    move |_, bounds, window, cx| paint(&self, bounds, window, cx),
                )
                .size_full(),
            )
    }
}

/// Round steps for an axis from `lo` to `hi`, at most about `count` of
/// them, all inside the range.
#[must_use]
pub fn nice_ticks(lo: f64, hi: f64, count: usize) -> Vec<f64> {
    if !(lo.is_finite() && hi.is_finite()) || hi <= lo || count == 0 {
        return Vec::new();
    }
    #[allow(clippy::cast_precision_loss)]
    let step = nice_step((hi - lo) / count as f64);
    let first = (lo / step).ceil();
    let last = (hi / step).floor();
    let mut out = Vec::new();
    let mut i = first;
    while i <= last + 1e-9 && out.len() <= count * 2 + 2 {
        // Snap to the step so 0.30000000000000004 reads as 0.3.
        let v = i * step;
        out.push(if v.abs() < step * 1e-9 { 0.0 } else { v });
        i += 1.0;
    }
    out
}

fn nice_step(raw: f64) -> f64 {
    let pow = 10f64.powf(raw.max(1e-12).log10().floor());
    let f = raw / pow;
    pow * if f < 1.5 {
        1.0
    } else if f < 3.5 {
        2.0
    } else if f < 7.5 {
        5.0
    } else {
        10.0
    }
}

/// The lowest and highest of `values` with a margin, widened to hold
/// `with` (such as zero for bars). `None` with nothing to show.
#[must_use]
pub fn span(values: impl IntoIterator<Item = f64>, with: Option<f64>) -> Option<(f64, f64)> {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for v in values.into_iter().chain(with).filter(|v| v.is_finite()) {
        lo = lo.min(v);
        hi = hi.max(v);
    }
    if !lo.is_finite() {
        return None;
    }
    if (hi - lo).abs() < f64::EPSILON {
        let pad = if hi == 0.0 { 1.0 } else { hi.abs() * 0.01 };
        return Some((lo - pad, hi + pad));
    }
    let pad = (hi - lo) * 0.06;
    let lo = if with == Some(lo) { lo } else { lo - pad };
    let hi = if with == Some(hi) { hi } else { hi + pad };
    Some((lo, hi))
}

/// `range` widened about its middle to at least `least`.
#[must_use]
pub fn widen(range: (f64, f64), least: f64) -> (f64, f64) {
    let (lo, hi) = range;
    if hi - lo >= least {
        return range;
    }
    let mid = (lo + hi) / 2.0;
    (mid - least / 2.0, mid + least / 2.0)
}

/// The x of slot position `at` in a plot `width` wide: lines put the first
/// and last slot on the edges, bars put each slot's middle.
#[must_use]
pub fn slot_x(at: f64, slots: usize, width: f32, lines: bool) -> f32 {
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    {
        let n = slots.max(1) as f64;
        let w = f64::from(width);
        let x = if lines {
            if slots <= 1 {
                w / 2.0
            } else {
                at * w / (n - 1.0)
            }
        } else {
            (at + 0.5) * w / n
        };
        x as f32
    }
}

#[derive(Clone, Copy)]
struct Axis {
    lo: f64,
    hi: f64,
    top: f32,
    height: f32,
}

impl Axis {
    #[allow(clippy::cast_possible_truncation)]
    fn y(self, v: f64) -> Pixels {
        let t = (v - self.lo) / (self.hi - self.lo);
        px(self.top + self.height * (1.0 - t as f32))
    }
}

#[allow(clippy::too_many_lines)]
fn paint(p: &Plot, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let c = p.colours;
    let s = p.scale;
    let label_px = LABEL_PX * s;
    window.paint_quad(fill(bounds, c.paper));
    let lines = matches!(p.body, Body::Lines(_));
    let has_right = p.right.is_some()
        && match &p.body {
            Body::Lines(ls) => ls.iter().any(|l| l.right),
            Body::Bars(_) => false,
        };
    // The ranges: bars always hold zero.
    let (left_values, right_values): (Vec<f64>, Vec<f64>) = match &p.body {
        Body::Lines(ls) => {
            let pick = |right: bool| {
                ls.iter()
                    .filter(|l| l.right == right)
                    .flat_map(|l| l.values.iter().flatten().copied())
                    .chain(p.levels.iter().filter(|m| m.right == right).map(|m| m.at))
                    .collect::<Vec<_>>()
            };
            (pick(false), pick(true))
        }
        Body::Bars(bs) => (
            bs.iter()
                .flat_map(|b| b.values.iter().flatten().copied())
                .collect(),
            Vec::new(),
        ),
    };
    let zero = (!lines).then_some(0.0);
    let left_span = span(left_values.iter().copied(), zero).map(|r| widen(r, p.min_span));
    let right_span = if has_right {
        span(right_values.iter().copied(), zero)
    } else {
        None
    };
    // Each axis is as wide as its longest label.
    let labelled = |span: Option<(f64, f64)>, format: &Format| {
        span.map_or_else(Vec::new, |(lo, hi)| {
            nice_ticks(lo, hi, 5)
                .into_iter()
                .map(|v| (v, format(v)))
                .collect::<Vec<_>>()
        })
    };
    let left_ticks = labelled(left_span, &p.left);
    let right_ticks = p
        .right
        .as_ref()
        .map_or_else(Vec::new, |f| labelled(right_span, f));
    let widest = |ticks: &[(f64, String)], window: &mut Window| {
        ticks
            .iter()
            .map(|(_, t)| measure(window, t, label_px))
            .fold(0.0_f32, f32::max)
    };
    let left_w = (widest(&left_ticks, window) + 10.0).max(AXIS_W * s * 0.5);
    let right_w = if has_right {
        (widest(&right_ticks, window) + 10.0).max(AXIS_W * s * 0.5)
    } else {
        8.0
    };
    let top_h = if p.upright.is_empty() { 6.0 } else { TOP_H * s };
    let origin = bounds.origin;
    let plot_x = f32::from(origin.x) + left_w;
    let plot_w = (f32::from(bounds.size.width) - left_w - right_w).max(10.0);
    let plot_top = f32::from(origin.y) + top_h;
    let plot_h = (f32::from(bounds.size.height) - top_h - BOTTOM_H * s).max(10.0);
    let plot = Bounds::new(
        point(px(plot_x), px(plot_top)),
        size(px(plot_w), px(plot_h)),
    );
    window.paint_quad(fill(
        plot,
        linear_gradient(
            180.,
            linear_color_stop(c.plot_top, 0.),
            linear_color_stop(c.plot_bottom, 1.),
        ),
    ));

    let axis_of = |span: Option<(f64, f64)>| {
        span.map(|(lo, hi)| Axis {
            lo,
            hi,
            top: plot_top,
            height: plot_h,
        })
    };
    let left = axis_of(left_span);
    let right = axis_of(right_span);
    let x_of = |at: f64| px(plot_x + slot_x(at, p.slots, plot_w, lines));

    // Grid and left labels.
    if let Some(a) = left {
        for (v, text) in &left_ticks {
            let y = a.y(*v);
            hline(window, plot.left(), plot.right(), y, c.grid);
            label(
                window,
                cx,
                text,
                (px(plot_x - 4.), y - px(label_px * 0.65)),
                c.axis,
                label_px,
                true,
            );
        }
        if !lines {
            hline(window, plot.left(), plot.right(), a.y(0.0), c.axis);
        }
    }
    if let Some(a) = right {
        for (v, text) in &right_ticks {
            let y = a.y(*v);
            label(
                window,
                cx,
                text,
                (plot.right() + px(4.), y - px(label_px * 0.65)),
                c.axis,
                label_px,
                false,
            );
        }
    }
    // Labels under the plot, skipping any that would crowd the last.
    let mut last_end = f32::NEG_INFINITY;
    for (at, text) in &p.x_labels {
        let half = measure(window, text, label_px) / 2.0;
        // Kept inside the plot's box, so the last label is not cut off.
        let start = (f32::from(x_of(*at)) - half)
            .min(f32::from(bounds.right()) - half * 2.0 - 2.0)
            .max(f32::from(bounds.left()) + 2.0);
        if start < last_end + 6.0 {
            continue;
        }
        last_end = start + half * 2.0;
        label(
            window,
            cx,
            text,
            (px(start), plot.bottom() + px(2.)),
            c.axis,
            label_px,
            false,
        );
    }

    window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
        match &p.body {
            Body::Lines(ls) => {
                for l in ls {
                    let Some(a) = (if l.right { right } else { left }) else {
                        continue;
                    };
                    #[allow(clippy::cast_precision_loss)]
                    let points: Vec<Option<Point<Pixels>>> = l
                        .values
                        .iter()
                        .enumerate()
                        .map(|(i, v)| v.map(|v| point(x_of(i as f64), a.y(v))))
                        .collect();
                    if l.dots {
                        for pt in points.iter().flatten() {
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(pt.x - px(2.5), pt.y - px(2.5)),
                                    size(px(5.), px(5.)),
                                ),
                                l.colour,
                            ));
                        }
                        continue;
                    }
                    for run in points.split(Option::is_none) {
                        let run: Vec<_> = run.iter().flatten().copied().collect();
                        if l.dashed {
                            for pair in run.windows(2) {
                                dashed(window, pair[0], pair[1], l.colour);
                            }
                        } else {
                            polyline(window, &run, l.colour);
                        }
                    }
                }
            }
            Body::Bars(bs) => {
                if let Some(a) = left {
                    #[allow(clippy::cast_precision_loss)]
                    let slot_w = plot_w / p.slots.max(1) as f32;
                    #[allow(clippy::cast_precision_loss)]
                    let bar_w = (slot_w * 0.8 / bs.len().max(1) as f32).max(1.0);
                    let zero_y = a.y(0.0);
                    for (k, b) in bs.iter().enumerate() {
                        for (i, v) in b.values.iter().enumerate() {
                            let Some(v) = v else { continue };
                            #[allow(clippy::cast_precision_loss)]
                            let x0 = plot_x + slot_w * (i as f32 + 0.1) + bar_w * k as f32;
                            let y = a.y(*v);
                            let (top, bottom) = if y < zero_y { (y, zero_y) } else { (zero_y, y) };
                            window.paint_quad(fill(
                                Bounds::new(
                                    point(px(x0), top),
                                    size(px((bar_w - 1.0).max(1.0)), (bottom - top).max(px(1.))),
                                ),
                                if *v < 0.0 { b.below } else { b.colour },
                            ));
                        }
                    }
                }
            }
        }
        for m in &p.levels {
            let axis = if m.right { right } else { left };
            if let Some(a) = axis {
                let y = a.y(m.at);
                dashed(
                    window,
                    point(plot.left(), y),
                    point(plot.right(), y),
                    m.colour,
                );
            }
        }
        for m in &p.upright {
            let x = x_of(m.at);
            dashed(
                window,
                point(x, plot.top()),
                point(x, plot.bottom()),
                m.colour,
            );
        }
    });
    // Level labels on the right edge; upright labels above the plot.
    for m in &p.levels {
        let axis = if m.right { right } else { left };
        if let Some(a) = axis {
            let y = a.y(m.at);
            label(
                window,
                cx,
                &m.label,
                (plot.right() - px(4.), y - px(label_px * 1.4)),
                m.colour,
                label_px,
                true,
            );
        }
    }
    let mut last_end = f32::NEG_INFINITY;
    let mut uprights: Vec<&Mark> = p.upright.iter().collect();
    uprights.sort_by(|a, b| a.at.total_cmp(&b.at));
    for m in uprights {
        let x = f32::from(x_of(m.at));
        #[allow(clippy::cast_precision_loss)]
        let half = m.label.chars().count() as f32 * label_px * 0.3;
        let start = (x - half)
            .max(plot_x)
            .min(plot_x + plot_w - half * 2.0)
            .max(last_end + 4.0);
        last_end = start + half * 2.0;
        label(
            window,
            cx,
            &m.label,
            (px(start), px(plot_top - label_px * 1.35)),
            m.colour,
            label_px,
            false,
        );
    }
}

fn hline(window: &mut Window, x0: Pixels, x1: Pixels, y: Pixels, colour: Hsla) {
    window.paint_quad(fill(
        Bounds::new(point(x0, y), size(x1 - x0, px(1.))),
        colour,
    ));
}

fn polyline(window: &mut Window, points: &[Point<Pixels>], colour: Hsla) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    if rest.is_empty() {
        window.paint_quad(fill(
            Bounds::new(
                point(first.x - px(1.5), first.y - px(1.5)),
                size(px(3.), px(3.)),
            ),
            colour,
        ));
        return;
    }
    let mut path = PathBuilder::stroke(px(1.5));
    path.move_to(*first);
    for pt in rest {
        path.line_to(*pt);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn dashed(window: &mut Window, a: Point<Pixels>, b: Point<Pixels>, colour: Hsla) {
    let (dx, dy) = (f32::from(b.x - a.x), f32::from(b.y - a.y));
    let length = dx.hypot(dy);
    if length < 0.5 {
        return;
    }
    let mut path = PathBuilder::stroke(px(1.));
    let mut t = 0.0;
    while t < length {
        let end = (t + DASH).min(length);
        path.move_to(point(a.x + px(dx * t / length), a.y + px(dy * t / length)));
        path.line_to(point(
            a.x + px(dx * end / length),
            a.y + px(dy * end / length),
        ));
        t += DASH * 2.0;
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn run(window: &Window, len: usize, colour: Hsla) -> TextRun {
    TextRun {
        len,
        font: window.text_style().font(),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

/// How wide `s` is drawn at `font_px`.
fn measure(window: &mut Window, s: &str, font_px: f32) -> f32 {
    let s: SharedString = s.to_owned().into();
    let runs = [run(window, s.len(), Hsla::default())];
    f32::from(
        window
            .text_system()
            .shape_line(s, px(font_px), &runs, None)
            .width,
    )
}

/// Paints `s` with its top-left at `at`, or its top-right when `right`.
fn label(
    window: &mut Window,
    cx: &mut App,
    s: &str,
    at: (Pixels, Pixels),
    colour: Hsla,
    font_px: f32,
    right: bool,
) {
    let s: SharedString = s.to_owned().into();
    let runs = [run(window, s.len(), colour)];
    let line = window.text_system().shape_line(s, px(font_px), &runs, None);
    let x = if right { at.0 - line.width } else { at.0 };
    let _ = line.paint(
        point(x, at.1),
        px(font_px * 1.3),
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn ticks_are_round_and_inside() {
        assert_eq!(
            nice_ticks(0.0, 10.0, 5),
            vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0]
        );
        assert_eq!(nice_ticks(-3.2, 4.9, 4), vec![-2.0, 0.0, 2.0, 4.0]);
        assert_eq!(
            nice_ticks(23_910.0, 24_260.0, 5),
            vec![
                23_950.0, 24_000.0, 24_050.0, 24_100.0, 24_150.0, 24_200.0, 24_250.0
            ]
        );
        let small = nice_ticks(0.11, 0.39, 3);
        assert_eq!(small.len(), 2);
        assert!((small[0] - 0.2).abs() < 1e-12 && (small[1] - 0.3).abs() < 1e-12);
        // Nothing to step over gives nothing.
        assert!(nice_ticks(1.0, 1.0, 5).is_empty());
        assert!(nice_ticks(f64::NAN, 1.0, 5).is_empty());
        assert!(nice_ticks(0.0, 1.0, 0).is_empty());
    }

    #[::core::prelude::v1::test]
    fn spans_pad_but_keep_zero_on_the_edge() {
        // Bars keep zero as the floor, with room above.
        let (lo, hi) = span([10.0, 40.0], Some(0.0)).expect("span");
        assert_eq!(lo, 0.0);
        assert!((hi - 42.4).abs() < 1e-9);
        // Lines pad both ends.
        let (lo, hi) = span([100.0, 200.0], None).expect("span");
        assert!((lo - 94.0).abs() < 1e-9 && (hi - 206.0).abs() < 1e-9);
        // A flat line still gets a height; gaps are skipped.
        let (lo, hi) = span([50.0, f64::NAN, 50.0], None).expect("span");
        assert!(lo < 50.0 && hi > 50.0);
        assert_eq!(span([0.0], None), Some((-1.0, 1.0)));
        assert_eq!(span(std::iter::empty(), None), None);
    }

    #[::core::prelude::v1::test]
    fn a_flat_range_is_widened_about_its_middle() {
        assert_eq!(widen((12.9, 13.1), 1.0), (12.5, 13.5));
        assert_eq!(widen((10.0, 20.0), 1.0), (10.0, 20.0));
        assert_eq!(widen((10.0, 20.0), 0.0), (10.0, 20.0));
    }

    #[::core::prelude::v1::test]
    fn slots_map_to_x() {
        // Lines run edge to edge.
        assert_eq!(slot_x(0.0, 5, 400.0, true), 0.0);
        assert_eq!(slot_x(4.0, 5, 400.0, true), 400.0);
        assert_eq!(slot_x(2.5, 6, 500.0, true), 250.0);
        // Bars sit in the middle of their slot.
        assert_eq!(slot_x(0.0, 4, 400.0, false), 50.0);
        assert_eq!(slot_x(3.0, 4, 400.0, false), 350.0);
        assert_eq!(slot_x(0.0, 1, 100.0, true), 50.0);
    }
}
