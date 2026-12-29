//! The options widgets' small plots on NSH: lines over a shared x axis, or
//! bars in slots, with level and upright marker lines.
//!
//! The host sends a [`Plot`] already scaled and worded: each axis's span
//! and its ticks in words, the labels under the plot and every mark's
//! label. The screen draws it in two canvases stacked on each other and
//! puts every word in a text view over them (canvas text is approximate on
//! some platforms):
//!
//! - the still canvas: the ground, the grid, the lines or bars, the levels
//!   and the upright marks that follow the figures (breakevens, max pain,
//!   the gamma flip);
//! - the live canvas: the upright marks that move with every price
//!   ([`Plot::live`]: the forward, spot).
//!
//! A canvas records its whole drawing again whenever what it reads
//! changes, so a tick that only moves the live marks records only the live
//! canvas again; the still one keeps its drawing until the lines move.

use nsh_base::theme;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use crate::theme::{CHART_TOKENS, DOWN_TOKEN, UP_TOKEN, WARN_TOKEN};

/// The labels' size.
const LABEL_PX: f32 = 10.5;
/// The least width of a side axis.
const AXIS_W: f32 = 32.0;
/// The room under the plot for its labels.
const BOTTOM_H: f32 = 18.0;
/// The room over the plot for the upright marks' labels.
const TOP_H: f32 = 16.0;
/// The height of a tag, and the room a row of them takes over the plot.
const TAG_H: f32 = 20.0;
const TAGS_H: f32 = 26.0;
/// The widest a bar is drawn, and the widest gap between a slot's bars.
const BAR_MOST: f32 = 14.0;
/// A dash's length.
const DASH: f32 = 5.0;
/// A dash and the gap after it.
const DASHES: [Points; 2] = [Points(DASH), Points(DASH)];

/// A plot, scaled and worded by the host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plot {
    /// How many x positions: lines run first to last edge to edge; bars sit
    /// in the middle of their slot.
    pub slots: usize,
    /// Lines, when it draws lines.
    #[serde(default)]
    pub lines: Vec<Series>,
    /// Bars, when it draws bars (each set side by side in its slot).
    #[serde(default)]
    pub bars: Vec<BarSet>,
    /// The left axis.
    pub left: Option<Axis>,
    /// The right axis, for lines marked right.
    #[serde(default)]
    pub right: Option<Axis>,
    /// Labels under the plot, at slot positions.
    #[serde(default)]
    pub x_labels: Vec<Tick>,
    /// Dashed level lines at values, labelled at the right edge.
    #[serde(default)]
    pub levels: Vec<Mark>,
    /// Dashed upright lines at slot positions that follow the figures.
    #[serde(default)]
    pub upright: Vec<Mark>,
    /// Dashed upright lines that move with every price, drawn on a canvas
    /// of their own.
    #[serde(default)]
    pub live: Vec<Mark>,
    /// Short tags over the tops of bars.
    #[serde(default)]
    pub badges: Vec<Badge>,
    /// Small rings on a line.
    #[serde(default)]
    pub rings: Vec<Ring>,
}

/// A small ring on a line, where something changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Ring {
    /// The slot position.
    pub at: f64,
    /// The value.
    pub value: f64,
    /// Its colour.
    pub ink: Ink,
    /// Read against the right axis.
    #[serde(default)]
    pub right: bool,
}

/// A short tag over the top of one bar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Badge {
    /// The bar's slot.
    pub slot: usize,
    /// Which of the slot's bars.
    pub set: usize,
    /// Its colour.
    pub ink: Ink,
    /// The tag.
    pub text: String,
    /// What it means, in words.
    pub name: String,
}

impl Plot {
    /// Whether it draws bars.
    #[must_use]
    pub fn is_bars(&self) -> bool {
        self.lines.is_empty() && !self.bars.is_empty()
    }

    /// The plot without its live marks: what the still canvas draws.
    #[must_use]
    pub fn still(&self) -> Self {
        Self {
            live: Vec::new(),
            ..self.clone()
        }
    }
}

/// An axis: its span and its ticks in words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Axis {
    /// The value at the bottom.
    pub lo: f64,
    /// The value at the top.
    pub hi: f64,
    /// The ticks, each with its words.
    pub ticks: Vec<Tick>,
}

