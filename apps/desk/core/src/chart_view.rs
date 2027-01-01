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
use flinttrade_core::indicators;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::en_in;
use flinttrade_view::words::desk;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::candles::{Candle, PRICE_PLACES, Series, decimal, decimal_at};
use crate::plot_scale::nice_step;

/// The price axis's width at the standard text size.
pub const AXIS_W: f32 = 70.0;
/// The time axis's height at the standard text size.
pub const TIME_H: f32 = 26.0;
/// The axis labels' size at the standard text size.
pub const LABEL_PX: f32 = 12.0;
/// The narrowest a candle is drawn.
pub const MIN_BAR: f32 = 1.5;
/// The widest a candle is drawn.
pub const MAX_BAR: f32 = 40.0;
/// A candle's width before the chart is zoomed.
pub const DEFAULT_BAR: f32 = 7.0;
/// How far one line of a mouse wheel turns, in points.
pub const WHEEL_LINE: f32 = 20.0;
/// How many changes to the drawings can be undone.
const UNDO_STEPS: usize = 50;
/// How near a candle's price a drawing's point is before a magnet takes it
/// there.
const MAGNET: f32 = 14.0;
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
    /// Two presses draw a line that runs on to the right.
    Ray,
    /// A press draws a horizontal line.
    HLine,
    /// Two presses draw a box.
    Rect,
    /// Two presses draw the Fibonacci levels between two prices.
    Fib,
    /// Two presses measure the move between two points.
    Measure,
}

/// How a chart draws its prices.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    /// Filled candles.
    #[default]
    Candles,
    /// Candles whose rises are outlines.
    Hollow,
    /// A line through the closes.
    Line,
    /// A line through the closes with a wash under it.
    Area,
}

impl Style {
    /// Every style, in the order the chart offers them.
    pub const ALL: [Self; 4] = [Self::Candles, Self::Hollow, Self::Line, Self::Area];
}

/// An indicator drawn over the prices.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Study {
    /// The volume-weighted average price, from each day's first candle.
    Vwap,
    /// The exponential average of 9 closes.
    Ema9,
    /// The exponential average of 21 closes.
    Ema21,
    /// The simple average of 50 closes.
    Sma50,
    /// The 20-candle average with a band two deviations either side.
    Bollinger,
    /// The volume-weighted average price with a band one and two deviations
    /// either side.
    VwapBands,
    /// The day before's pivot levels, the classic way.
    Pivots,
    /// The same by Fibonacci's ratios.
    PivotsFibonacci,
    /// The same by Woodie's rule.
    PivotsWoodie,
    /// The same by Camarilla's.
    PivotsCamarilla,
    /// The same by DeMark's.
    PivotsDemark,
    /// The shapes candles make, marked and named.
    Patterns,
    /// The days that opened away from the close before.
    Gaps,
    /// Which way several candle lengths point.
    Frames,
}

impl Study {
    /// Every indicator, in the order the chart offers them.
    pub const ALL: [Self; 14] = [
        Self::Vwap,
        Self::Ema9,
        Self::Ema21,
        Self::Sma50,
        Self::Bollinger,
        Self::VwapBands,
        Self::Pivots,
        Self::PivotsFibonacci,
        Self::PivotsWoodie,
        Self::PivotsCamarilla,
        Self::PivotsDemark,
        Self::Patterns,
        Self::Gaps,
        Self::Frames,
    ];

    /// How its pivot levels are worked out, for those that draw them.
    #[must_use]
    pub const fn pivots(self) -> Option<indicators::PivotMethod> {
        use indicators::PivotMethod as M;
        match self {
            Self::Pivots => Some(M::Standard),
            Self::PivotsFibonacci => Some(M::Fibonacci),
            Self::PivotsWoodie => Some(M::Woodie),
            Self::PivotsCamarilla => Some(M::Camarilla),
            Self::PivotsDemark => Some(M::Demark),
            _ => None,
        }
    }

    /// Its colour's step.
    #[must_use]
    pub fn colour(self) -> usize {
        self.index() % COLOURS
    }

