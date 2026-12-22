//! The candle chart with no UI: its zoom, pan, tool, drawings and pointer,
//! how candles and prices map to the chart's area, which candles show,
//! the price grid, the time labels, the drawings as shapes and what the
//! crosshair reads.
//!
//! The chart widget and the Scalper's three charts each keep a
//! [`ChartState`]. The screen that draws a chart tells the state its size
//! and what the pointer does (a wheel, a grab and drag, a hover, a right
//! click); the state answers with the [`View`] the screen draws in, worked
//! out here on the same sums as the GPUI Kit chart this replaced, with the
//! same limits (a candle from [`MIN_BAR`] to [`MAX_BAR`] wide, the pan held
//! a little past either end). Drawings are kept in the core's saved-drawing
//! format, anchored to candle times and prices, so they stay on their bars
//! when the chart pans, zooms or the layout reloads.
//!
//! Every label is worded here, in en-IN; the screen only draws.

use flinttrade_core::Decimal;
use flinttrade_core::chart::drawing::{
    Drawing, DrawingSet, Figure, Point as Anchor, Segment, normalise,
};
use flinttrade_view::en_in;
use serde_json::{Value, json};

use crate::candles::{Candle, PRICE_PLACES, Series, decimal};
use crate::plot_scale::nice_step;

/// The price axis's width at the standard text size.
pub const AXIS_W: f32 = 70.0;
/// The time axis's height at the standard text size.
pub const TIME_H: f32 = 20.0;
/// The axis labels' size at the standard text size.
pub const LABEL_PX: f32 = 11.0;
/// The narrowest a candle is drawn.
pub const MIN_BAR: f32 = 1.5;
/// The widest a candle is drawn.
pub const MAX_BAR: f32 = 40.0;
/// A candle's width before the chart is zoomed.
pub const DEFAULT_BAR: f32 = 8.0;
/// How far one line of a mouse wheel turns, in points.
pub const WHEEL_LINE: f32 = 20.0;
/// The area a chart is worked out for before its screen gives its size.
const FIRST_AREA: (f32, f32) = (800.0, 400.0);

/// What a press on the chart does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tool {
    /// A drag pans.
    #[default]
    Pan,
    /// Two presses draw a trend line.
    Trend,
    /// A press draws a horizontal line.
    HLine,
}

/// How candles and prices map to the chart's area: the plot is its top
/// left, `w` by `h`, the axes to its right and under it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct View {
    /// The plot's width.
    pub w: f32,
    /// The plot's height.
    pub h: f32,
    /// The candle index at the plot's left edge (fractional).
    pub first: f64,
    /// A candle's width.
    pub bar_w: f32,
    /// The price at the plot's bottom.
    pub lo: f64,
    /// The price at its top.
    pub hi: f64,
}

impl View {
    /// The x of the middle of candle `index`.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn x(&self, index: f64) -> f32 {
        ((index - self.first) as f32 + 0.5) * self.bar_w
    }

    /// The y of `price`.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn y(&self, price: f64) -> f32 {
        self.h * ((self.hi - price) / (self.hi - self.lo)) as f32
    }

    /// The candle index (fractional) at `x`.
    #[must_use]
    pub fn index(&self, x: f32) -> f64 {
        self.first + f64::from(x / self.bar_w) - 0.5
    }

    /// The price at `y`.
    #[must_use]
    pub fn price(&self, y: f32) -> f64 {
        let h = f64::from(self.h).max(1.0);
        self.hi - f64::from(y) / h * (self.hi - self.lo)
    }

    /// Whether `(x, y)` is on the plot.
    #[must_use]
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        (0.0..self.w).contains(&x) && (0.0..self.h).contains(&y)
    }
}

/// What a chart shows of its candles: the view, and which candles fall in
/// it (`candles[from..to]`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    /// The view.
    pub view: View,
    /// The first candle shown, by its place in the series.
    pub from: usize,
    /// One past the last.
    pub to: usize,
}