/// A place on an axis and its words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tick {
    /// A value on a side axis, a slot position under the plot.
    pub at: f64,
    /// Its words.
    pub text: String,
}

/// One line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Series {
    /// One value per slot; `None` leaves a gap.
    pub values: Vec<Option<f64>>,
    /// Its colour.
    pub ink: Ink,
    /// Drawn dashed.
    #[serde(default)]
    pub dashed: bool,
    /// Read against the right axis.
    #[serde(default)]
    pub right: bool,
    /// Drawn as dots, not joined.
    #[serde(default)]
    pub dots: bool,
}

/// One set of bars.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BarSet {
    /// One value per slot.
    pub values: Vec<Option<f64>>,
    /// The colour of a bar at or above zero.
    pub ink: Ink,
    /// The colour of a bar below zero.
    pub below: Ink,
    /// A bar below zero is drawn faint.
    #[serde(default)]
    pub faint_below: bool,
}

/// A marker line and its label.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mark {
    /// A slot position for an upright mark, a value for a level.
    pub at: f64,
    /// Its colour.
    pub ink: Ink,
    /// Its label.
    pub label: String,
    /// A level read against the right axis.
    #[serde(default)]
    pub right: bool,
    /// Where the price is now: a solid line, and its label on a filled tag.
    #[serde(default)]
    pub tag: bool,
}

/// The colour of a line, a bar or a mark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ink {
    /// The chart's ink.
    #[default]
    Ink,
    /// Dimmed.
    Dim,
    /// The theme's accent.
    Accent,
    /// The warning colour.
    Warn,
    /// A rise; puts, buying.
    Up,
    /// A fall; calls, selling.
    Down,
}

/// The colour of `ink` in the host's theme.
#[must_use]
pub fn paint(ink: Ink) -> AdaptiveColor {
    let t = theme();
    let token = |name: &str, fallback: AdaptiveColor| t.color(name).unwrap_or(fallback);
    match ink {
        Ink::Ink => token(CHART_TOKENS.ink, t.foreground),
        Ink::Dim => token(CHART_TOKENS.dim, t.muted_foreground),
        Ink::Accent => t.primary,
        Ink::Warn => token(WARN_TOKEN, t.muted_foreground),
        Ink::Up => token(UP_TOKEN, t.primary),
        Ink::Down => token(DOWN_TOKEN, t.destructive),
    }
}

/// Where the plot's box sits in a canvas `width` × `height`, with the
/// axes' widths.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// The box's left edge.
    pub x: f32,
    /// Its top edge.
    pub y: f32,
    /// Its width.
    pub w: f32,
    /// Its height.
    pub h: f32,
}

impl Frame {
    /// The box of `plot` in a canvas `(width, height)`, its side axes as
    /// wide as their widest label (`measure` gives a label's width).
    #[must_use]
    pub fn of(plot: &Plot, (width, height): (f32, f32), measure: impl Fn(&str) -> f32) -> Self {
        let widest = |axis: Option<&Axis>| {
            axis.map_or(0.0, |a| {
                a.ticks.iter().map(|t| measure(&t.text)).fold(0.0, f32::max)
            })
        };
        let left_w = if plot.left.is_some() {
            (widest(plot.left.as_ref()) + 10.0).max(AXIS_W)
        } else {
            0.0
        };
        let right_w = if plot.right.is_some() {
            (widest(plot.right.as_ref()) + 10.0).max(AXIS_W)
        } else {
            8.0
        };
        let worded = |tag: bool| {
            let mut marks = plot.upright.iter().chain(&plot.live);
            marks.any(|m| m.tag == tag && !m.label.is_empty())
        };
        let mut top = 6.0;
        if worded(false) {
            top = TOP_H;
        }
        if worded(true) {
            top += TAGS_H;
        }
        Self {
            x: left_w,
            y: top,
            w: (width - left_w - right_w).max(10.0),
            h: (height - top - BOTTOM_H).max(10.0),
        }
    }

    /// The x of slot position `at`.
    #[must_use]
    pub fn x(self, plot: &Plot, at: f64) -> f32 {
        self.x + slot_x(at, plot.slots, self.w, !plot.is_bars())
    }