    /// Its place in [`Self::ALL`], which is also its name's.
    #[must_use]
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    /// Its lines over `candles`, a value a candle, not a number where there
    /// are too few candles behind it. The first is the one a legend reads.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn lines(self, candles: &[Candle]) -> Vec<Vec<f64>> {
        let close: Vec<f64> = candles.iter().map(|c| c.close).collect();
        let one = |line: Result<Vec<f64>, _>| line.map(|l| vec![l]).unwrap_or_default();
        let session = || {
            let high: Vec<f64> = candles.iter().map(|c| c.high).collect();
            let low: Vec<f64> = candles.iter().map(|c| c.low).collect();
            let volume: Vec<f64> = candles.iter().map(|c| c.volume as f64).collect();
            let days: Vec<bool> = candles
                .iter()
                .enumerate()
                .map(|(k, c)| k == 0 || candles[k - 1].time.date() != c.time.date())
                .collect();
            (high, low, volume, days)
        };
        match self {
            Self::Ema9 => one(indicators::ema(&close, 9)),
            Self::Ema21 => one(indicators::ema(&close, 21)),
            Self::Sma50 => one(indicators::sma(&close, 50)),
            Self::Bollinger => indicators::bollinger_bands(&close, 20, 2.0)
                .map(|(over, middle, under)| vec![middle, over, under])
                .unwrap_or_default(),
            Self::Vwap => {
                let (high, low, volume, days) = session();
                one(indicators::vwap_anchored(
                    &high, &low, &close, &volume, &days,
                ))
            }
            Self::VwapBands => {
                let (high, low, volume, days) = session();
                let Ok((vwap, sigma)) = indicators::vwap_bands(&high, &low, &close, &volume, &days)
                else {
                    return Vec::new();
                };
                let band = |times: f64| {
                    let values = vwap.iter().zip(&sigma);
                    values.map(|(v, s)| v + times * s).collect()
                };
                let bands = [1.0, -1.0, 2.0, -2.0].map(band);
                std::iter::once(vwap.clone()).chain(bands).collect()
            }
            // Drawn from more than the candles in a line.
            _ => Vec::new(),
        }
    }
}

/// How many colours the indicators' lines share.
const COLOURS: usize = 5;

/// A daily candle's length in minutes.
pub const DAY: u32 = 24 * 60;

/// The candle lengths a chart offers, in minutes.
pub const INTERVALS: [u32; 7] = [1, 3, 5, 15, 30, 60, DAY];

/// A stretch of time a chart jumps to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    /// The newest minutes.
    Minutes(u32),
    /// The newest sessions.
    Sessions(u16),
    /// Every candle.
    All,
}

impl Span {
    /// Those a chart offers: in months and years on daily candles.
    #[must_use]
    pub const fn offered(daily: bool) -> [(Self, &'static str); 6] {
        use desk::{EVERY_CANDLE, SPANS as W, SPANS_DAILY as D};
        if daily {
            [
                (Self::Sessions(21), D[0]),
                (Self::Sessions(63), D[1]),
                (Self::Sessions(125), D[2]),
                (Self::Sessions(250), D[3]),
                (Self::Sessions(500), D[4]),
                (Self::All, EVERY_CANDLE),
            ]
        } else {
            [
                (Self::Minutes(30), W[0]),
                (Self::Minutes(60), W[1]),
                (Self::Minutes(180), W[2]),
                (Self::Sessions(1), W[3]),
                (Self::Sessions(5), W[4]),
                (Self::All, EVERY_CANDLE),
            ]
        }
    }

    /// How many of the newest candles of `series` it is.
    fn candles(self, series: &Series) -> usize {
        let candles = series.candles.as_slice();
        match self {
            Self::All => candles.len(),
            Self::Minutes(minutes) => {
                let step = series.bar_seconds.max(1);
                usize::try_from(i64::from(minutes) * 60 / step).unwrap_or(1)
            }
            Self::Sessions(sessions) => {
                let mut days = 0;
                let mut day = None;
                candles
                    .iter()
                    .rev()
                    .take_while(|c| {
                        if day != Some(c.time.date()) {
                            day = Some(c.time.date());
                            days += 1;
                        }
                        days <= sessions
                    })
                    .count()
            }
        }
    }
}

/// What a chart shows, apart from its zoom and drawings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    /// A candle's length in minutes, one of [`INTERVALS`].
    pub minutes: u32,
    /// How the prices are drawn.
    pub style: Style,
    /// The indicators over them.
    pub studies: Vec<Study>,
    /// Whether the price axis reads the move from the first candle in view.
    pub percent: bool,
    /// Whether a drawing's points jump to the nearest price of a candle.
    pub magnet: bool,
    /// Whether the drawings are hidden.
    pub hidden: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            minutes: 1,
            style: Style::Candles,
            studies: Vec::new(),
            percent: false,
            magnet: false,
            hidden: false,
        }
    }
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