impl Frame {
    /// The candles shown, each with its index.
    pub fn shown<'a>(&self, series: &'a Series) -> impl Iterator<Item = (f64, &'a Candle)> + 'a {
        let (from, base) = (self.from, series.first_index);
        series.candles[self.from..self.to]
            .iter()
            .enumerate()
            .map(move |(k, c)| (index_at(base, from + k), c))
    }

    /// Whether the series' newest candle is shown: the one the live price
    /// still moves.
    #[must_use]
    pub fn newest_shown(&self, series: &Series) -> bool {
        self.to == series.candles.len() && self.from < self.to
    }
}

/// The index of the candle `k` places into a series that starts at `base`.
#[allow(clippy::cast_precision_loss)]
fn index_at(base: u64, k: usize) -> f64 {
    base as f64 + k as f64
}

/// A drawing in chart terms, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// A horizontal line at a price, with its tag.
    HLine(f64, String),
    /// A line from one (index, price) to another.
    Segment((f64, f64), (f64, f64)),
}

/// What the crosshair reads where the pointer is.
#[derive(Clone, Debug, PartialEq)]
pub struct Readout {
    /// Where the pointer is on the plot.
    pub at: (f32, f32),
    /// The price there, worded.
    pub price: String,
    /// When the candle under it opened, worded, if there is one.
    pub time: Option<String>,
}

/// One chart's zoom, pan, tool, drawings and pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartState {
    bar_w: f32,
    /// Candles between the newest one and the right edge; zero follows
    /// the latest.
    right_offset: f32,
    tool: Tool,
    drawings: Vec<Drawing>,
    next_id: u64,
    /// The first end of a trend line being drawn, as (index, price).
    pending: Option<(f64, f64)>,
    /// Where the pointer is over the chart's area.
    hover: Option<(f32, f32)>,
    /// The pan when a drag began.
    drag: Option<f32>,
    area: (f32, f32),
    scale: f32,
}

impl Default for ChartState {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ChartState {
    /// A chart restored from `saved` (as [`Self::saved_state`] wrote it).
    /// What cannot be read starts clean.
    #[must_use]
    pub fn new(saved: Option<&Value>) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        let bar_w = saved
            .and_then(|v| v.get("bar_w")?.as_f64())
            .map_or(DEFAULT_BAR, |w| (w as f32).clamp(MIN_BAR, MAX_BAR));
        let drawings = saved
            .and_then(|v| v.get("drawings"))
            .map(|v| normalise(&v.to_string()).set.drawings)
            .unwrap_or_default();
        let next_id = drawings
            .iter()
            .filter_map(|d| d.id.strip_prefix('d')?.parse::<u64>().ok())
            .max()
            .map_or(1, |n| n + 1);
        Self {
            bar_w,
            right_offset: 0.0,
            tool: Tool::Pan,
            drawings,
            next_id,
            pending: None,
            hover: None,
            drag: None,
            area: FIRST_AREA,
            scale: 1.0,
        }
    }

    /// The zoom and the drawings, to save and pass back to [`Self::new`].
    #[must_use]
    pub fn saved_state(&self) -> Value {
        json!({
            "bar_w": self.bar_w,
            "drawings": DrawingSet::new(self.drawings.clone()),
        })
    }

    /// The drawings, oldest first.
    #[must_use]
    pub fn drawings(&self) -> &[Drawing] {
        &self.drawings
    }

    /// A candle's width.
    #[must_use]
    pub const fn bar_w(&self) -> f32 {
        self.bar_w
    }

    /// Candles between the newest one and the right edge.
    #[must_use]
    pub const fn right_offset(&self) -> f32 {
        self.right_offset
    }

    /// The tool in use.
    #[must_use]
    pub const fn tool(&self) -> Tool {
        self.tool
    }

    /// The first end of a trend line being drawn, as (index, price).
    #[must_use]
    pub const fn pending(&self) -> Option<(f64, f64)> {
        self.pending
    }

    /// The axes' labels' size.
    #[must_use]
    pub fn label_px(&self) -> f32 {
        LABEL_PX * self.scale
    }

    /// The price axis's width.
    #[must_use]
    pub fn axis_w(&self) -> f32 {
        AXIS_W * self.scale
    }