    /// The left edge and the width of bar `set` in slot `slot`: a slot's
    /// bars stand together in its middle, no wider than [`BAR_MOST`].
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn bar(self, plot: &Plot, slot: usize, set: usize) -> (f32, f32) {
        let sets = plot.bars.len().max(1) as f32;
        let slot_w = self.w / plot.slots.max(1) as f32;
        let gap = 1.0;
        let bar_w = ((slot_w * 0.62 - gap * (sets - 1.0)) / sets)
            .floor()
            .clamp(1.0, BAR_MOST);
        let all = bar_w * sets + gap * (sets - 1.0);
        let middle = self.x(plot, slot as f64);
        (
            (middle - all / 2.0).round() + (bar_w + gap) * set as f32,
            bar_w,
        )
    }

    /// The y of `value` on `axis`.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn y(self, axis: &Axis, value: f64) -> f32 {
        let span = axis.hi - axis.lo;
        let t = if span.abs() < f64::EPSILON {
            0.5
        } else {
            (value - axis.lo) / span
        };
        self.y + self.h * (1.0 - t as f32)
    }
}

/// Where slot position `at` sits across a box `width` wide: lines put the
/// first and last slot on the edges, bars put each slot's middle. The same
/// sum as the core's `plot_scale::slot_x`, which this crate does not reach.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn slot_x(at: f64, slots: usize, width: f32, lines: bool) -> f32 {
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

/// The labels' typeface, as a canvas names it for measuring.
fn label_font() -> String {
    let family = theme().font_mono.clone().unwrap_or_default();
    let family = if family.is_empty() {
        "system-ui".to_owned()
    } else {
        family.to_string()
    };
    format!("{LABEL_PX}px {family}")
}

/// How wide a label is drawn.
fn measure(text: &str) -> f32 {
    measure_text(&label_font(), text).0
}

/// The plot `plot` holds, filling the room it is given.
pub(super) fn draw(test_id: &'static str, plot: Memo<Plot>) -> AnyElement {
    let area = signal((0.0_f32, 0.0_f32));
    let still = computed(move || plot.with(Plot::still));
    let live = computed(move || plot.with(|p| p.live.clone()));
    let frame = computed(move || still.with(|p| Frame::of(p, area.get(), measure)));
    view()
        .test_id(test_id)
        .flex_1()
        .min_h(px(120.0))
        .relative()
        .on_layout(move |b: &Bounds<Points>| area.set((b.size.width.0, b.size.height.0)))
        .child(
            canvas(move || still.with(|p| still_drawing(p, frame.get())))
                .test_id(&format!("{test_id}-still"))
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .w_full()
                .h_full(),
        )
        .child(
            canvas(move || {
                still.with(|p| live.with(|marks| uprights(Painter::new(), p, frame.get(), marks)))
            })
            .test_id(&format!("{test_id}-live"))
            .absolute()
            .left(px(0.0))
            .top(px(0.0))
            .w_full()
            .h_full(),
        )
        .child(dynamic(move || {
            still.with(|p| axis_labels(p, frame.get(), area.get()))
        }))
        .child(dynamic(move || {
            let marks = still.with(|p| p.upright.clone());
            still.with(|p| upright_labels(p, frame.get(), &marks))
        }))
        .child(dynamic(move || {
            live.with(|marks| still.with(|p| upright_labels(p, frame.get(), marks)))
        }))
        .child(dynamic(move || still.with(|p| badges(p, frame.get()))))
        .into_element()
}

/// A colour as the canvas takes it, in the appearance shown.
fn hsla(c: AdaptiveColor) -> Hsla {
    color(c)
}

/// The colour of a chart token, or `fallback`.
fn chart(token: &str, fallback: AdaptiveColor) -> Hsla {
    hsla(theme().color(token).unwrap_or(fallback))
}