/// The least room above and below the candles: five of the last decimal
/// its prices are written with, so that a coin worth a fraction of a cent
/// still fills its chart.
fn least(series: &Series) -> f64 {
    5.0 / 10f64.powi(i32::try_from(series.price_places()).unwrap_or(2))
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
    /// A box between two corners.
    Box((f64, f64), (f64, f64)),
    /// Words at an (index, price).
    Note((f64, f64), String),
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

/// What the pointer is on in a chart, for the charts linked with it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointed {
    /// When the candle under it opened.
    pub time: IstDateTime,
    /// The price there.
    pub price: f64,
}

/// One chart's zoom, pan, tool, drawings and pointer.
#[derive(Clone, Debug, PartialEq)]
pub struct ChartState {
    bar_w: f32,
    /// Candles between the newest one and the right edge; zero follows
    /// the latest.
    right_offset: f32,
    tool: Tool,
    setup: Setup,
    drawings: Vec<Drawing>,
    /// The drawings as they were before each change, and after each undo.
    undo: Vec<Vec<Drawing>>,
    redo: Vec<Vec<Drawing>>,
    next_id: u64,
    /// The first end of a trend line being drawn, as (index, price).
    pending: Option<(f64, f64)>,
    /// Where the pointer is over the chart's area.
    hover: Option<(f32, f32)>,
    /// What the pointer is on in a chart linked with this one.
    linked: Option<Pointed>,
    /// The close of a second instrument beside each candle, when one is
    /// compared with.
    beside: Vec<f64>,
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
            setup: saved
                .and_then(|v| v.get("setup"))
                .and_then(|v| serde_json::from_value::<Setup>(v.clone()).ok())
                .filter(|setup| INTERVALS.contains(&setup.minutes))
                .unwrap_or_default(),
            undo: Vec::new(),
            redo: Vec::new(),
            drawings,
            next_id,
            pending: None,
            hover: None,
            linked: None,
            beside: Vec::new(),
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
            "setup": self.setup,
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

    /// What it shows, apart from its zoom and drawings.
    #[must_use]
    pub const fn setup(&self) -> &Setup {
        &self.setup
    }

    /// The same, to change.
    pub fn setup_mut(&mut self) -> &mut Setup {
        &mut self.setup
    }

    /// Turns `study` on or off, kept in the order they are offered.
    pub fn toggle_study(&mut self, study: Study) {
        let studies = &mut self.setup.studies;
        match studies.iter().position(|s| *s == study) {
            Some(at) => {
                studies.remove(at);
            }
            None => {
                studies.push(study);
                studies.sort_by_key(|s| s.index());
            }
        }
    }

    /// Changes the candles' length, keeping the drawings and the zoom.
    pub fn set_minutes(&mut self, minutes: u32) {
        if INTERVALS.contains(&minutes) {
            self.setup.minutes = minutes;
            self.right_offset = 0.0;
            self.pending = None;
        }
    }

    /// Zooms so that `span` of `series` fills the plot.
    #[allow(clippy::cast_precision_loss)]
    pub fn show_span(&mut self, series: &Series, span: Span) {
        let candles = span.candles(series) as f32;
        self.bar_w = (self.plot().0 / candles.max(1.0)).clamp(MIN_BAR, MAX_BAR);
        self.right_offset = 0.0;
    }

    /// Whether there is a change to the drawings to undo, or to redo.
    #[must_use]
    pub fn can(&self) -> (bool, bool) {
        (!self.undo.is_empty(), !self.redo.is_empty())
    }