    /// The time axis's height.
    #[must_use]
    pub fn time_h(&self) -> f32 {
        TIME_H * self.scale
    }

    /// The chart's area, as its screen gave it.
    #[must_use]
    pub const fn area(&self) -> (f32, f32) {
        self.area
    }

    /// The screen gave the chart's area; whether it changed.
    pub fn set_area(&mut self, w: f32, h: f32) -> bool {
        let area = (w.max(0.0), h.max(0.0));
        if area == self.area || !(w.is_finite() && h.is_finite()) {
            return false;
        }
        self.area = area;
        true
    }

    /// Scales the axes and their labels, 1 at the standard text size.
    pub fn set_scale(&mut self, scale: f32) {
        self.scale = scale.clamp(0.5, 2.0);
    }

    /// Picks `tool`, dropping a trend line half drawn.
    pub fn set_tool(&mut self, tool: Tool) {
        self.tool = tool;
        self.pending = None;
    }

    /// Takes every drawing away; whether there were any.
    pub fn clear(&mut self) -> bool {
        self.pending = None;
        let had = !self.drawings.is_empty();
        self.drawings.clear();
        had
    }

    /// Back to the latest candle.
    pub fn latest(&mut self) {
        self.right_offset = 0.0;
    }

    /// The plot's size in the chart's area.
    fn plot(&self) -> (f32, f32) {
        let (w, h) = self.area;
        ((w - self.axis_w()).max(10.0), (h - self.time_h()).max(10.0))
    }

    /// What the chart shows of `series` now.
    #[must_use]
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    pub fn frame(&self, series: &Series) -> Frame {
        let (w, h) = self.plot();
        let candles = series.candles.as_slice();
        let base = series.first_index as f64;
        let visible = f64::from(w / self.bar_w);
        let right = series.end() - f64::from(self.right_offset);
        let first = right - visible;
        let from = (first.floor() - base).max(0.0) as usize;
        let to = ((right.ceil() - base).max(0.0) as usize).min(candles.len());
        let from = from.min(to);
        let (mut lo, mut hi) = candles[from..to]
            .iter()
            .fold((f64::MAX, f64::MIN), |(l, h), c| {
                (l.min(c.low), h.max(c.high))
            });
        if lo > hi {
            (lo, hi) = (series.last - 50.0, series.last + 50.0);
        }
        let pad = ((hi - lo) * 0.08).max(1.0);
        Frame {
            view: View {
                w,
                h,
                first,
                bar_w: self.bar_w,
                lo: lo - pad,
                hi: hi + pad,
            },
            from,
            to,
        }
    }

    /// A wheel turned by `(dx, dy)` points, as the web gives it (positive
    /// down and right): up and down zoom, sideways pans. Whether the zoom,
    /// which is saved, changed.
    pub fn wheel(&mut self, series: &Series, dx: f32, dy: f32) -> bool {
        // The GPUI Kit chart read GPUI's deltas, which move the content:
        // the other way round.
        let (dx, dy) = (-dx, -dy);
        if !(dx.is_finite() && dy.is_finite()) {
            return false;
        }
        if dy.abs() >= dx.abs() {
            let before = self.bar_w;
            self.bar_w = (self.bar_w * (dy * 0.002).exp()).clamp(MIN_BAR, MAX_BAR);
            self.right_offset = self.clamp_offset(series, self.right_offset);
            (self.bar_w - before).abs() > f32::EPSILON
        } else {
            self.right_offset = self.clamp_offset(series, self.right_offset + dx / self.bar_w);
            false
        }
    }

    /// The pointer went down at `at` in the chart's area: a drag starts,
    /// or the tool draws. Whether the drawings, which are saved, changed.
    pub fn grab(&mut self, series: &Series, at: (f32, f32)) -> bool {
        let view = self.frame(series).view;
        if !view.contains(at) {
            return false;
        }
        let point = (view.index(at.0), view.price(at.1));
        match self.tool {
            Tool::Pan => {
                self.drag = Some(self.right_offset);
                false
            }
            Tool::HLine => {
                self.add(Figure::HLine(decimal(point.1)));
                true
            }
            Tool::Trend => match self.pending.take() {
                None => {
                    self.pending = Some(point);
                    false
                }
                Some(a) => match (anchor(series, a), anchor(series, point)) {
                    (Some(p1), Some(p2)) => {
                        self.add(Figure::Trendline(Segment { p1, p2 }));
                        true
                    }
                    _ => false,
                },
            },
        }
    }