/// The still drawing: grid, lines or bars, levels and uprights.
fn still_drawing(p: &Plot, f: Frame) -> Painter {
    let t = theme();
    let grid = chart(CHART_TOKENS.grid, t.border);
    // No ground of its own: the pane's shows through.
    let mut d = Painter::new();
    // The right axis rules a plot that has one: it is the widget's own.
    if let Some(axis) = p.right.as_ref().or(p.left.as_ref()) {
        for tick in &axis.ticks {
            let y = f.y(axis, tick.at).round();
            d = d.fill_color(grid).fill_rect(f.x, y, f.w, 1.0);
        }
        if p.is_bars() {
            let y = f.y(axis, 0.0).round();
            d = d
                .fill_color(chart(CHART_TOKENS.axis, t.muted_foreground))
                .fill_rect(f.x, y, f.w, 1.0);
        }
    }
    d = d
        .save()
        .begin_path()
        .rect(bounds(point(px(f.x), px(f.y)), size(px(f.w), px(f.h))))
        .clip();
    d = lines(d, p, f);
    d = bars(d, p, f);
    d = rings(d, p, f);
    for m in &p.levels {
        let axis = if m.right { &p.right } else { &p.left };
        if let Some(axis) = axis {
            let y = f.y(axis, m.at);
            let (from, to) = ((f.x, y), (f.x + f.w, y));
            d = if m.tag {
                dotted(d, from, to, paint(m.ink))
            } else {
                dashed(d, from, to, paint(m.ink))
            };
        }
    }
    uprights(d, p, f, &p.upright).restore()
}

/// The lines, each run between gaps joined (or dotted, or dashed).
fn lines(mut d: Painter, p: &Plot, f: Frame) -> Painter {
    for l in &p.lines {
        let axis = if l.right { &p.right } else { &p.left };
        let Some(axis) = axis else { continue };
        let ink = hsla(paint(l.ink));
        #[allow(clippy::cast_precision_loss)]
        let points: Vec<Option<(f32, f32)>> = l
            .values
            .iter()
            .enumerate()
            .map(|(i, v)| v.map(|v| (f.x(p, i as f64), f.y(axis, v))))
            .collect();
        if l.dots {
            for &(x, y) in points.iter().flatten() {
                d = d.fill_color(ink).fill_rect(x - 2.5, y - 2.5, 5.0, 5.0);
            }
            continue;
        }
        d = d
            .stroke_color(ink)
            .line_width(1.5)
            .line_dash(if l.dashed { &DASHES } else { &[] });
        for run in points.split(Option::is_none) {
            let run: Vec<(f32, f32)> = run.iter().flatten().copied().collect();
            match run.as_slice() {
                [] => {}
                [(x, y)] => {
                    d = d.fill_color(ink).fill_rect(x - 1.5, y - 1.5, 3.0, 3.0);
                }
                [(x0, y0), rest @ ..] => {
                    d = d.begin_path().move_to(*x0, *y0);
                    for (x, y) in rest {
                        d = d.line_to(*x, *y);
                    }
                    d = d.stroke();
                }
            }
        }
        d = d.line_dash(&[]);
    }
    d
}

/// The bars, each set side by side in its slot, from zero.
fn bars(mut d: Painter, p: &Plot, f: Frame) -> Painter {
    let Some(axis) = &p.left else { return d };
    if !p.is_bars() {
        return d;
    }
    let zero = f.y(axis, 0.0);
    for (k, set) in p.bars.iter().enumerate() {
        for (i, v) in set.values.iter().enumerate() {
            let Some(v) = v else { continue };
            let (x, bar_w) = f.bar(p, i, k);
            let y = f.y(axis, *v);
            let (top, bottom) = if y < zero { (y, zero) } else { (zero, y) };
            let ink = if *v < 0.0 {
                let ink = hsla(paint(set.below));
                if set.faint_below {
                    ink.opacity(0.55)
                } else {
                    ink
                }
            } else {
                hsla(paint(set.ink))
            };
            d = d
                .fill_color(ink)
                .fill_rect(x, top, bar_w, (bottom - top).max(1.0));
        }
    }
    d
}

/// Upright dashed lines at the marks' slot positions.
fn uprights(mut d: Painter, p: &Plot, f: Frame, marks: &[Mark]) -> Painter {
    for m in marks {
        let x = f.x(p, m.at);
        // A tag sits on the end of its line.
        let top = if m.tag { TAG_H.min(f.y) } else { f.y };
        d = rule(d, (x, top), (x, f.y + f.h), m);
    }
    d
}