    /// Takes back the last change to the drawings; whether there was one.
    pub fn undo(&mut self) -> bool {
        self.pending = None;
        let Some(before) = self.undo.pop() else {
            return false;
        };
        self.redo
            .push(std::mem::replace(&mut self.drawings, before));
        true
    }

    /// Makes the last undone change again; whether there was one.
    pub fn redo(&mut self) -> bool {
        self.pending = None;
        let Some(after) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.drawings, after));
        true
    }

    /// Keeps the drawings as they are, before a change to them.
    fn remember(&mut self) {
        self.redo.clear();
        self.undo.push(self.drawings.clone());
        if self.undo.len() > UNDO_STEPS {
            self.undo.remove(0);
        }
    }

    /// Takes every drawing away; whether there were any.
    pub fn clear(&mut self) -> bool {
        self.pending = None;
        let had = !self.drawings.is_empty();
        if had {
            self.remember();
            self.drawings.clear();
        }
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
        // A second instrument's line is kept in view too.
        for (_, price) in self.compared(series, (from, to)) {
            (lo, hi) = (lo.min(price), hi.max(price));
        }
        if lo > hi {
            // No candle in view: a fifth of a percent about the last price.
            let about = (series.last.abs() * 0.002).max(least(series) * 10.0);
            (lo, hi) = (series.last - about, series.last + about);
        }
        let pad = ((hi - lo) * 0.08)
            .max(series.last.abs() * 0.00004)
            .max(least(series));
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

    /// Sets a second instrument's close beside each candle of the series
    /// shown; none to compare with nothing.
    pub fn set_beside(&mut self, closes: Vec<f64>) {
        self.beside = closes;
    }

    /// The first of `candles[from..to]` the second instrument has a price
    /// beside, by its place: what both are measured from.
    #[must_use]
    pub fn compared_from(&self, (from, to): (usize, usize)) -> Option<usize> {
        (from..to).find(|&k| {
            self.beside
                .get(k)
                .is_some_and(|v| v.is_finite() && *v > 0.0)
        })
    }

    /// The second instrument's close beside candle `k`.
    #[must_use]
    pub fn beside(&self, k: usize) -> Option<f64> {
        self.beside.get(k).copied().filter(|v| v.is_finite())
    }

    /// The second instrument's line over `candles[from..to]`, each a place
    /// and a price on this chart's axis: both start from the same point, and
    /// move by the same share of it.
    #[must_use]
    pub fn compared(&self, series: &Series, (from, to): (usize, usize)) -> Vec<(usize, f64)> {
        let Some(start) = self.compared_from((from, to)) else {
            return Vec::new();
        };
        let factor = series.candles[start].close / self.beside[start];
        (start..to)
            .filter_map(|k| Some((k, self.beside(k)? * factor)))
            .collect()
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
        let point = self.point(series, &view, at);
        match self.tool {
            Tool::Pan => {
                self.drag = Some(self.right_offset);
                false
            }
            Tool::HLine => {
                self.add(Figure::HLine(decimal_at(point.1, series.price_places())));
                true
            }
            tool => match self.pending.take() {
                None => {
                    self.pending = Some(point);
                    false
                }
                Some(a) => match (anchor(series, a), anchor(series, point)) {
                    (Some(p1), Some(p2)) => {
                        let ends = Segment { p1, p2 };
                        self.add(match tool {
                            Tool::Ray => Figure::Ray(ends),
                            Tool::Rect => Figure::Rect(ends),
                            Tool::Fib => Figure::Fib(ends),
                            Tool::Measure => Figure::Measure(ends),
                            _ => Figure::Trendline(ends),
                        });
                        true
                    }
                    _ => false,
                },
            },
        }
    }

    /// Where a press at `at` puts a drawing's point: there, or at the
    /// nearest price of the candle under it while the magnet is on.
    fn point(&self, series: &Series, view: &View, at: (f32, f32)) -> (f64, f64) {
        let (index, price) = (view.index(at.0), view.price(at.1));
        if !self.setup.magnet || self.tool == Tool::Pan {
            return (index, price);
        }
        let nearest = index.round();
        let candle = place_of(series, index).map(|k| &series.candles[k]);
        candle
            .into_iter()
            .flat_map(|c| [c.open, c.high, c.low, c.close])
            .map(|p| ((view.y(p) - at.1).abs(), p))
            .filter(|(away, _)| *away <= MAGNET)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map_or((index, price), |(_, p)| (nearest, p))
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

    /// Follows the pointer of a linked chart, or stops. Whether that changed
    /// anything.
    pub fn link(&mut self, linked: Option<Pointed>) -> bool {
        let changed = self.linked != linked;
        self.linked = linked;
        changed
    }

    /// What the pointer is on, while it is over a candle.
    #[must_use]
    pub fn pointed(&self, series: &Series) -> Option<Pointed> {
        let at = self.hover?;
        let candle = &series.candles[self.hovered(series)?];
        Some(Pointed {
            time: candle.time,
            price: self.frame(series).view.price(at.1),
        })
    }

    /// The candle the linked chart's pointer is on, by its place in
    /// `series`, and the price there. The charts' candles may be of other
    /// lengths: it is the one that holds the moment, or the day's first.
    #[must_use]
    pub fn linked(&self, series: &Series) -> Option<(usize, f64)> {
        let Pointed { time, price } = self.linked?;
        let day = |k: usize| {
            let candle = series.candles.get(k)?;
            (candle.time.date() == time.date()).then_some(k)
        };
        let after = series.candles.partition_point(|c| c.time <= time);
        let place = after.checked_sub(1).and_then(day).or_else(|| day(after))?;
        Some((place, price))
    }

    /// A right click: a trend line half drawn is dropped.
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// The candle under the pointer, by its place in `series`.
    #[must_use]
    pub fn hovered(&self, series: &Series) -> Option<usize> {
        let at = self.hover?;
        let view = self.frame(series).view;
        view.contains(at)
            .then(|| place_of(series, view.index(at.0)))
            .flatten()
    }

    /// What the crosshair reads, while the pointer is on the plot.
    #[must_use]
    pub fn readout(&self, series: &Series) -> Option<Readout> {
        let at = self.hover?;
        let view = self.frame(series).view;
        if !view.contains(at) {
            return None;
        }
        let candle = self.hovered(series).map(|k| &series.candles[k]);
        Some(Readout {
            at,
            price: price_label(view.price(at.1), series.price_places()),
            time: candle.map(|c| {
                if series.is_daily() {
                    en_in::date(c.time.date())
                } else {
                    en_in::date_time(c.time)
                }
            }),
        })
    }

    fn add(&mut self, figure: Figure) {
        self.remember();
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

/// The place in `series` of the candle nearest `index`, if there is one.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn place_of(series: &Series, index: f64) -> Option<usize> {
    let index = index.round();
    let place = (index >= 0.0)
        .then(|| (index as u64).checked_sub(series.first_index))
        .flatten()
        .and_then(|k| usize::try_from(k).ok())?;
    (place < series.candles.len()).then_some(place)
}

/// The saved anchor of a point at (index, price).
fn anchor(series: &Series, at: (f64, f64)) -> Option<Anchor> {
    Some(Anchor {
        time: series.time_at(at.0)?,
        price: decimal_at(at.1, series.price_places()),
    })
}

pub(crate) fn float(value: Decimal) -> f64 {
    f64::try_from(value).unwrap_or_default()
}

/// A price on the axis, with `places` decimals: `24,012.35`.
#[must_use]
pub fn price_label(value: f64, places: u32) -> String {
    en_in::number(decimal_at(value, places), places)
}

/// The parts of a move the Fibonacci levels are drawn at, in thousandths.
const FIB: [u16; 7] = [0, 236, 382, 500, 618, 786, 1000];

/// A signed move, with `places` decimals, and its share of `from`:
/// `+52.30 (+0.21%)`.
#[must_use]
pub fn move_label(from: f64, to: f64, places: u32) -> String {
    let change = to - from;
    let share = if from.abs() < f64::EPSILON {
        0.0
    } else {
        change / from * 100.0
    };
    format!(
        "{} ({})",
        en_in::signed(decimal_at(change, places), places),
        format_args!("{}%", en_in::signed(decimal(share), PRICE_PLACES))
    )
}

/// The drawings shown on `series`, as shapes: hidden ones and the kinds
/// this chart does not draw are left out.
#[must_use]
pub fn shapes(series: &Series, drawings: &[Drawing]) -> Vec<Shape> {
    let point = |p: &Anchor| Some((series.index_of(p.time)?, float(p.price)));
    let ends = |s: &Segment| Some((point(&s.p1)?, point(&s.p2)?));
    let mut out = Vec::new();
    let places = series.price_places();
    for figure in drawings
        .iter()
        .filter(|d| d.hidden != Some(true))
        .map(|d| &d.figure)
    {
        match figure {
            Figure::HLine(price) => {
                out.push(Shape::HLine(float(*price), en_in::number(*price, places)))
            }
            Figure::Trendline(s) => {
                out.extend(ends(s).map(|(a, b)| Shape::Segment(a, b)));
            }
            Figure::Ray(s) => out.extend(ends(s).map(|(a, b)| {
                let across = b.0 - a.0;
                if across.abs() < f64::EPSILON {
                    return Shape::Segment(a, b);
                }
                // On past every candle, a day further.
                let far = (series.end() - a.0).abs().max(across.abs()) + 400.0;
                let slope = (b.1 - a.1) / across;
                let run = far * across.signum();
                Shape::Segment(a, (a.0 + run, a.1 + slope * run))
            })),
            Figure::Rect(s) => out.extend(ends(s).map(|(a, b)| Shape::Box(a, b))),
            Figure::Fib(s) => {
                let Some((a, b)) = ends(s) else { continue };
                for part in FIB {
                    let share = f64::from(part) / 1000.0;
                    let level = b.1 + (a.1 - b.1) * share;
                    out.push(Shape::Segment((a.0, level), (b.0, level)));
                    out.push(Shape::Note(
                        (a.0.max(b.0), level),
                        format!(
                            "{} {}",
                            en_in::percent(decimal(share * 100.0), 1),
                            price_label(level, places)
                        ),
                    ));
                }
            }
            Figure::Measure(s) => {
                let Some((a, b)) = ends(s) else { continue };
                out.push(Shape::Box(a, b));
                out.push(Shape::Note(
                    (a.0.max(b.0), b.1),
                    move_label(a.1, b.1, places),
                ));
            }
            _ => {}
        }
    }
    out
}

/// The price grid of `view`: round levels about a sixth of the plot
/// apart, each worded with `places` decimals.
#[must_use]
pub fn grid(view: &View, places: u32) -> Vec<(f64, String)> {
    let step = nice_step((view.hi - view.lo) / 6.0);
    let mut out = Vec::new();
    let mut level = (view.lo / step).ceil() * step;
    while level < view.hi && out.len() < 64 {
        out.push((level, price_label(level, places)));
        level += step;
    }
    out
}

/// The price grid of `view` in percentages of `from`: round moves about a
/// sixth of the plot apart, each at its price.
#[must_use]
pub fn percent_grid(view: &View, from: f64, places: u32) -> Vec<(f64, String)> {
    if from.abs() < f64::EPSILON {
        return grid(view, places);
    }
    let share = |price: f64| (price - from) / from * 100.0;
    let (lo, hi) = (share(view.lo), share(view.hi));
    let step = nice_step((hi - lo) / 6.0);
    let mut out = Vec::new();
    let mut level = (lo / step).ceil() * step;
    while level < hi && out.len() < 64 {
        out.push((
            from * (1.0 + level / 100.0),
            format!("{}%", en_in::signed(decimal(level), PRICE_PLACES)),
        ));
        level += step;
    }
    out
}

/// The time labels under `frame`: every few candles, at least 90 points
/// apart at text size `scale`. A label shows the date where the day
/// changes and the time otherwise; on daily candles, always the date, where
/// the month changes first.
#[must_use]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn time_labels(series: &Series, view: &View, scale: f32) -> Vec<(f64, String)> {
    /// The steps between labels, in minutes of the day.
    const STEPS: [u32; 9] = [1, 2, 5, 10, 15, 30, 60, 120, 180];
    let candles = series.candles.as_slice();
    let base = series.first_index;
    let room = f64::from(84.0 * scale / view.bar_w);
    let minutes = room * series.bar_seconds.max(60) as f64 / 60.0;
    let step = STEPS
        .into_iter()
        .find(|&s| f64::from(s) >= minutes)
        .unwrap_or(STEPS[STEPS.len() - 1]);
    let stretch = |c: &Candle| {
        let time = c.time.time();
        (u32::from(time.hour()) * 60 + u32::from(time.minute())) / step
    };
    let daily = series.is_daily();
    let right = view.first + f64::from(view.w / view.bar_w);
    let start = view.first.max(base as f64).ceil();
    let from = usize::try_from(start as u64 - base).unwrap_or(usize::MAX);
    let mut out: Vec<(f64, String)> = Vec::new();
    let mut last_wins = false;
    for (k, candle) in candles.iter().enumerate().skip(from) {
        let at = base as f64 + k as f64;
        if at >= right {
            break;
        }
        let before = k.checked_sub(1).and_then(|k| candles.get(k));
        let date = candle.time.date();
        let new_day = before.is_none_or(|b| b.time.date() != date);
        // The first candle at or after each round time, and of each day; a
        // day's own label wins over a time too near it.
        let wins = if daily {
            before.is_some_and(|b| b.time.date().month() != date.month())
        } else {
            new_day
        };
        // A date is wider than a time.
        let near = if new_day { room } else { room * 0.7 };
        if !new_day && before.is_some_and(|b| stretch(b) == stretch(candle)) {
            continue;
        }
        if out.last().is_some_and(|(last, _)| at - last < near) {
            if !wins || last_wins {
                continue;
            }
            out.pop();
        }
        last_wins = wins;
        out.push((
            at,
            if new_day {
                en_in::date(date)
            } else {
                en_in::time_hm(candle.time.time())
            },
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(price_label(24_012.346, 2), "24,012.35");
        assert_eq!(price_label(123_456.0, 2), "1,23,456.00");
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
    fn a_coin_worth_a_fraction_of_a_cent_fills_its_chart() {
        let mut series = series();
        let small = 1e-7;
        series.candles = Rc::new(
            series
                .candles
                .iter()
                .map(|c| Candle {
                    open: c.open * small,
                    high: c.high * small,
                    low: c.low * small,
                    close: c.close * small,
                    ..*c
                })
                .collect(),
        );
        series.last *= small;
        let view = ChartState::new(None).frame(&series).view;
        assert!(view.lo > 0.0 && view.hi < series.last * 1.5, "{view:?}");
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
        let levels = grid(&view, 2);
        assert_eq!(
            levels,
            [24_000.0, 24_020.0, 24_040.0, 24_060.0, 24_080.0, 24_100.0]
                .map(|l| (l, price_label(l, 2)))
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
        // 800 points of 7-point candles: the last 114 and part of another,
        // the newest at the right edge.
        assert_eq!(f.to, 300);
        assert_eq!(f.from, 185);
        assert!(f.newest_shown(&s));
        assert!((f.view.first - f64::from(300.0 - 800.0 / DEFAULT_BAR)).abs() < 1e-3);
        assert_eq!(f.shown(&s).next().map(|(i, _)| i), Some(185.0));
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
        assert!(!chart.wheel(&s, -10.0 * DEFAULT_BAR, 0.0));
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
        chart.drag_by(&s, 10.0 * DEFAULT_BAR);
        assert_eq!(chart.right_offset(), 10.0);
        chart.drag_by(&s, 5.0 * DEFAULT_BAR);
        assert_eq!(chart.right_offset(), 5.0, "from the drag's start");
        // Far to the right: held so a fifth of the plot still shows.
        chart.drag_by(&s, 1e6);
        let plot = 800.0 / DEFAULT_BAR;
        let held = chart.right_offset();
        assert!((held - (300.0 - plot * 0.2)).abs() < 1e-3, "{held}");
        // Far to the left: no more than three tenths of the plot empty.
        chart.drag_by(&s, -1e6);
        let held = chart.right_offset();
        assert!((held + plot * 0.3).abs() < 1e-3, "{held}");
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
    fn a_linked_chart_marks_the_same_moment_in_candles_of_another_length() {
        let minutes = day(300);
        let long = minutes.grouped(15);
        assert!(long.candles.len() > 2);
        let mut state = ChartState::default();
        assert_eq!(state.linked(&long), None);
        let on = |k: usize| Pointed {
            time: minutes.candles[k].time,
            price: 101.5,
        };
        // Every minute falls in the longer candle that holds it.
        for k in 0..minutes.candles.len() {
            assert!(state.link(Some(on(k))) && !state.link(Some(on(k))));
            let (place, price) = state.linked(&long).expect("a candle");
            assert_eq!(price, 101.5);
            assert!(long.candles[place].time <= on(k).time);
            assert!(
                long.candles
                    .get(place + 1)
                    .is_none_or(|next| next.time > on(k).time)
            );
        }
        // A daily candle's moment is before the day's first minute.
        let today = minutes.candles[0].time.date();
        state.link(Some(Pointed {
            time: IstDateTime::new(today, Time::MIDNIGHT),
            price: 1.0,
        }));
        assert_eq!(state.linked(&minutes), Some((0, 1.0)));
        // A day the chart does not have marks nothing.
        let other = today.previous_day().expect("a day");
        state.link(Some(Pointed {
            time: IstDateTime::new(other, Time::MIDNIGHT),
            price: 1.0,
        }));
        assert_eq!(state.linked(&minutes), None);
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

    #[test]
    fn a_chart_of_many_days_names_them_without_crowding() {
        let day = |k: i64, h, m| {
            let first = Date::from_calendar_date(2026, Month::November, 2).expect("date");
            let date = first.checked_add(time::Duration::days(k)).expect("date");
            IstDateTime::new(date, Time::from_hms(h, m, 0).expect("time"))
        };
        let candle = |time| Candle {
            time,
            ..*series().candles.first().expect("candle")
        };
        let daily = Series {
            candles: Rc::new((0..60).map(|k| candle(day(k, 0, 0))).collect()),
            bar_seconds: crate::candles::DAY_SECONDS,
            ..series()
        };
        let mut state = ChartState::new(None);
        state.set_area(490.0, 326.0);
        state.show_span(&daily, Span::All);
        let view = state.frame(&daily).view;
        let labels = time_labels(&daily, &view, 1.0);
        assert!((3..=6).contains(&labels.len()), "{labels:?}");
        assert!(labels.iter().any(|(_, t)| t == "1 Dec 2026"), "{labels:?}");
        // Hourly candles, seven a day.
        let hourly = Series {
            candles: Rc::new(
                (0..70)
                    .map(|k| candle(day(k / 7, 9 + u8::try_from(k % 7).expect("hour"), 15)))
                    .collect(),
            ),
            bar_seconds: 3_600,
            ..series()
        };
        state.show_span(&hourly, Span::All);
        let view = state.frame(&hourly).view;
        let labels = time_labels(&hourly, &view, 1.0);
        assert!((3..=6).contains(&labels.len()), "{labels:?}");
        // The newest two sessions fill the plot.
        state.show_span(&hourly, Span::Sessions(2));
        assert!((state.bar_w() - 420.0 / 14.0).abs() < 1e-3);
    }

    #[test]
    fn a_cheap_option_fills_its_chart() {
        let mut cheap = series();
        let candle = |c: &Candle| Candle {
            open: 8.7,
            high: 8.9,
            low: 8.6,
            close: 8.8,
            ..*c
        };
        cheap.candles = Rc::new(cheap.candles.iter().map(candle).collect());
        cheap.last = 8.8;
        let state = ChartState::new(None);
        let view = state.frame(&cheap).view;
        assert!(view.lo > 8.5 && view.hi < 9.0, "{view:?}");
        // With no candle yet, never below nothing.
        cheap.candles = Rc::default();
        assert!(state.frame(&cheap).view.lo > 0.0);
    }
}