    /// The pointer, held down since [`Self::grab`], moved `dx` points
    /// sideways from there: a drag pans.
    pub fn drag_by(&mut self, series: &Series, dx: f32) {
        if let Some(from) = self.drag
            && dx.is_finite()
        {
            self.right_offset = self.clamp_offset(series, from + dx / self.bar_w);
        }
    }

    /// The pointer came up.
    pub fn release(&mut self) {
        self.drag = None;
    }

    /// The pointer is at `at` over the chart's area, or left it.
    pub fn hover(&mut self, at: Option<(f32, f32)>) {
        self.hover = at.filter(|(x, y)| x.is_finite() && y.is_finite());
    }

    /// A right click: a trend line half drawn is dropped.
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// What the crosshair reads, while the pointer is on the plot.
    #[must_use]
    pub fn readout(&self, series: &Series) -> Option<Readout> {
        let at = self.hover?;
        let view = self.frame(series).view;
        if !view.contains(at) {
            return None;
        }
        let index = view.index(at.0).round();
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let candle = (index >= 0.0)
            .then(|| (index as u64).checked_sub(series.first_index))
            .flatten()
            .and_then(|k| series.candles.get(usize::try_from(k).ok()?));
        Some(Readout {
            at,
            price: price_label(view.price(at.1)),
            time: candle.map(|c| en_in::date_time(c.time)),
        })
    }

    fn add(&mut self, figure: Figure) {
        self.drawings.push(Drawing {
            id: format!("d{}", self.next_id),
            figure,
            hidden: None,
            locked: None,
            style: None,
        });
        self.next_id += 1;
    }

    /// `offset` held so that a little of the chart always shows.
    #[allow(clippy::cast_precision_loss)]
    fn clamp_offset(&self, series: &Series, offset: f32) -> f32 {
        let total = series.candles.len() as f32;
        let visible = self.plot().0 / self.bar_w;
        offset.clamp(-visible * 0.3, (total - visible * 0.2).max(0.0))
    }
}

/// The saved anchor of a point at (index, price).
fn anchor(series: &Series, at: (f64, f64)) -> Option<Anchor> {
    Some(Anchor {
        time: series.time_at(at.0)?,
        price: decimal(at.1),
    })
}

fn float(value: Decimal) -> f64 {
    f64::try_from(value).unwrap_or_default()
}

/// A price on the axis: `24,012.35`.
#[must_use]
pub fn price_label(value: f64) -> String {
    en_in::number(decimal(value), PRICE_PLACES)
}

/// The drawings shown on `series`, as shapes: hidden ones and the kinds
/// this chart does not draw are left out.
#[must_use]
pub fn shapes(series: &Series, drawings: &[Drawing]) -> Vec<Shape> {
    let point = |p: &Anchor| Some((series.index_of(p.time)?, float(p.price)));
    drawings
        .iter()
        .filter(|d| d.hidden != Some(true))
        .filter_map(|d| match &d.figure {
            Figure::HLine(price) => Some(Shape::HLine(
                float(*price),
                en_in::number(*price, PRICE_PLACES),
            )),
            Figure::Trendline(s) => Some(Shape::Segment(point(&s.p1)?, point(&s.p2)?)),
            _ => None,
        })
        .collect()
}

/// The price grid of `view`: round levels about a sixth of the plot
/// apart, each worded.
#[must_use]
pub fn grid(view: &View) -> Vec<(f64, String)> {
    let step = nice_step((view.hi - view.lo) / 6.0);
    let mut out = Vec::new();
    let mut level = (view.lo / step).ceil() * step;
    while level < view.hi && out.len() < 64 {
        out.push((level, price_label(level)));
        level += step;
    }
    out
}