/// The line of mark `m` from `a` to `b`: solid under a tag, else dashed.
fn rule(d: Painter, a: (f32, f32), b: (f32, f32), m: &Mark) -> Painter {
    if m.tag {
        return d
            .stroke_color(hsla(paint(m.ink)))
            .line_width(1.0)
            .begin_path()
            .move_to(a.0, a.1)
            .line_to(b.0, b.1)
            .stroke();
    }
    dashed(d, a, b, paint(m.ink))
}

/// The rings, hollow, on the pane.
fn rings(mut d: Painter, p: &Plot, f: Frame) -> Painter {
    let t = theme();
    for r in &p.rings {
        let axis = if r.right { &p.right } else { &p.left };
        let Some(axis) = axis else { continue };
        let (x, y) = (f.x(p, r.at), f.y(axis, r.value));
        d = d
            .begin_path()
            .arc(x, y, 3.0, 0.0, std::f32::consts::TAU)
            .fill_color(hsla(t.background))
            .fill()
            .stroke_color(hsla(paint(r.ink)))
            .line_width(1.5)
            .stroke();
    }
    d
}

/// A dotted line from `a` to `b`.
fn dotted(d: Painter, a: (f32, f32), b: (f32, f32), ink: AdaptiveColor) -> Painter {
    d.stroke_color(hsla(ink))
        .line_width(1.0)
        .line_dash(&[Points(1.0), Points(3.0)])
        .begin_path()
        .move_to(a.0, a.1)
        .line_to(b.0, b.1)
        .stroke()
        .line_dash(&[])
}

/// A dashed line from `a` to `b`.
fn dashed(d: Painter, a: (f32, f32), b: (f32, f32), ink: AdaptiveColor) -> Painter {
    d.stroke_color(hsla(ink))
        .line_width(1.0)
        .line_dash(&DASHES)
        .begin_path()
        .move_to(a.0, a.1)
        .line_to(b.0, b.1)
        .stroke()
        .line_dash(&[])
}

/// A label at `(x, y)`, its left edge there, or its right edge when
/// `right`.
fn label(words: String, (x, y): (f32, f32), ink: AdaptiveColor, right: bool) -> AnyElement {
    let w = measure(&words) + 4.0;
    text(words)
        .absolute()
        .left(px(if right { x - w } else { x }))
        .top(px(y))
        .w(px(w))
        .number_of_lines(1)
        .when(right, |t| t.text_right())
        .text_size(px(LABEL_PX))
        .font_family(|| theme().font_mono.clone().unwrap_or_default())
        .tabular_nums()
        .text_color(move || ink)
        .into_element()
}

/// The side axes' ticks, the labels under the plot and the levels' labels.
fn axis_labels(p: &Plot, f: Frame, (width, _): (f32, f32)) -> AnyElement {
    let axis_ink = theme()
        .color(CHART_TOKENS.axis)
        .unwrap_or(theme().muted_foreground);
    let mut out = Vec::new();
    let half = LABEL_PX * 0.65;
    if let Some(axis) = &p.left {
        for t in &axis.ticks {
            let y = f.y(axis, t.at) - half;
            out.push(label(t.text.clone(), (f.x - 4.0, y), axis_ink, true));
        }
    }
    if let Some(axis) = &p.right {
        for t in &axis.ticks {
            let y = f.y(axis, t.at) - half;
            out.push(label(t.text.clone(), (f.x + f.w + 4.0, y), axis_ink, false));
        }
    }
    // Under the plot, skipping any that would crowd the one before.
    let mut last_end = f32::NEG_INFINITY;
    for t in &p.x_labels {
        let w = measure(&t.text);
        let start = f.x(p, t.at) - w / 2.0;
        // Nor one that would hang over an edge.
        if start < last_end + 6.0 || start < 0.0 || start + w > width {
            continue;
        }
        last_end = start + w;
        out.push(label(
            t.text.clone(),
            (start, f.y + f.h + 2.0),
            axis_ink,
            false,
        ));
    }
    for m in &p.levels {
        let axis = if m.right { &p.right } else { &p.left };
        if let (Some(axis), true, false) = (axis, m.tag, m.label.is_empty()) {
            let x = if m.right { f.x + f.w } else { 0.0 };
            let room = if m.right { width - x } else { f.x };
            let y = f.y(axis, m.at) - TAG_H / 2.0;
            out.push(tag(m.label.clone(), (x, y), room, m.ink));
        } else if let (Some(axis), false) = (axis, m.label.is_empty()) {
            let y = f.y(axis, m.at) - LABEL_PX * 1.4;
            out.push(label(
                m.label.clone(),
                (f.x + f.w - 4.0, y),
                paint(m.ink),
                true,
            ));
        }
    }
    view()
        .absolute()
        .left(px(0.0))
        .top(px(0.0))
        .w_full()
        .h_full()
        .pointer_events(PointerEvents::None)
        .children(out)
        .into_element()
}

/// A label on a filled tag, its left edge at `x`, `wide`.
fn tag(words: String, (x, y): (f32, f32), wide: f32, ink: Ink) -> AnyElement {
    view()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(wide))
        .h(px(TAG_H))
        .items_center()
        .justify_center()
        .rounded_sm()
        .bg(move || paint(ink))
        .child(
            text(words)
                .number_of_lines(1)
                .text_size(px(LABEL_PX))
                .font_weight(FontWeight::MEDIUM)
                .font_family(|| theme().font_mono.clone().unwrap_or_default())
                .tabular_nums()
                .text_color(|| theme().background),
        )
        .into_element()
}

/// The tags over bars, each named for what it means.
fn badges(p: &Plot, f: Frame) -> AnyElement {
    let Some(axis) = p.left.as_ref().filter(|_| p.is_bars()) else {
        return view().into_element();
    };
    let out = p.badges.iter().filter_map(|b| {
        let value = (*p.bars.get(b.set)?.values.get(b.slot)?)?;
        let (x, bar_w) = f.bar(p, b.slot, b.set);
        let (wide, high, ink) = (measure(&b.text) + 10.0, 16.0, b.ink);
        let left = (x + bar_w / 2.0 - wide / 2.0).clamp(f.x, (f.x + f.w - wide).max(f.x));
        Some(
            view()
                .absolute()
                .left(px(left))
                .top(px((f.y(axis, value.max(0.0)) - high - 4.0).max(0.0)))
                .w(px(wide))
                .h(px(high))
                .items_center()
                .justify_center()
                .rounded_sm()
                .bg(move || paint(ink).opacity(0.2))
                .label(SharedString::from(b.name.clone()))
                .tooltip(text(b.name.clone()))
                .child(
                    text(b.text.clone())
                        .text_size(px(LABEL_PX))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || paint(ink)),
                )
                .into_element(),
        )
    });
    view()
        .absolute()
        .left(px(0.0))
        .top(px(0.0))
        .w_full()
        .h_full()
        .pointer_events(PointerEvents::BoxNone)
        .children(out)
        .into_element()
}