/// The time labels under `frame`: every few candles, at least 90 points
/// apart at text size `scale`. A label shows the date where the day
/// changes and the time otherwise.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn time_labels(series: &Series, view: &View, scale: f32) -> Vec<(f64, String)> {
    let candles = series.candles.as_slice();
    let base = series.first_index;
    let right = view.first + f64::from(view.w / view.bar_w);
    let every = ((90.0 * scale / view.bar_w).ceil() as u64).max(1);
    let mut idx = (view.first.max(base as f64) as u64).div_ceil(every) * every;
    let mut last_date = None;
    let mut out = Vec::new();
    while (idx as f64) < right {
        let Some(candle) = idx
            .checked_sub(base)
            .and_then(|k| candles.get(usize::try_from(k).ok()?))
        else {
            break;
        };
        let date = candle.time.date();
        let label = if last_date.is_some_and(|d| d == date) {
            en_in::time_hm(candle.time.time())
        } else {
            en_in::date(date)
        };
        last_date = Some(date);
        out.push((idx as f64, label));
        idx += every;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_core::ist::IstDateTime;
    use std::rc::Rc;
    use time::{Date, Month, Time};

    fn at(day: u8, h: u8, m: u8) -> IstDateTime {
        IstDateTime::new(
            Date::from_calendar_date(2026, Month::December, day).expect("date"),
            Time::from_hms(h, m, 0).expect("time"),
        )
    }

    /// Two sessions of three one-minute candles, with a night between them.
    fn series() -> Series {
        let candle = |time| Candle {
            time,
            open: 100.0,
            high: 101.0,
            low: 99.0,
            close: 100.5,
            volume: 75,
        };
        Series {
            candles: Rc::new(vec![
                candle(at(14, 15, 27)),
                candle(at(14, 15, 28)),
                candle(at(14, 15, 29)),
                candle(at(15, 10, 1)),
                candle(at(15, 10, 2)),
                candle(at(15, 10, 3)),
            ]),
            first_index: 10,
            last: 100.5,
            bar_seconds: 60,
        }
    }

    /// A day of `n` one-minute candles from 10:00, rising a rupee each.
    fn day(n: usize) -> Series {
        let candles = (0..n)
            .map(|k| {
                let p = 24_000.0 + k as f64;
                Candle {
                    time: IstDateTime::new(
                        Date::from_calendar_date(2026, Month::December, 14).expect("date"),
                        Time::from_hms(10 + (k / 60) as u8, (k % 60) as u8, 0).expect("time"),
                    ),
                    open: p,
                    high: p + 2.0,
                    low: p - 2.0,
                    close: p + 1.0,
                    volume: 75 * (k as u64 + 1),
                }
            })
            .collect();
        Series {
            candles: Rc::new(candles),
            first_index: 0,
            last: 24_000.0 + n as f64,
            bar_seconds: 60,
        }
    }

    #[test]
    fn drawings_survive_saving_and_restoring() {
        let s = series();
        let mut chart = ChartState::new(None);
        chart.add(Figure::HLine(decimal(24_010.55)));
        let p1 = anchor(&s, (11.0, 100.25)).expect("anchor");
        let p2 = anchor(&s, (14.0, 101.0)).expect("anchor");
        chart.add(Figure::Trendline(Segment { p1, p2 }));
        chart.bar_w = 12.0;
        let restored = ChartState::new(Some(&chart.saved_state()));
        assert_eq!(restored.drawings(), chart.drawings());
        assert_eq!(restored.bar_w(), 12.0);
        assert_eq!(restored.next_id, 3);
        assert_eq!(
            shapes(&s, restored.drawings()),
            vec![
                Shape::HLine(24_010.55, "24,010.55".into()),
                Shape::Segment((11.0, 100.25), (14.0, 101.0))
            ]
        );
    }

    #[test]
    fn unreadable_saved_state_starts_clean() {
        let chart = ChartState::new(Some(&json!({ "bar_w": "wide", "drawings": 7 })));
        assert!(chart.drawings().is_empty());
        assert_eq!(chart.bar_w(), DEFAULT_BAR);
        // A zoom past the limits is held to them.
        assert_eq!(
            ChartState::new(Some(&json!({ "bar_w": 400.0 }))).bar_w(),
            MAX_BAR
        );
    }

    #[test]
    fn labels_are_en_in() {
        assert_eq!(price_label(24_012.346), "24,012.35");
        assert_eq!(price_label(123_456.0), "1,23,456.00");
    }

    #[test]
    fn the_view_maps_back_and_forth() {
        let view = View {
            w: 800.0,
            h: 400.0,
            first: 100.0,
            bar_w: 8.0,
            lo: 23_900.0,
            hi: 24_100.0,
        };
        assert!((view.index(view.x(137.0)) - 137.0).abs() < 1e-3);
        assert!((view.price(view.y(24_012.0)) - 24_012.0).abs() < 1e-2);
        assert!(view.contains((0.0, 0.0)));
        assert!(!view.contains((800.0, 10.0)));
        assert!(!view.contains((10.0, -1.0)));
    }

    #[test]
    fn grid_steps_are_round_and_worded() {
        let view = View {
            w: 800.0,
            h: 400.0,
            first: 0.0,
            bar_w: 8.0,
            lo: 23_990.0,
            hi: 24_110.0,
        };
        let levels = grid(&view);
        assert_eq!(
            levels,
            [24_000.0, 24_020.0, 24_040.0, 24_060.0, 24_080.0, 24_100.0]
                .map(|l| (l, price_label(l)))
                .to_vec()
        );
        assert_eq!(levels[0].1, "24,000.00");
    }

    #[test]
    fn the_frame_follows_the_latest_and_shows_what_fits() {
        let s = day(300);
        let mut chart = ChartState::new(None);
        assert!(chart.set_area(800.0 + AXIS_W, 400.0 + TIME_H));
        assert!(!chart.set_area(800.0 + AXIS_W, 400.0 + TIME_H));
        let f = chart.frame(&s);
        assert_eq!((f.view.w, f.view.h), (800.0, 400.0));
        // 800 points of 8-point candles: the last 100, the newest at the
        // right edge.
        assert_eq!(f.to, 300);
        assert_eq!(f.from, 200);
        assert!(f.newest_shown(&s));
        assert_eq!(f.view.first, 200.0);
        assert_eq!(f.shown(&s).next().map(|(i, _)| i), Some(200.0));
        // The prices span the candles shown, padded.
        assert!(f.view.lo < 24_198.0 && f.view.hi > 24_301.0);
    }

    #[test]
    fn a_wheel_zooms_within_the_limits_and_a_sideways_one_pans() {
        let s = day(300);
        let mut chart = ChartState::new(None);
        let before = chart.frame(&s);
        // Up (as the web gives it, negative) zooms in: fewer candles show.
        assert!(chart.wheel(&s, 0.0, -100.0));
        assert!(chart.bar_w() > DEFAULT_BAR);
        let zoomed = chart.frame(&s);
        assert!(zoomed.to - zoomed.from < before.to - before.from);
        for _ in 0..50 {
            chart.wheel(&s, 0.0, -400.0);
        }
        assert_eq!(chart.bar_w(), MAX_BAR);
        assert!(!chart.wheel(&s, 0.0, -400.0), "no change past the limit");
        for _ in 0..50 {
            chart.wheel(&s, 0.0, 400.0);
        }
        assert_eq!(chart.bar_w(), MIN_BAR);
        // Sideways pans and leaves the zoom.
        let mut chart = ChartState::new(None);
        assert!(!chart.wheel(&s, -80.0, 0.0));
        assert_eq!(chart.right_offset(), 10.0);
        assert!(!chart.frame(&s).newest_shown(&s));
        assert_eq!(chart.frame(&s).to, 290);
        chart.latest();
        assert_eq!(chart.frame(&s).to, 300);
    }

    #[test]
    fn a_drag_pans_from_where_it_began_and_is_held_at_the_ends() {
        let s = day(300);
        let mut chart = ChartState::new(None);
        chart.set_area(800.0 + AXIS_W, 400.0 + TIME_H);
        assert!(!chart.grab(&s, (400.0, 200.0)));
        chart.drag_by(&s, 80.0);
        assert_eq!(chart.right_offset(), 10.0);
        chart.drag_by(&s, 40.0);
        assert_eq!(chart.right_offset(), 5.0, "from the drag's start");
        // Far to the right: held so a fifth of the plot still shows.
        chart.drag_by(&s, 1e6);
        assert_eq!(chart.right_offset(), 300.0 - 100.0 * 0.2);
        // Far to the left: no more than three tenths of the plot empty.
        chart.drag_by(&s, -1e6);
        let held = chart.right_offset();
        assert!((held + 30.0).abs() < 1e-3, "{held}");
        chart.release();
        chart.drag_by(&s, 80.0);
        assert_eq!(chart.right_offset(), held, "no drag after the release");
        // A press off the plot (on the axis) starts nothing.
        assert!(!chart.grab(&s, (850.0, 200.0)));
        chart.drag_by(&s, 80.0);
        assert_eq!(chart.right_offset(), held);
    }

    #[test]
    fn the_tools_draw_where_they_are_pressed() {
        let s = day(300);
        let mut chart = ChartState::new(None);
        chart.set_area(800.0 + AXIS_W, 400.0 + TIME_H);
        let view = chart.frame(&s).view;
        chart.set_tool(Tool::HLine);
        assert!(chart.grab(&s, (100.0, view.y(24_250.0))));
        assert!(matches!(
            chart.drawings()[0].figure,
            Figure::HLine(p) if (float(p) - 24_250.0).abs() < 0.01
        ));
        chart.set_tool(Tool::Trend);
        assert!(!chart.grab(&s, (view.x(210.0), view.y(24_210.0))));
        assert!(chart.pending().is_some());
        // A right click drops the half-drawn line.
        chart.cancel();
        assert!(chart.pending().is_none());
        assert!(!chart.grab(&s, (view.x(210.0), view.y(24_210.0))));
        assert!(chart.grab(&s, (view.x(250.0), view.y(24_250.0))));
        assert_eq!(chart.drawings().len(), 2);
        let shapes = shapes(&s, chart.drawings());
        let Shape::Segment(a, b) = shapes[1] else {
            panic!("a trend line: {shapes:?}");
        };
        assert_eq!((a.0, b.0), (210.0, 250.0));
        assert!((a.1 - 24_210.0).abs() < 0.1 && (b.1 - 24_250.0).abs() < 0.1);
        // Picking a tool drops a half-drawn line too; clearing takes all.
        chart.grab(&s, (view.x(260.0), view.y(24_260.0)));
        chart.set_tool(Tool::Pan);
        assert!(chart.pending().is_none());
        assert!(chart.clear());
        assert!(!chart.clear());
    }

    #[test]
    fn the_crosshair_reads_the_price_and_the_candle_under_it() {
        let s = day(300);
        let mut chart = ChartState::new(None);
        chart.set_area(800.0 + AXIS_W, 400.0 + TIME_H);
        let view = chart.frame(&s).view;
        assert_eq!(chart.readout(&s), None);
        chart.hover(Some((view.x(250.0), view.y(24_255.0))));
        let read = chart.readout(&s).expect("on the plot");
        assert_eq!(read.price, "24,255.00");
        // Candle 250 opened at 14:10 on 14 Dec.
        assert_eq!(read.time.as_deref(), Some("14 Dec 2026, 14:10 IST"));
        // Off the plot (on the price axis): nothing.
        chart.hover(Some((820.0, 100.0)));
        assert_eq!(chart.readout(&s), None);
        chart.hover(None);
        assert_eq!(chart.readout(&s), None);
    }

    #[test]
    fn time_labels_show_the_day_where_it_changes() {
        let s = series();
        let view = View {
            w: 800.0,
            h: 400.0,
            first: 9.5,
            bar_w: 100.0,
            lo: 98.0,
            hi: 102.0,
        };
        let labels: Vec<String> = time_labels(&s, &view, 1.0)
            .into_iter()
            .map(|(_, l)| l)
            .collect();
        assert_eq!(
            labels,
            [
                "14 Dec 2026",
                "15:28",
                "15:29",
                "15 Dec 2026",
                "10:02",
                "10:03"
            ]
        );
    }
}