/// The labels of upright marks, over the plot, kept apart; the tags in a
/// row of their own over them.
fn upright_labels(p: &Plot, f: Frame, marks: &[Mark]) -> AnyElement {
    let mut sorted: Vec<&Mark> = marks
        .iter()
        .filter(|m| !m.tag && !m.label.is_empty())
        .collect();
    sorted.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut last_end = f32::NEG_INFINITY;
    let mut out = Vec::new();
    for m in sorted {
        let w = measure(&m.label);
        let start = (f.x(p, m.at) - w / 2.0)
            .max(f.x)
            .min(f.x + f.w - w)
            .max(last_end + 4.0);
        last_end = start + w;
        out.push(label(
            m.label.clone(),
            (start, f.y - LABEL_PX * 1.35),
            paint(m.ink),
            false,
        ));
    }
    for m in marks.iter().filter(|m| m.tag && !m.label.is_empty()) {
        let wide = measure(&m.label) + 14.0;
        let left = (f.x(p, m.at) - wide / 2.0).clamp(f.x, (f.x + f.w - wide).max(f.x));
        out.push(tag(m.label.clone(), (left, 0.0), wide, m.ink));
    }
    view()
        .absolute()
        .left(px(0.0))
        .top(px(0.0))
        .w_full()
        .h_full()
        .pointer_events(PointerEvents::None)
        .children(out)
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plot() -> Plot {
        Plot {
            slots: 5,
            lines: vec![Series {
                values: vec![Some(1.0), Some(2.0), None, Some(4.0), Some(5.0)],
                ..Series::default()
            }],
            left: Some(Axis {
                lo: 0.0,
                hi: 10.0,
                ticks: vec![Tick {
                    at: 5.0,
                    text: "5".into(),
                }],
            }),
            live: vec![Mark {
                at: 2.0,
                label: "LTP 24,000.00".into(),
                ..Mark::default()
            }],
            ..Plot::default()
        }
    }

    #[test]
    fn a_plot_round_trips_through_json() {
        let p = plot();
        let json = serde_json::to_value(&p).unwrap();
        assert_eq!(json["live"][0]["ink"], "ink");
        assert_eq!(serde_json::from_value::<Plot>(json).unwrap(), p);
    }

    #[test]
    fn the_still_part_leaves_out_the_live_marks_only() {
        let p = plot();
        let mut moved = p.clone();
        moved.live[0].at = 3.0;
        moved.live[0].label = "LTP 24,010.00".into();
        // A tick that moves only the live marks leaves the still drawing.
        assert_eq!(p.still(), moved.still());
        assert!(p.still().live.is_empty());
        assert_eq!(p.still().lines, p.lines);
    }

    #[test]
    fn the_box_leaves_room_for_the_axes_and_maps_values() {
        let p = plot();
        let f = Frame::of(&p, (400.0, 200.0), |t| 6.0 * t.len() as f32);
        assert_eq!(f.x, AXIS_W);
        assert_eq!(f.y, TOP_H);
        assert_eq!(f.w, 400.0 - AXIS_W - 8.0);
        assert_eq!(f.h, 200.0 - TOP_H - BOTTOM_H);
        let axis = p.left.as_ref().unwrap();
        assert_eq!(f.y(axis, 10.0), f.y);
        assert_eq!(f.y(axis, 0.0), f.y + f.h);
        // Lines run edge to edge; bars sit mid-slot.
        assert_eq!(f.x(&p, 0.0), f.x);
        assert_eq!(f.x(&p, 4.0), f.x + f.w);
        let bars = Plot {
            lines: Vec::new(),
            bars: vec![BarSet::default()],
            ..p
        };
        assert!(bars.is_bars());
        assert_eq!(bars.x_of_first(), f.x + f.w / 10.0);
    }

    #[test]
    fn a_slots_bars_stand_together_in_its_middle() {
        let p = Plot {
            slots: 2,
            bars: vec![BarSet::default(), BarSet::default()],
            ..Plot::default()
        };
        let f = Frame {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 100.0,
        };
        // Wide slots: bars no wider than the most, a point apart, either
        // side of the slot's middle.
        let (a, w) = f.bar(&p, 0, 0);
        let (b, _) = f.bar(&p, 0, 1);
        assert_eq!(w, BAR_MOST);
        assert_eq!(b - a, BAR_MOST + 1.0);
        assert!((a + (2.0 * w + 1.0) / 2.0 - 100.0).abs() <= 1.0);
        // Narrow ones: never thinner than a point, never into the next.
        let many = Plot { slots: 100, ..p };
        let (last, w) = f.bar(&many, 0, 1);
        assert!(w >= 1.0 && last + w <= f.bar(&many, 1, 0).0);
    }

    #[test]
    fn a_tag_has_a_row_of_its_own_over_the_plot() {
        let mut p = plot();
        p.live[0].tag = true;
        let area = (400.0, 200.0);
        assert_eq!(Frame::of(&p, area, |_| 6.0).y, 6.0 + TAGS_H);
        p.upright.push(Mark {
            label: "Max pain 24,000".into(),
            ..Mark::default()
        });
        assert_eq!(Frame::of(&p, area, |_| 6.0).y, TOP_H + TAGS_H);
    }

    impl Plot {
        fn x_of_first(&self) -> f32 {
            let f = Frame::of(self, (400.0, 200.0), |t| 6.0 * t.len() as f32);
            f.x(self, 0.0)
        }
    }
}
