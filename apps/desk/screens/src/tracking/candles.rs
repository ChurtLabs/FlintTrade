//! The candle chart on NSH: candles and volume, the price grid, the time
//! labels, trend and horizontal lines, the last price and a crosshair; and
//! the strips around one or more ([`Toolbar`], [`strips`]): the instrument,
//! the candles' length and style and the indicators over the top, the
//! drawing tools down the left, the stretches of time and the axis's
//! switches along the bottom; and, while
//! the host has an adopted signal model and the switch is on, the model's
//! call on each closed candle: a rising mark under a long, a falling one
//! over a short, a quiet dot under a flat.
//!
//! The host keeps each chart's zoom, pan, tool and drawings and works out
//! what it shows, scaled and worded, as a [`CandleChart`]: the candles in
//! view, the [`Frame`] they map into, every label. The screen draws it
//! and tells the host what the pointer does ([`ChartInput`]): its size, a
//! wheel (up and down zoom, sideways pans), a grab and a drag (pans, or
//! draws with the tool), where it hovers, a right click. The crosshair
//! follows the pointer here at once; its price and time come back from the
//! host.
//!
//! Three canvases are stacked so a tick redraws as little as it can:
//!
//! - the still canvas: the ground, the grid, the closed candles and their
//!   volume, the model's calls and the drawings; drawn again only when the
//!   view pans, zooms or is resized, when a candle closes, or when the
//!   drawings or the calls change;
//! - the live canvas: the newest candle, the one the live price still
//!   moves, and the last price's line; drawn again on every tick;
//! - the pointer's canvas: the crosshair and a trend line being drawn,
//!   following the pointer without the host, and a linked chart's
//!   crosshair while the pointer is there.
//!
//! Every label (the axes, the tags) is a text view over them, as canvas
//! text is approximate on some platforms.

use nsh_base::{PopoverEvent, button, popover, theme};
use nsh_core::canvas::CanvasGradient;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Choice, Choices};
use super::{Action, numbers, post};
use crate::chrome::MENU_CLASS;
use crate::icons::{Glyph, icon_in};
use crate::look::{LOOK_TOKENS, size as sizes, study_token};
use crate::theme::{CHART_TOKENS, DOWN_TOKEN, UP_TOKEN};

/// How far one line of a mouse wheel turns, in points: the host's zoom
/// reads points.
const WHEEL_LINE: f32 = 20.0;

/// The chart widget: its strips, and the chart or why there is none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CandleWidget {
    /// What the strips around the chart offer.
    pub bar: Toolbar,
    /// The chart; none while the market has no price for it.
    pub chart: Option<CandleChart>,
    /// What shows in place of the chart.
    pub no_price: String,
}

/// The strips around a widget's charts. A press on one goes to the widget's
/// first chart; a widget of several changes them all.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Toolbar {
    /// The instruments on offer, on a widget that offers a choice.
    pub picker: Option<Choices>,
    /// The candles' length.
    pub interval: Menu,
    /// How the prices are drawn, a [`Style`] a row.
    pub style: Menu,
    /// The indicators, any number of them on.
    pub studies: Menu,
    /// The instruments to compare with, on a chart that offers them.
    pub compare: Option<Menu>,
    /// The tool in use.
    pub tool: Tool,
    /// The drawing tools, top to bottom, each with its name.
    pub tools: Vec<(Tool, String)>,
    /// Drawing at the candles' own prices.
    pub magnet: Switch,
    /// Hiding the drawings.
    pub hidden: Switch,
    /// The price axis in percentages.
    pub percent: Switch,
    /// Takes the last drawing back.
    pub undo: Press,
    /// Makes it again.
    pub redo: Press,
    /// Clears the drawings.
    pub clear: Press,
    /// Goes back to the latest candle.
    pub latest: Press,
    /// The stretches of time to jump to.
    pub spans: Vec<String>,
    /// The model signals' switch, on a chart that offers one.
    pub signals: Option<SignalSwitch>,
    /// A short note, such as the frame rate.
    pub overlay: Option<String>,
}

/// A list that opens from a strip.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Menu {
    /// What it changes.
    pub label: String,
    /// Its rows.
    pub rows: Vec<Choice>,
}

/// Something on a strip that is on or off.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switch {
    /// What it does.
    pub label: String,
    /// Whether it is on.
    pub on: bool,
}

/// Something on a strip to press.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Press {
    /// What it does.
    pub label: String,
    /// Whether it would do anything now.
    pub enabled: bool,
}

/// How the prices are drawn, in the order the style menu lists them.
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
    /// The line with a wash under it.
    Area,
}

/// The icon of each [`Style`], in order.
const STYLE_GLYPHS: [Glyph; 4] = [
    Glyph::Candles,
    Glyph::Hollow,
    Glyph::LineChart,
    Glyph::AreaChart,
];

/// The words in a chart's top corner: what it is, the candle under the
/// pointer or the newest one, and the indicators' values.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Legend {
    /// The instrument and the candles' length.
    pub title: String,
    /// The candle's four prices, each with its letter.
    pub figures: Vec<(String, String)>,
    /// The move from the candle before it.
    pub change: String,
    /// Whether that candle rose.
    pub up: bool,
    /// The indicators: each one's colour, name and value.
    pub studies: Vec<(usize, String, String)>,
}

/// The best prices to sell and to buy at, on a chart that shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quotes {
    /// The price to sell at, and the word under it.
    pub sell: (String, String),
    /// The price to buy at, and the word under it.
    pub buy: (String, String),
    /// How far apart they are.
    pub gap: String,
    /// What a press on each does; none when they only show the prices.
    #[serde(default)]
    pub press: Option<(String, String)>,
}

/// One indicator's line.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StudyLine {
    /// Its colour's step.
    pub colour: usize,
    /// Whether it is an outer band, drawn fainter.
    #[serde(default)]
    pub faint: bool,
    /// Its value at each closed candle in view, as (index, price).
    pub points: Vec<(f64, f64)>,
    /// Its value at the newest candle, while that is in view.
    #[serde(default)]
    pub live: Option<(f64, f64)>,
}

/// One chart, scaled and worded by the host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CandleChart {
    /// Which of the widget's charts a press names.
    pub chart: usize,
    /// The tool in use, which a press on the chart is for.
    #[serde(default)]
    pub tool: Tool,
    /// How the prices are drawn.
    #[serde(default)]
    pub style: Style,
    /// The words in its corner.
    #[serde(default)]
    pub legend: Legend,
    /// The best prices, under them.
    #[serde(default)]
    pub quotes: Option<Quotes>,
    /// How candles and prices map to the chart's area.
    pub frame: Frame,
    /// The closed candles in view.
    pub bars: Vec<Bar>,
    /// The largest volume of those, which a volume bar is drawn against.
    pub volume_top: f64,
    /// The newest candle, when it is in view: the one the live price
    /// still moves.
    #[serde(default)]
    pub live: Option<Bar>,
    /// The last price, and its tag.
    pub last: Tag,
    /// The price grid: each level and its words.
    pub grid: Vec<Tag>,
    /// The time labels: each candle index and its words.
    pub times: Vec<Tag>,
    /// Horizontal lines: each price and its tag.
    #[serde(default)]
    pub levels: Vec<Tag>,
    /// Trend lines, each from one (index, price) to another.
    #[serde(default)]
    pub lines: Vec<[(f64, f64); 2]>,
    /// Boxes, each between two corners.
    #[serde(default)]
    pub boxes: Vec<[(f64, f64); 2]>,
    /// Words beside a drawing: where, and what.
    #[serde(default)]
    pub notes: Vec<((f64, f64), String)>,
    /// The indicators' lines.
    #[serde(default)]
    pub studies: Vec<StudyLine>,
    /// The first end of a drawing being made.
    #[serde(default)]
    pub pending: Option<(f64, f64)>,
    /// The candle and the price the pointer is on in a linked chart.
    #[serde(default)]
    pub linked: Option<(f64, f64)>,
    /// What the crosshair reads, where the host last heard the pointer.
    #[serde(default)]
    pub readout: Option<Readout>,
    /// The adopted model's call on each closed candle in view, while its
    /// switch is on.
    #[serde(default)]
    pub signals: Vec<SignalMark>,
    /// Stretches of time between two prices, such as a gap, under the
    /// candles.
    #[serde(default)]
    pub zones: Vec<Zone>,
    /// The closed candles in view that make a pattern.
    #[serde(default)]
    pub patterns: Vec<PatternMark>,
    /// The user's own waiting orders and position, a line each.
    #[serde(default)]
    pub orders: Vec<OrderLine>,
    /// The menu a right click opened.
    #[serde(default)]
    pub menu: Option<OrderMenu>,
}

/// A line across the plot at a price of the user's own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OrderLine {
    /// The price, and its tag on the axis.
    pub tag: Tag,
    /// What it is, in words.
    pub words: String,
    /// A buy or what is held, rather than a sell or what is sold.
    pub buy: bool,
    /// A position, drawn whole, rather than an order, drawn in dashes.
    pub held: bool,
}

/// What can be ordered at the price a right click was on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OrderMenu {
    /// Where the click was, over the chart's area.
    pub at: (f32, f32),
    /// The price, in words; empty when nothing can be ordered.
    pub title: String,
    /// Why nothing can be ordered; empty otherwise.
    pub why: String,
    /// How many lots or shares the rows order: `2 lots`.
    pub count: String,
    /// Whether there can be fewer, and more.
    pub can: (bool, bool),
    /// The names of the buttons for fewer and more.
    pub names: (String, String),
    /// The rows: what each does, and whether it buys, sells (`None`:
    /// cancels).
    pub rows: Vec<(String, Option<bool>)>,
}

/// A stretch of time between two prices, tinted as a rise or a fall.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Zone {
    /// Its first candle's index.
    pub from: f64,
    /// Its last one's.
    pub to: f64,
    /// Its lower price.
    pub low: f64,
    /// Its upper price.
    pub high: f64,
    /// Whether it is a rise.
    pub up: bool,
}

/// The mark on a candle that makes a pattern: a diamond under its low for
/// one read as a rise, over its high for one read as a fall or as neither.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatternMark {
    /// The candle's index.
    pub at: f64,
    /// Whether it is read as a rise, a fall or neither.
    pub up: Option<bool>,
    /// The price the mark is drawn against.
    pub anchor: f64,
}

/// The adopted signal model's call on a candle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Call {
    /// The model expects a rise.
    Long,
    /// It expects a fall.
    Short,
    /// Neither.
    Flat,
}

/// One closed candle's call: drawn under the candle's low for a long or a
/// flat, over its high for a short.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SignalMark {
    /// The candle's index.
    pub at: f64,
    /// The call.
    pub call: Call,
    /// The price the mark is drawn against: the low, or the high for a
    /// short.
    pub anchor: f64,
}

/// The switch that shows the model's calls on the chart.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignalSwitch {
    /// Its words.
    pub label: String,
    /// Whether the calls are shown.
    pub on: bool,
    /// Whether it can be turned on: there is a model to score with. Off,
    /// it is drawn quiet and a press does nothing.
    pub available: bool,
    /// A short note after it, such as why it cannot be turned on.
    #[serde(default)]
    pub note: Option<String>,
}

/// What a press on the chart does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    /// A drag pans.
    #[default]
    Pan,
    /// Two presses draw a trend line.
    Trend,
    /// Two presses draw a line that runs on.
    Ray,
    /// A press draws a horizontal line.
    Level,
    /// Two presses draw a box.
    Rect,
    /// Two presses draw the Fibonacci levels between two prices.
    Fib,
    /// Two presses measure a move.
    Measure,
}

impl Tool {
    /// Its icon.
    const fn glyph(self) -> Glyph {
        match self {
            Self::Pan => Glyph::Crosshair,
            Self::Trend => Glyph::TrendLine,
            Self::Ray => Glyph::Ray,
            Self::Level => Glyph::LevelLine,
            Self::Rect => Glyph::Rect,
            Self::Fib => Glyph::Levels,
            Self::Measure => Glyph::Ruler,
        }
    }

    /// Its test id's ending.
    const fn name(self) -> &'static str {
        match self {
            Self::Pan => "pan",
            Self::Trend => "trend",
            Self::Ray => "ray",
            Self::Level => "level",
            Self::Rect => "rect",
            Self::Fib => "fib",
            Self::Measure => "measure",
        }
    }
}

/// How candles and prices map to the chart's area: the plot is its top
/// left, `w` by `h`; the price axis, `axis_w` wide, is to its right and the
/// time axis, `time_h` high, under it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// The plot's width.
    pub w: f32,
    /// The plot's height.
    pub h: f32,
    /// The candle index at the plot's left edge.
    pub first: f64,
    /// A candle's width.
    pub bar_w: f32,
    /// The price at the plot's bottom.
    pub lo: f64,
    /// The price at its top.
    pub hi: f64,
    /// The price axis's width.
    pub axis_w: f32,
    /// The time axis's height.
    pub time_h: f32,
    /// The labels' size.
    pub label_px: f32,
}

impl Frame {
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
        let span = self.hi - self.lo;
        if span.abs() < f64::EPSILON {
            return self.h / 2.0;
        }
        self.h * ((self.hi - price) / span) as f32
    }

    /// Whether `(x, y)` is on the plot.
    #[must_use]
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        (0.0..self.w).contains(&x) && (0.0..self.h).contains(&y)
    }
}

/// A candle as the chart draws it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bar {
    /// Its index.
    pub at: f64,
    /// The open.
    pub open: f64,
    /// The high.
    pub high: f64,
    /// The low.
    pub low: f64,
    /// The close.
    pub close: f64,
    /// The volume.
    pub volume: f64,
}

/// A place on an axis and its words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Tag {
    /// A price, or a candle index on the time axis.
    pub at: f64,
    /// Its words.
    pub text: String,
}

/// What the crosshair reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Readout {
    /// The price, worded.
    pub price: String,
    /// When the candle under the pointer opened, worded, if there is one.
    #[serde(default)]
    pub time: Option<String>,
}

/// What the pointer did on a chart, in points over the chart's area.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "input", rename_all = "snake_case")]
pub enum ChartInput {
    /// The chart's area is `w` by `h`.
    Area {
        /// Its width.
        w: f32,
        /// Its height.
        h: f32,
    },
    /// A wheel turned, as the web gives it (positive down and right).
    Wheel {
        /// Sideways.
        dx: f32,
        /// Up and down.
        dy: f32,
    },
    /// The pointer went down at `(x, y)`.
    Grab {
        /// Across.
        x: f32,
        /// Down.
        y: f32,
    },
    /// Held down, it moved `dx` sideways from where it went down.
    Drag {
        /// How far.
        dx: f32,
    },
    /// It came up.
    Release,
    /// It is over the chart at `(x, y)`.
    Hover {
        /// Across.
        x: f32,
        /// Down.
        y: f32,
    },
    /// It left the chart.
    Leave,
    /// A right click at `(x, y)`.
    Menu {
        /// Across.
        x: f32,
        /// Down.
        y: f32,
    },
    /// A row of the menu a right click opened.
    Order {
        /// Which row.
        index: usize,
    },
    /// One lot or share more or fewer for that menu's rows.
    Lots {
        /// By how many.
        by: i32,
    },
    /// A tool was picked.
    Tool {
        /// Which.
        tool: Tool,
    },
    /// Clear the drawings.
    Clear,
    /// Back to the latest candle.
    Latest,
    /// Turn the model's calls on or off.
    Signals,
    /// Candles of another length: the row of the menu.
    Interval {
        /// Which row.
        index: usize,
    },
    /// Draw the prices another way: the row of the menu.
    Style {
        /// Which row.
        index: usize,
    },
    /// Turn an indicator on or off: the row of the menu.
    Study {
        /// Which row.
        index: usize,
    },
    /// Compare with another instrument: the row of the menu.
    Compare {
        /// Which row.
        index: usize,
    },
    /// Show a stretch of time up to now.
    Span {
        /// Which one.
        index: usize,
    },
    /// Turn the magnet on or off.
    Magnet,
    /// Hide or show the drawings.
    Hide,
    /// Read the price axis in percentages, or in prices.
    Percent,
    /// Take the last change to the drawings back.
    Undo,
    /// Make it again.
    Redo,
    /// The Sell or the Buy price was pressed.
    Quote {
        /// Whether it was Sell.
        sell: bool,
    },
}

impl ChartInput {
    /// Whether it came from the strips around the charts, and so is for
    /// every chart of a widget of several.
    #[must_use]
    pub const fn from_strips(&self) -> bool {
        matches!(
            self,
            Self::Tool { .. }
                | Self::Clear
                | Self::Latest
                | Self::Interval { .. }
                | Self::Style { .. }
                | Self::Study { .. }
                | Self::Span { .. }
                | Self::Magnet
                | Self::Hide
                | Self::Percent
                | Self::Undo
                | Self::Redo
        )
    }
}

/// White, for words on the Sell button and a falling price's tag.
fn white() -> AdaptiveColor {
    color(rgb(0xff_ffff)).into()
}

/// The ground of a chart, for a place with no chart in it.
pub(super) fn ground() -> AdaptiveColor {
    token(CHART_TOKENS.plot_top, theme().background)
}

/// A press on the strips, for the widget `key`.
fn ask(key: &str, input: ChartInput) -> impl Fn() + Clone + 'static {
    let key = key.to_owned();
    move || {
        post(
            &key,
            Action::Chart {
                chart: 0,
                input: input.clone(),
            },
        );
    }
}

/// The chart widget `widget` holds, for the widget `key`.
pub(super) fn draw_widget(key: String, widget: Memo<CandleWidget>) -> AnyElement {
    let bar = computed(move || widget.with(|w| w.bar.clone()));
    let shown = computed(move || widget.with(|w| w.chart.is_some()));
    let k1 = key.clone();
    let body = view()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .flex_col()
        .child(dynamic(move || {
            if shown.get() {
                let first = widget
                    .with_untracked(|w| w.chart.clone())
                    .unwrap_or_default();
                return draw_chart(
                    k1.clone(),
                    computed(move || widget.with(|w| w.chart.clone()).unwrap_or(first.clone())),
                    None,
                );
            }
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .bg(ground)
                .child(
                    text(move || widget.with(|w| w.no_price.clone()))
                        .test_id("chart-no-price")
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                )
                .into_element()
        }))
        .into_element();
    strips(key, bar, None, body)
}

/// The chart `chart` holds, for the widget `key`. A grab on it gives `focus`
/// the keyboard, when there is one.
pub(super) fn draw_chart(
    key: String,
    chart: Memo<CandleChart>,
    focus: Option<ElementRef>,
) -> AnyElement {
    view()
        .flex_1()
        .min_h_0()
        .flex_col()
        .child(plot_area(key, chart, focus))
        .into_element()
}

/// `body`, one chart or several, with the strips `bar` holds around it, for
/// the widget `key`: `lead` first in the top one.
pub(super) fn strips(
    key: String,
    bar: Memo<Toolbar>,
    lead: Option<AnyElement>,
    body: AnyElement,
) -> AnyElement {
    let band = || token(LOOK_TOKENS.chart_band, theme().border);
    let ground = || token(CHART_TOKENS.paper, theme().background);
    let (k1, k2, k3) = (key.clone(), key.clone(), key);
    view()
        .size_full()
        .flex_col()
        .gap(px(3.0))
        .bg(band)
        .child(
            view()
                .flex_none()
                .flex_row()
                .bg(ground)
                .children(lead)
                .child(dynamic(move || top_strip(&k1, bar.get()))),
        )
        .child(
            view()
                .flex_1()
                .min_h_0()
                .flex_row()
                .gap(px(3.0))
                .child(
                    view()
                        .flex_none()
                        .w(px(STRIP_W))
                        .h_full()
                        .bg(ground)
                        .child(dynamic(move || tool_strip(&k2, bar.get()))),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w_0()
                        .flex_col()
                        .child(body)
                        .child(dynamic(move || bottom_strip(&k3, bar.get()))),
                ),
        )
        .into_element()
}

/// How wide the strip of drawing tools is, and how high the other two are.
const STRIP_W: f32 = 44.0;
const STRIP_H: f32 = 38.0;

/// A thin line between two groups on a strip.
fn rule(upright: bool) -> AnyElement {
    let line = view()
        .flex_none()
        .bg(|| token(CHART_TOKENS.dim, theme().border).opacity(0.45));
    if upright {
        line.w(px(1.0)).h(px(20.0)).mx_1()
    } else {
        line.h(px(1.0)).w(px(26.0)).my_1()
    }
    .into_element()
}

/// The ink of a control on a strip.
fn strip_ink(on: bool, enabled: bool) -> AdaptiveColor {
    let t = theme();
    if on {
        token(LOOK_TOKENS.chart_on_ink, t.foreground)
    } else if enabled {
        token(CHART_TOKENS.ink, t.foreground)
    } else {
        token(CHART_TOKENS.dim, t.muted_foreground)
    }
}

/// The colour under a control on a strip while the pointer is on it.
fn strip_hover() -> AdaptiveColor {
    token(LOOK_TOKENS.chart_hover, theme().accent)
}

/// An icon on a strip that does something when pressed: filled while `on`,
/// quiet while not `enabled`.
fn strip_glyph(
    test_id: &str,
    glyph: Glyph,
    name: String,
    on: bool,
    enabled: bool,
    press: impl Fn() + 'static,
) -> AnyElement {
    button()
        .test_id(test_id)
        .selected(on)
        .disabled(!enabled)
        .accessibility_label(name.clone())
        .tooltip(text(name))
        .flex_none()
        .size(px(30.0))
        .items_center()
        .justify_center()
        .rounded_md()
        .when(on, |b| b.bg(|| token(LOOK_TOKENS.chart_on, theme().accent)))
        .when(!on && enabled, |b| b.hover(|s| s.bg(strip_hover)))
        .on_press(press)
        .child(icon_in(glyph, 20.0, move || strip_ink(on, enabled)))
        .into_element()
}

/// Words on a strip that do something when pressed.
fn strip_words(test_id: &str, words: String, on: bool, press: impl Fn() + 'static) -> AnyElement {
    button()
        .test_id(test_id)
        .selected(on)
        .flex_none()
        .h(px(28.0))
        .px_2()
        .items_center()
        .justify_center()
        .rounded_md()
        .when(on, |b| b.bg(|| token(LOOK_TOKENS.chart_on, theme().accent)))
        .when(!on, |b| b.hover(|s| s.bg(strip_hover)))
        .on_press(press)
        .child(
            text(words)
                .text_sm()
                .number_of_lines(1)
                .text_color(move || strip_ink(on, true)),
        )
        .into_element()
}

/// A list that opens from `face`, a row for each of `menu`'s. The chosen
/// rows are ticked.
fn strip_menu(
    key: &str,
    test_id: &str,
    menu: Menu,
    face: impl IntoElement,
    glyphs: &'static [Glyph],
    input: fn(usize) -> ChartInput,
) -> AnyElement {
    let open = signal(false);
    let trigger = view()
        .test_id(test_id)
        .focusable(true)
        .role(AccessibilityRole::Button)
        .label(SharedString::from(menu.label))
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(30.0))
        .px_2()
        .gap_1p5()
        .rounded_md()
        .hover(|s| s.bg(strip_hover))
        .child(face)
        .into_element();
    let rows = menu.rows.into_iter().enumerate().map(|(index, row)| {
        let press = ask(key, input(index));
        let chosen = row.chosen;
        button()
            .test_id(&format!("{test_id}-{index}"))
            .selected(chosen)
            .flex_row()
            .items_center()
            .min_h(px(sizes::MENU_ROW))
            .min_w(px(150.0))
            .px_3()
            .gap_3()
            .rounded_md()
            .hover(|s| s.bg(|| token(LOOK_TOKENS.menu_hover, theme().accent)))
            .on_press(move || {
                open.set(false);
                press();
            })
            .children(
                glyphs
                    .get(index)
                    .map(|&g| icon_in(g, 16.0, || theme().foreground).into_element()),
            )
            .child(
                text(row.label)
                    .flex_1()
                    .text_xs()
                    .text_color(|| theme().foreground),
            )
            .children(
                chosen.then(|| icon_in(Glyph::Check, 14.0, || theme().foreground).into_element()),
            )
    });
    popover()
        .open(move || Some(open.get()))
        .on_open_change(move |event: &PopoverEvent| {
            if let PopoverEvent::OpenChange(next, _) = event {
                open.set(*next);
            }
        })
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(px(4.0))
        .margin(px(8.0))
        .popup_class(MENU_CLASS)
        .trigger(trigger)
        .child(view().flex_col().children(rows))
        .into_element()
}

/// The strip over the charts: the instrument, the candles' length and
/// style, the indicators, the model's calls and the drawings' undo.
fn top_strip(key: &str, t: Toolbar) -> AnyElement {
    let chosen = |menu: &Menu| menu.rows.iter().position(|r| r.chosen).unwrap_or(0);
    let length = t
        .interval
        .rows
        .get(chosen(&t.interval))
        .map(|r| r.label.clone())
        .unwrap_or_default();
    let style = STYLE_GLYPHS[chosen(&t.style).min(STYLE_GLYPHS.len() - 1)];
    let studies = t.studies.rows.iter().filter(|r| r.chosen).count();
    let words = |words: String| {
        text(words)
            .text_sm()
            .number_of_lines(1)
            .text_color(|| strip_ink(false, true))
    };
    view()
        .flex_1()
        .min_w_0()
        .flex_row()
        .flex_wrap()
        .items_center()
        .min_h(px(STRIP_H))
        .px_1p5()
        .gap_0p5()
        .children(t.picker.map(|r| {
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(options::choices(key, r))
                .child(rule(true))
        }))
        .child(strip_menu(
            key,
            "chart-interval",
            t.interval,
            words(length),
            &[],
            |index| ChartInput::Interval { index },
        ))
        .child(rule(true))
        .child(strip_menu(
            key,
            "chart-style",
            t.style,
            icon_in(style, 20.0, || strip_ink(false, true)),
            &STYLE_GLYPHS,
            |index| ChartInput::Style { index },
        ))
        .child(rule(true))
        .child(strip_menu(
            key,
            "chart-studies",
            t.studies,
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .child(icon_in(Glyph::Formula, 20.0, || strip_ink(false, true)))
                .children((studies > 0).then(|| words(studies.to_string()))),
            &[],
            |index| ChartInput::Study { index },
        ))
        .children(t.compare.map(|menu| {
            strip_menu(
                key,
                "chart-compare",
                menu,
                icon_in(Glyph::Compare, 20.0, || strip_ink(false, true)),
                &[],
                |index| ChartInput::Compare { index },
            )
        }))
        .children(t.signals.map(|s| signal_switch(key, s)))
        .child(rule(true))
        .child(strip_glyph(
            "chart-undo",
            Glyph::Undo,
            t.undo.label,
            false,
            t.undo.enabled,
            ask(key, ChartInput::Undo),
        ))
        .child(strip_glyph(
            "chart-redo",
            Glyph::Redo,
            t.redo.label,
            false,
            t.redo.enabled,
            ask(key, ChartInput::Redo),
        ))
        .children(t.overlay.map(|words| {
            text(words)
                .text_xs()
                .font_family(numbers)
                .text_color(move || theme().muted_foreground)
        }))
        .into_element()
}

/// The strip of drawing tools down the left, with what changes how they
/// draw and what clears them under it.
fn tool_strip(key: &str, t: Toolbar) -> AnyElement {
    let current = t.tool;
    let tools = t.tools.into_iter().map(|(tool, name)| {
        strip_glyph(
            &format!("chart-tool-{}", tool.name()),
            tool.glyph(),
            name,
            tool == current,
            true,
            ask(key, ChartInput::Tool { tool }),
        )
    });
    scroll()
        .size_full()
        .child(
            view()
                .flex_col()
                .items_center()
                .py_1p5()
                .gap_1()
                .children(tools)
                .child(rule(false))
                .child(strip_glyph(
                    "chart-magnet",
                    Glyph::Magnet,
                    t.magnet.label,
                    t.magnet.on,
                    true,
                    ask(key, ChartInput::Magnet),
                ))
                .child(strip_glyph(
                    "chart-hide",
                    if t.hidden.on {
                        Glyph::EyeOff
                    } else {
                        Glyph::Eye
                    },
                    t.hidden.label,
                    t.hidden.on,
                    true,
                    ask(key, ChartInput::Hide),
                ))
                .child(rule(false))
                .child(strip_glyph(
                    "chart-clear",
                    Glyph::Bin,
                    t.clear.label,
                    false,
                    t.clear.enabled,
                    ask(key, ChartInput::Clear),
                )),
        )
        .into_element()
}

/// The strip under the charts: how much time they show, and how the price
/// axis reads.
fn bottom_strip(key: &str, t: Toolbar) -> AnyElement {
    let latest = ask(key, ChartInput::Latest);
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .h(px(STRIP_H))
        .px_1p5()
        .gap_0p5()
        .border_t_1()
        .border_color(|| token(LOOK_TOKENS.chart_band, theme().border))
        .bg(|| token(CHART_TOKENS.paper, theme().background))
        .children(t.spans.into_iter().enumerate().map(|(index, span)| {
            strip_words(
                &format!("chart-span-{index}"),
                span,
                false,
                ask(key, ChartInput::Span { index }),
            )
        }))
        .child(view().flex_1())
        .child(
            button()
                .test_id("chart-percent")
                .selected(t.percent.on)
                .accessibility_label(t.percent.label.clone())
                .tooltip(text(t.percent.label))
                .flex_none()
                .size(px(28.0))
                .items_center()
                .justify_center()
                .rounded_md()
                .when(t.percent.on, |b| {
                    b.bg(|| token(LOOK_TOKENS.chart_on, theme().accent))
                })
                .hover(|s| s.bg(strip_hover))
                .on_press(ask(key, ChartInput::Percent))
                .child(
                    text("%")
                        .text_sm()
                        .text_color(move || strip_ink(t.percent.on, true)),
                ),
        )
        .child(strip_words(
            "chart-latest",
            t.latest.label,
            !t.latest.enabled,
            latest,
        ))
        .into_element()
}

/// The model signals' switch: filled while on, quiet and inert while there
/// is no model, its note in its tooltip.
fn signal_switch(key: &str, s: SignalSwitch) -> AnyElement {
    let on = s.on && s.available;
    let name = match s.note {
        Some(note) => format!("{}. {note}", s.label),
        None => s.label,
    };
    strip_glyph(
        "chart-signals",
        Glyph::Model,
        name,
        on,
        s.available,
        ask(key, ChartInput::Signals),
    )
}

/// The words in a chart's top corner, and the Sell and Buy prices under
/// them. The words let the pointer through to the chart.
fn corner(key: String, chart: Memo<CandleChart>, id: Memo<usize>) -> AnyElement {
    let legend = computed(move || chart.with(|c| c.legend.clone()));
    let quotes = computed(move || chart.with(|c| c.quotes.clone()));
    // What stays as the prices move: the two buttons are drawn again only
    // when this changes, as one replaced under a press would never hear it.
    let named = computed(move || {
        quotes.with(|q| {
            q.as_ref()
                .map(|q| (q.press.clone(), q.sell.1.clone(), q.buy.1.clone()))
        })
    });
    let wide = computed(move || chart.with(|c| (c.frame.w - 16.0).max(40.0)));
    view()
        .absolute()
        .left(px(8.0))
        .top(px(8.0))
        .flex_col()
        .items_start()
        .gap_1p5()
        .pointer_events(PointerEvents::BoxNone)
        .child(dynamic(move || {
            let l = legend.get();
            let (up, width) = (l.up, wide.get());
            let tone = move || {
                let t = theme();
                if up {
                    token(UP_TOKEN, t.primary)
                } else {
                    token(DOWN_TOKEN, t.destructive)
                }
            };
            let ink = || token(CHART_TOKENS.ink, theme().foreground);
            let figure = |words: String| {
                text(words)
                    .text_size(px(13.0))
                    .number_of_lines(1)
                    .font_family(numbers)
                    .tabular_nums()
            };
            view()
                .max_w(px(width))
                .flex_col()
                .gap_0p5()
                .pointer_events(PointerEvents::None)
                .child(
                    view()
                        .flex_row()
                        .flex_wrap()
                        .items_center()
                        .gap_x(px(8.0))
                        .child(
                            text(l.title)
                                .test_id("chart-title")
                                .text_size(px(15.0))
                                .number_of_lines(1)
                                .text_color(ink),
                        )
                        .children(l.figures.into_iter().map(|(letter, value)| {
                            view()
                                .flex_row()
                                .items_center()
                                .child(figure(letter).text_color(ink))
                                .child(figure(value).text_color(tone))
                        }))
                        .child(figure(l.change).text_color(tone)),
                )
                .children((!l.studies.is_empty()).then(|| {
                    view()
                        .test_id("chart-studies")
                        .self_start()
                        .max_w(px(width))
                        .flex_col()
                        .gap_0p5()
                        .px(px(4.0))
                        .mx(px(-4.0))
                        .rounded(px(3.0))
                        .bg(behind_words)
                        .children(l.studies.into_iter().map(|(colour, name, value)| {
                            view()
                                .flex_row()
                                .gap_2()
                                .child(figure(name).text_xs().text_color(ink))
                                .child(figure(value).text_xs().text_color(move || {
                                    token(&study_token(colour), theme().foreground)
                                }))
                        }))
                }))
                .into_element()
        }))
        .child(dynamic(move || {
            let Some((names, for_sell, for_buy)) = named.get() else {
                return view().into_element();
            };
            let priced = |of: fn(&Quotes) -> &String| {
                move || quotes.with(|q| q.as_ref().map(|q| of(q).clone()).unwrap_or_default())
            };
            let side = |sell: bool, word: String| {
                let price = priced(if sell { |q| &q.sell.0 } else { |q| &q.buy.0 });
                let ink = move || {
                    if sell {
                        white()
                    } else {
                        token(LOOK_TOKENS.chart_buy_ink, theme().background)
                    }
                };
                let ground = move || {
                    let t = theme();
                    if sell {
                        token(DOWN_TOKEN, t.destructive)
                    } else {
                        token(LOOK_TOKENS.chart_buy, t.primary)
                    }
                };
                let face = view()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .h(px(34.0))
                    .min_w(px(72.0))
                    .px_2()
                    .rounded_md()
                    .bg(ground)
                    .child(
                        text(price)
                            .text_size(px(13.0))
                            .line_height(px(15.0))
                            .number_of_lines(1)
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_family(numbers)
                            .tabular_nums()
                            .text_color(ink),
                    )
                    .child(
                        text(word)
                            .text_size(px(11.0))
                            .line_height(px(13.0))
                            .text_color(ink),
                    );
                let test_id = if sell { "chart-sell" } else { "chart-buy" };
                match &names {
                    None => face
                        .test_id(test_id)
                        .pointer_events(PointerEvents::None)
                        .into_element(),
                    Some((for_sell, for_buy)) => {
                        let name = if sell { for_sell } else { for_buy }.clone();
                        let key = key.clone();
                        button()
                            .test_id(test_id)
                            .accessibility_label(name.clone())
                            .tooltip(text(name))
                            .rounded_md()
                            .hover(|s| s.opacity(0.88))
                            .on_press(move || {
                                post(
                                    &key,
                                    Action::Chart {
                                        chart: id.get_untracked(),
                                        input: ChartInput::Quote { sell },
                                    },
                                );
                            })
                            .child(face)
                            .into_element()
                    }
                }
            };
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .pointer_events(PointerEvents::BoxNone)
                .child(side(true, for_sell))
                .child(
                    text(priced(|q| &q.gap))
                        .text_size(px(11.0))
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(|| token(CHART_TOKENS.ink, theme().foreground)),
                )
                .child(side(false, for_buy))
                .into_element()
        }))
        .into_element()
}

/// How wide the menu a right click opens is, and how high a row of it.
const ORDER_MENU_W: f32 = 290.0;
const ORDER_ROW_H: f32 = 34.0;

/// The menu a right click opened, beside where it was. It is drawn again only
/// when it changes, never for a price, so a press on a row always reaches it.
fn order_menu(key: String, chart: Memo<CandleChart>, id: Memo<usize>) -> AnyElement {
    let menu = computed(move || chart.with(|c| c.menu.clone()));
    let area =
        computed(move || chart.with(|c| (c.frame.w + c.frame.axis_w, c.frame.h + c.frame.time_h)));
    dynamic(move || {
        let Some(m) = menu.get() else {
            return view().into_element();
        };
        let send = |input: ChartInput| {
            let key = key.clone();
            move || {
                post(
                    &key,
                    Action::Chart {
                        chart: id.get_untracked(),
                        input: input.clone(),
                    },
                );
            }
        };
        let (w, h) = area.get();
        #[allow(clippy::cast_precision_loss)]
        let high = 78.0 + ORDER_ROW_H * m.rows.len().max(1) as f32;
        let left = m.at.0.min(w - ORDER_MENU_W - 4.0).max(0.0);
        let top = m.at.1.min(h - high - 4.0).max(0.0);
        let words = |words: String| text(words).text_xs().text_color(|| theme().foreground);
        let step = |test_id: &str, sign: &'static str, name: String, by: i32, can: bool| {
            button()
                .test_id(test_id)
                .accessibility_label(name)
                .disabled(!can)
                .w(px(30.0))
                .h(px(28.0))
                .items_center()
                .justify_center()
                .rounded_md()
                .opacity(if can { 1.0 } else { 0.4 })
                .hover(|s| s.bg(|| token(LOOK_TOKENS.menu_hover, theme().accent)))
                .on_press(send(ChartInput::Lots { by }))
                .child(text(sign).text_sm().text_color(|| theme().foreground))
        };
        let can_order = !m.title.is_empty();
        let count = can_order.then(|| {
            view()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1()
                .child(step(
                    "chart-fewer",
                    "\u{2212}",
                    m.names.0.clone(),
                    -1,
                    m.can.0,
                ))
                .child(
                    words(m.count.clone())
                        .test_id("chart-count")
                        .min_w(px(64.0))
                        .text_center(),
                )
                .child(step("chart-more", "+", m.names.1.clone(), 1, m.can.1))
        });
        let heading = if can_order {
            m.title.clone()
        } else {
            m.why.clone()
        };
        let rows = m.rows.iter().enumerate().map(|(index, (row, buy))| {
            let buy = *buy;
            button()
                .test_id(&format!("chart-order-{index}"))
                .flex_row()
                .items_center()
                .min_h(px(ORDER_ROW_H))
                .px_2()
                .rounded_md()
                .hover(|s| s.bg(|| token(LOOK_TOKENS.menu_hover, theme().accent)))
                .on_press(send(ChartInput::Order { index }))
                .child(text(row.clone()).text_xs().text_color(move || {
                    let t = theme();
                    match buy {
                        Some(true) => token(UP_TOKEN, t.primary),
                        Some(false) => token(DOWN_TOKEN, t.destructive),
                        None => t.foreground,
                    }
                }))
        });
        view()
            .test_id("chart-menu")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(ORDER_MENU_W))
            .flex_col()
            .p_2()
            .gap_0p5()
            .rounded_lg()
            .border_1()
            .border_color(|| token(LOOK_TOKENS.menu_line, theme().border))
            .bg(|| token(LOOK_TOKENS.menu, theme().background))
            .child(words(heading).test_id("chart-menu-title").px_2().py_1())
            .children(count)
            .children(rows)
            .into_element()
    })
    .into_element()
}

/// What the still canvas draws.
#[derive(Clone, Debug, PartialEq)]
struct Still {
    frame: Frame,
    bars: Vec<Bar>,
    volume_top: f64,
    style: Style,
    grid: Vec<f64>,
    times: Vec<f64>,
    levels: Vec<f64>,
    lines: Vec<[(f64, f64); 2]>,
    boxes: Vec<[(f64, f64); 2]>,
    studies: Vec<StudyLine>,
    signals: Vec<SignalMark>,
    zones: Vec<Zone>,
    patterns: Vec<PatternMark>,
    /// The user's own prices: whether each is a buy's, and a position's.
    orders: Vec<(f64, bool, bool)>,
}

impl Still {
    fn of(c: &CandleChart) -> Self {
        Self {
            frame: c.frame,
            bars: c.bars.clone(),
            volume_top: c.volume_top,
            style: c.style,
            grid: c.grid.iter().map(|t| t.at).collect(),
            times: c.times.iter().map(|t| t.at).collect(),
            boxes: c.boxes.clone(),
            // Without the newest candle's values, which every tick moves.
            studies: c
                .studies
                .iter()
                .map(|line| StudyLine {
                    live: None,
                    ..line.clone()
                })
                .collect(),
            levels: c.levels.iter().map(|t| t.at).collect(),
            lines: c.lines.clone(),
            signals: c.signals.clone(),
            zones: c.zones.clone(),
            patterns: c.patterns.clone(),
            orders: c
                .orders
                .iter()
                .map(|line| (line.tag.at, line.buy, line.held))
                .collect(),
        }
    }
}

/// What the live canvas draws.
#[derive(Clone, Debug, PartialEq)]
struct Live {
    frame: Frame,
    style: Style,
    bar: Option<Bar>,
    /// The close before the newest candle, which a line goes on from.
    before: Option<(f64, f64)>,
    /// The indicators' last steps: colour, whether faint, from and to.
    #[allow(clippy::type_complexity)]
    steps: Vec<(usize, bool, (f64, f64), (f64, f64))>,
    volume_top: f64,
    last: f64,
    up: bool,
}

/// Whether the newest candle is one that rose.
fn rising(c: &CandleChart) -> bool {
    c.live
        .as_ref()
        .or(c.bars.last())
        .is_none_or(|b| b.close >= b.open)
}

/// The plot, its axes and their labels, taking the pointer.
fn plot_area(key: String, chart: Memo<CandleChart>, focus: Option<ElementRef>) -> AnyElement {
    let area = signal((0.0_f32, 0.0_f32));
    let hover = signal(None::<(f32, f32)>);
    let id = computed(move || chart.with(|c| c.chart));
    let frame = computed(move || chart.with(|c| c.frame));
    let still = computed(move || chart.with(Still::of));
    let live = computed(move || {
        chart.with(|c| Live {
            frame: c.frame,
            style: c.style,
            bar: c.live,
            before: c.bars.last().map(|b| (b.at, b.close)),
            steps: c
                .studies
                .iter()
                .filter_map(|l| Some((l.colour, l.faint, *l.points.last()?, l.live?)))
                .collect(),
            volume_top: c.volume_top,
            last: c.last.at,
            up: rising(c),
        })
    });
    let pending = computed(move || chart.with(|c| c.pending));
    let linked = computed(move || chart.with(|c| c.linked));
    let corner = corner(key.clone(), chart, id);
    let menu = order_menu(key.clone(), chart, id);
    let tool = computed(move || chart.with(|c| c.tool));
    let send = move |input: ChartInput| {
        post(
            &key,
            Action::Chart {
                chart: id.get_untracked(),
                input,
            },
        );
    };
    let (s1, s2, s3, s4, s5, s6, s7, s8) = (
        send.clone(),
        send.clone(),
        send.clone(),
        send.clone(),
        send.clone(),
        send.clone(),
        send.clone(),
        send,
    );
    let plot = view()
        .test_id("chart-plot")
        .flex_1()
        .min_h(px(120.0))
        .relative()
        .cursor(move || match tool.get() {
            Tool::Pan => Cursor::Default,
            _ => Cursor::Crosshair,
        })
        .on_layout(move |b: &Bounds<Points>| {
            let size = (b.size.width.0, b.size.height.0);
            if area.get_untracked() != size {
                area.set(size);
                s1(ChartInput::Area {
                    w: size.0,
                    h: size.1,
                });
            }
        })
        .on_wheel(move |e: &WheelEvent| {
            let (dx, dy) = match e.delta {
                WheelDelta::Points(p) => (p.x.0, p.y.0),
                WheelDelta::Lines(l) => (l.x * WHEEL_LINE, l.y * WHEEL_LINE),
            };
            s2(ChartInput::Wheel { dx, dy });
        })
        .on_mouse_move(move |e: &MouseEvent| {
            let at = (e.position.x.0, e.position.y.0);
            hover.set(Some(at));
            s3(ChartInput::Hover { x: at.0, y: at.1 });
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            hover.set(None);
            s4(ChartInput::Leave);
        })
        .on_aux_click(move |e: &AuxClickEvent| {
            if matches!(e.button, AuxClickButton::Right) {
                s5(ChartInput::Menu {
                    x: e.position.x.0,
                    y: e.position.y.0,
                });
            }
        })
        .claim_touches(TouchClaim::on_start())
        .keep_touches(true)
        .on_responder_grant(move |e: &ResponderEvent| {
            if let Some(focus) = focus {
                focus.focus();
            }
            s6(ChartInput::Grab {
                x: e.location.x.0,
                y: e.location.y.0,
            });
        })
        .on_responder_move(move |e: &ResponderEvent| {
            s7(ChartInput::Drag {
                dx: e.gesture.delta.x.0,
            });
        })
        .on_responder_release(move |_: &ResponderEvent| s8(ChartInput::Release))
        .child(
            canvas(move || still.with(|s| still_drawing(s, area.get())))
                .test_id("chart-still")
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .w_full()
                .h_full(),
        )
        .child(
            canvas(move || live.with(live_drawing))
                .test_id("chart-live")
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .w_full()
                .h_full(),
        )
        .child(
            canvas(move || pointer_drawing(frame.get(), hover.get(), pending.get(), linked.get()))
                .test_id("chart-pointer")
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .w_full()
                .h_full(),
        )
        .child(labels(chart, frame, hover))
        .child(corner);
    // The menu lies beside the plot, not in it, or a press on a row would
    // also be one on the chart, which closes the menu first.
    view()
        .flex_1()
        .min_h(px(120.0))
        .flex_col()
        .relative()
        .child(plot)
        .child(menu)
        .into_element()
}

/// A colour as the canvas takes it.
fn hsla(c: AdaptiveColor) -> Hsla {
    color(c)
}

/// The colour of a chart token, or `fallback`.
fn chart_ink(token: &str, fallback: AdaptiveColor) -> Hsla {
    hsla(theme().color(token).unwrap_or(fallback))
}

/// The colour of a rising or a falling candle.
fn candle_ink(bar: &Bar) -> Hsla {
    let t = theme();
    if bar.close >= bar.open {
        chart_ink(UP_TOKEN, t.primary)
    } else {
        chart_ink(DOWN_TOKEN, t.destructive)
    }
}

/// The ground, the grid, the closed candles and the drawings.
fn still_drawing(s: &Still, (width, height): (f32, f32)) -> Painter {
    let t = theme();
    let f = s.frame;
    let ground = CanvasGradient::linear(point(px(0.0), px(0.0)), point(px(0.0), px(f.h)))
        .add_color_stop(
            percentage(0.0),
            chart_ink(CHART_TOKENS.plot_top, t.background),
        )
        .add_color_stop(
            percentage(1.0),
            chart_ink(CHART_TOKENS.plot_bottom, t.background),
        );
    let grid = chart_ink(CHART_TOKENS.grid, t.border);
    let mut d = Painter::new()
        .fill_color(chart_ink(CHART_TOKENS.paper, t.background))
        .fill_rect(0.0, 0.0, width, height)
        .fill_style(ground)
        .fill_rect(0.0, 0.0, f.w, f.h);
    for &level in &s.grid {
        d = d
            .fill_color(grid)
            .fill_rect(0.0, f.y(level).round(), f.w, 1.0);
    }
    for x in s.times.iter().map(|&at| f.x(at).round()) {
        if (0.0..f.w).contains(&x) {
            d = d.fill_color(grid).fill_rect(x, 0.0, 1.0, f.h);
        }
    }
    d = d
        .save()
        .begin_path()
        .rect(bounds(point(px(0.0), px(0.0)), size(px(f.w), px(f.h))))
        .clip();
    for z in &s.zones {
        let (x0, x1) = (f.x(z.from), f.x(z.to) + f.bar_w / 2.0);
        let (y0, y1) = (f.y(z.high), f.y(z.low));
        let ink = tone_ink(Some(z.up));
        d = d
            .fill_color(ink.opacity(0.14))
            .fill_rect(x0, y0, x1 - x0, y1 - y0)
            .fill_color(ink.opacity(0.5))
            .fill_rect(x0, y0, x1 - x0, 1.0)
            .fill_rect(x0, y1, x1 - x0, 1.0);
    }
    for bar in &s.bars {
        d = volume(d, &f, bar, s.volume_top);
    }
    match s.style {
        Style::Candles | Style::Hollow => {
            for bar in &s.bars {
                d = candle(d, &f, bar, s.style);
            }
        }
        Style::Line | Style::Area => {
            let closes: Vec<_> = s.bars.iter().map(|b| (b.at, b.close)).collect();
            if s.style == Style::Area {
                d = wash(d, &f, &closes);
            }
            d = line(d, &f, &closes, line_ink(), 2.0);
        }
    }
    for study in &s.studies {
        d = line(
            d,
            &f,
            &study.points,
            study_ink(study.colour, study.faint),
            1.5,
        );
    }
    for mark in &s.signals {
        d = call_mark(d, &f, mark);
    }
    for mark in &s.patterns {
        d = pattern_mark(d, &f, mark);
    }
    let ink = chart_ink(CHART_TOKENS.ink, t.foreground);
    let drawn = hsla(t.primary);
    for [a, b] in &s.boxes {
        let (x0, x1) = (f.x(a.0).min(f.x(b.0)), f.x(a.0).max(f.x(b.0)));
        let (y0, y1) = (f.y(a.1).min(f.y(b.1)), f.y(a.1).max(f.y(b.1)));
        d = d
            .fill_color(drawn.opacity(0.14))
            .fill_rect(x0, y0, x1 - x0, y1 - y0)
            .fill_color(drawn)
            .fill_rect(x0, y0, x1 - x0, 1.0)
            .fill_rect(x0, y1, x1 - x0, 1.0)
            .fill_rect(x0, y0, 1.0, y1 - y0)
            .fill_rect(x1, y0, 1.0, y1 - y0);
    }
    for &level in &s.levels {
        d = d.fill_color(ink).fill_rect(0.0, f.y(level), f.w, 1.0);
    }
    for [a, b] in &s.lines {
        d = d
            .stroke_color(ink)
            .line_width(1.5)
            .begin_path()
            .move_to(f.x(a.0), f.y(a.1))
            .line_to(f.x(b.0), f.y(b.1))
            .stroke();
    }
    for &(at, buy, held) in &s.orders {
        let y = f.y(at).round();
        d = d.fill_color(tone_ink(Some(buy)));
        d = if held {
            d.fill_rect(0.0, y, f.w, 1.0)
        } else {
            dashes(d, y, f.w, 6.0, 3.0)
        };
    }
    d.restore()
}

/// The colour of the line through the closes.
fn line_ink() -> Hsla {
    chart_ink(&study_token(0), theme().primary)
}

/// An indicator's colour, fainter for an outer band.
fn study_ink(colour: usize, faint: bool) -> Hsla {
    let ink = chart_ink(&study_token(colour), theme().foreground);
    if faint { ink.opacity(0.55) } else { ink }
}

/// A line through `points`, each an (index, price).
fn line(d: Painter, f: &Frame, points: &[(f64, f64)], ink: Hsla, width: f32) -> Painter {
    let Some((first, rest)) = points.split_first() else {
        return d;
    };
    let mut d = d
        .stroke_color(ink)
        .line_width(width)
        .begin_path()
        .move_to(f.x(first.0), f.y(first.1));
    for &(at, price) in rest {
        d = d.line_to(f.x(at), f.y(price));
    }
    d.stroke()
}

/// The wash under the line through `points`.
fn wash(d: Painter, f: &Frame, points: &[(f64, f64)]) -> Painter {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return d;
    };
    let mut d = d
        .fill_color(line_ink().opacity(0.14))
        .begin_path()
        .move_to(f.x(first.0), f.h);
    for &(at, price) in points {
        d = d.line_to(f.x(at), f.y(price));
    }
    d.line_to(f.x(last.0), f.h).close_path().fill()
}

/// One candle's volume, against `top` and never past a sixth and a bit of
/// the plot.
#[allow(clippy::cast_possible_truncation)]
fn volume(d: Painter, f: &Frame, bar: &Bar, top: f64) -> Painter {
    if top <= 0.0 {
        return d;
    }
    let most = f.h * 0.11;
    let high = (most * (bar.volume / top) as f32).min(most);
    let (left, width) = body(f, bar);
    d.fill_color(candle_ink(bar).opacity(0.18))
        .fill_rect(left, f.h - high, width, high)
}

/// A candle's body: its left edge and its width, on whole points so every
/// candle is as wide as the next.
fn body(f: &Frame, bar: &Bar) -> (f32, f32) {
    let width = (f.bar_w * 0.78).floor().max(1.0);
    // An odd width has a middle point for the wick.
    let width = if width > 2.0 && width % 2.0 == 0.0 {
        width - 1.0
    } else {
        width
    };
    ((f.x(bar.at) - width / 2.0).round(), width)
}

/// One candle: its wick, and its body filled, or in outline when it rose
/// and `style` is hollow.
fn candle(d: Painter, f: &Frame, bar: &Bar, style: Style) -> Painter {
    let ink = candle_ink(bar);
    let (left, width) = body(f, bar);
    let middle = left + (width / 2.0).floor();
    let top = f.y(bar.open.max(bar.close)).round();
    let bottom = f.y(bar.open.min(bar.close)).round().max(top + 1.0);
    let (high, low) = (f.y(bar.high).round(), f.y(bar.low).round());
    let d = d.fill_color(ink);
    if style == Style::Hollow && bar.close >= bar.open && width >= 3.0 {
        return d
            .fill_rect(middle, high, 1.0, (top - high).max(0.0))
            .fill_rect(middle, bottom, 1.0, (low - bottom).max(0.0))
            .fill_rect(left, top, width, 1.0)
            .fill_rect(left, bottom - 1.0, width, 1.0)
            .fill_rect(left, top, 1.0, bottom - top)
            .fill_rect(left + width - 1.0, top, 1.0, bottom - top);
    }
    d.fill_rect(middle, high, 1.0, (low - high).max(1.0))
        .fill_rect(left, top, width, bottom - top)
}

/// A call's mark: a rising triangle under a long's candle, a falling one
/// over a short's, in the rise's and the fall's colours, and a small quiet
/// dot under a flat's.
fn call_mark(d: Painter, f: &Frame, mark: &SignalMark) -> Painter {
    let t = theme();
    let x = f.x(mark.at);
    let size = (f.bar_w * 0.8).clamp(4.0, 9.0);
    let gap = 3.0;
    let y = f.y(mark.anchor);
    match mark.call {
        Call::Long => {
            let top = y + gap;
            d.fill_color(chart_ink(UP_TOKEN, t.primary))
                .begin_path()
                .move_to(x, top)
                .line_to(x + size / 2.0, top + size)
                .line_to(x - size / 2.0, top + size)
                .close_path()
                .fill()
        }
        Call::Short => {
            let bottom = y - gap;
            d.fill_color(chart_ink(DOWN_TOKEN, t.destructive))
                .begin_path()
                .move_to(x, bottom)
                .line_to(x + size / 2.0, bottom - size)
                .line_to(x - size / 2.0, bottom - size)
                .close_path()
                .fill()
        }
        Call::Flat => {
            let dot = (size / 3.0).max(2.0);
            d.fill_color(chart_ink(CHART_TOKENS.cross, t.muted_foreground))
                .fill_rect(x - dot / 2.0, y + gap, dot, dot)
        }
    }
}

/// The colour of a rise, a fall or neither.
fn tone_ink(up: Option<bool>) -> Hsla {
    let t = theme();
    match up {
        Some(true) => chart_ink(UP_TOKEN, t.primary),
        Some(false) => chart_ink(DOWN_TOKEN, t.destructive),
        None => chart_ink(CHART_TOKENS.cross, t.muted_foreground),
    }
}

/// A pattern's diamond: under the candle for a rise, over it otherwise, and
/// clear of a model's call on the same candle.
fn pattern_mark(d: Painter, f: &Frame, mark: &PatternMark) -> Painter {
    let half = (f.bar_w * 0.45).clamp(2.5, 5.0);
    let away = 12.0 + half;
    let x = f.x(mark.at);
    let y = match mark.up {
        Some(true) => f.y(mark.anchor) + away,
        _ => f.y(mark.anchor) - away,
    };
    d.fill_color(tone_ink(mark.up))
        .begin_path()
        .move_to(x, y - half)
        .line_to(x + half, y)
        .line_to(x, y + half)
        .line_to(x - half, y)
        .close_path()
        .fill()
}

/// Dashes across from `x` to `to` at `y`, `on` points drawn and `off` left.
fn dashes(mut d: Painter, y: f32, to: f32, on: f32, off: f32) -> Painter {
    let mut x = 0.0;
    while x < to {
        d = d.fill_rect(x, y, on.min(to - x), 1.0);
        x += on + off;
    }
    d
}

/// The newest candle, the indicators' last steps and the last price's line.
fn live_drawing(l: &Live) -> Painter {
    let f = l.frame;
    let mut d = Painter::new()
        .save()
        .begin_path()
        .rect(bounds(point(px(0.0), px(0.0)), size(px(f.w), px(f.h))))
        .clip();
    if let Some(bar) = &l.bar {
        d = volume(d, &f, bar, l.volume_top.max(bar.volume));
        d = match l.style {
            Style::Candles | Style::Hollow => candle(d, &f, bar, l.style),
            Style::Line | Style::Area => {
                let step: Vec<_> = l.before.into_iter().chain([(bar.at, bar.close)]).collect();
                if l.style == Style::Area {
                    d = wash(d, &f, &step);
                }
                line(d, &f, &step, line_ink(), 2.0)
            }
        };
    }
    for &(colour, faint, from, to) in &l.steps {
        d = line(d, &f, &[from, to], study_ink(colour, faint), 1.5);
    }
    let t = theme();
    let ink = if l.up {
        chart_ink(UP_TOKEN, t.primary)
    } else {
        chart_ink(DOWN_TOKEN, t.destructive)
    };
    dashes(d.fill_color(ink), f.y(l.last).round(), f.w, 1.0, 2.0).restore()
}

/// The crosshair, here or where a linked chart's is, and a trend line being
/// drawn to the pointer.
fn pointer_drawing(
    f: Frame,
    hover: Option<(f32, f32)>,
    pending: Option<(f64, f64)>,
    linked: Option<(f64, f64)>,
) -> Painter {
    let t = theme();
    let cross = chart_ink(CHART_TOKENS.cross, t.muted_foreground);
    let mut d = Painter::new();
    let Some((x, y)) = hover.filter(|&at| f.contains(at)) else {
        // The pointer is in a linked chart: its candle, and its price while
        // that is in view here.
        let Some((x, y)) = linked.map(|(i, p)| (f.x(i), f.y(p))) else {
            return d;
        };
        d = d.fill_color(cross);
        if (0.0..f.h).contains(&y) {
            d = dashes(d, y.round(), f.w, 5.0, 4.0);
        }
        return if (0.0..f.w).contains(&x) {
            dashes_down(d, x.round(), f.h)
        } else {
            d
        };
    };
    let ink = chart_ink(CHART_TOKENS.ink, t.foreground);
    if let Some((i, p)) = pending {
        d = d
            .stroke_color(ink.opacity(0.6))
            .line_width(1.5)
            .begin_path()
            .move_to(f.x(i), f.y(p))
            .line_to(x, y)
            .stroke();
    }
    d = dashes(d.fill_color(cross), y.round(), f.w, 5.0, 4.0);
    dashes_down(d, x.round(), f.h)
}

/// The crosshair's upright line at `x`, down to `to`.
fn dashes_down(mut d: Painter, x: f32, to: f32) -> Painter {
    let mut top = 0.0;
    while top < to {
        d = d.fill_rect(x, top, 1.0, 5.0_f32.min(to - top));
        top += 9.0;
    }
    d
}

/// How wide `text` is drawn at `size`.
fn measure(size: f32, words: &str) -> f32 {
    let family = theme().font_mono.clone().unwrap_or_default();
    let family = if family.is_empty() {
        "system-ui".to_owned()
    } else {
        family.to_string()
    };
    measure_text(&format!("{size}px {family}"), words).0
}

/// A label in the numbers typeface, its left edge at `x`.
fn label(words: String, x: f32, size: f32, ink: AdaptiveColor) -> Text {
    let w = measure(size, &words) + 10.0;
    text(words)
        .absolute()
        .left(px(x))
        .w(px(w))
        .number_of_lines(1)
        .text_size(px(size))
        .font_family(|| theme().font_mono.clone().unwrap_or_default())
        .tabular_nums()
        .text_color(move || ink)
}

/// A tag on the price axis at `y`: its words on a ground.
fn tag(words: String, f: &Frame, y: f32, ground: AdaptiveColor, ink: AdaptiveColor) -> View {
    let half = (f.label_px * 0.78).round();
    view()
        .absolute()
        .left(px(f.w))
        .top(px((y - half).round()))
        .w(px((f.axis_w - 2.0).max(10.0)))
        .h(px(half * 2.0))
        .justify_center()
        .items_center()
        .rounded(px(2.0))
        .bg(move || ground)
        .child(
            text(words)
                .number_of_lines(1)
                .text_size(px(f.label_px))
                .font_family(|| theme().font_mono.clone().unwrap_or_default())
                .tabular_nums()
                .text_color(move || ink),
        )
}

/// The ground behind words that lie over the candles, so that they can be
/// read there.
fn behind_words() -> AdaptiveColor {
    token(CHART_TOKENS.plot_top, theme().background).opacity(0.78)
}

/// The token's colour in the host's theme, or `fallback`.
fn token(name: &str, fallback: AdaptiveColor) -> AdaptiveColor {
    theme().color(name).unwrap_or(fallback)
}

/// The axes' labels, the drawings' tags, the last price's tag and the
/// crosshair's, none of them taking the pointer.
fn labels(
    chart: Memo<CandleChart>,
    frame: Memo<Frame>,
    hover: Signal<Option<(f32, f32)>>,
) -> AnyElement {
    let grid = computed(move || chart.with(|c| c.grid.clone()));
    let times = computed(move || chart.with(|c| c.times.clone()));
    let levels = computed(move || chart.with(|c| c.levels.clone()));
    let last = computed(move || chart.with(|c| c.last.clone()));
    let readout = computed(move || chart.with(|c| c.readout.clone()));
    let up = computed(move || chart.with(rising));
    let notes = computed(move || chart.with(|c| c.notes.clone()));
    let orders = computed(move || chart.with(|c| c.orders.clone()));
    let last_y = computed(move || frame.with(|f| f.y(last.with(|l| l.at))));
    let layer = || {
        view()
            .absolute()
            .left(px(0.0))
            .top(px(0.0))
            .w_full()
            .h_full()
            .pointer_events(PointerEvents::None)
    };
    layer()
        .child(dynamic(move || {
            // The grid's labels; one the last price's tag would cover is
            // hidden while it does.
            let f = frame.get();
            let axis = token(CHART_TOKENS.axis, theme().muted_foreground);
            layer()
                .children(grid.get().into_iter().map(|t| {
                    let y = f.y(t.at);
                    let near = f.label_px * 1.4;
                    label(t.text, f.w + 8.0, f.label_px, axis)
                        .top(px(y - f.label_px * 0.6))
                        .opacity(move || {
                            if (y - last_y.get()).abs() < near {
                                0.0_f32
                            } else {
                                1.0_f32
                            }
                        })
                }))
                .into_element()
        }))
        .child(dynamic(move || {
            let f = frame.get();
            let axis = token(CHART_TOKENS.axis, theme().muted_foreground);
            layer()
                .children(times.get().into_iter().filter_map(|t| {
                    let half = measure(f.label_px, &t.text) / 2.0;
                    let x = f.x(t.at) - half;
                    (x >= 0.0).then(|| {
                        label(t.text, x, f.label_px, axis)
                            .top(px(f.h + (f.time_h - f.label_px * 1.3) / 2.0))
                    })
                }))
                .into_element()
        }))
        .child(dynamic(move || {
            let f = frame.get();
            let t = theme();
            let (ground, ink) = (
                token(CHART_TOKENS.ink, t.foreground),
                token(CHART_TOKENS.paper, t.background),
            );
            layer()
                .children(
                    levels
                        .get()
                        .into_iter()
                        .map(|l| tag(l.text, &f, f.y(l.at), ground, ink)),
                )
                .into_element()
        }))
        .child(dynamic(move || {
            // The user's own orders and position: words on the line, at the
            // plot's right, and the price on the axis.
            let f = frame.get();
            let t = theme();
            let paper = token(CHART_TOKENS.paper, t.background);
            layer()
                .children(
                    orders
                        .get()
                        .into_iter()
                        .enumerate()
                        .map(|(i, line)| (i, f.y(line.tag.at), line))
                        .filter(|(_, y, _)| *y > 0.0 && *y < f.h)
                        .flat_map(|(i, y, line)| {
                            let ink = if line.buy {
                                token(UP_TOKEN, t.primary)
                            } else {
                                token(DOWN_TOKEN, t.destructive)
                            };
                            let w = measure(f.label_px, &line.words) + 16.0;
                            let half = (f.label_px * 0.8).round();
                            let words = view()
                                .absolute()
                                .left(px((f.w - w - 6.0).max(0.0)))
                                .top(px((y - half).round()))
                                .w(px(w))
                                .h(px(half * 2.0))
                                .items_center()
                                .justify_center()
                                .rounded(px(2.0))
                                .border_1()
                                .border_color(move || ink)
                                .bg(move || paper)
                                .child(
                                    text(line.words)
                                        .test_id(&format!("chart-own-{i}"))
                                        .number_of_lines(1)
                                        .text_size(px(f.label_px))
                                        .text_color(move || ink),
                                );
                            [words, tag(line.tag.text, &f, y, ink, paper)]
                        }),
                )
                .into_element()
        }))
        .child(dynamic(move || {
            // The words beside the drawings, on the plot's right.
            let f = frame.get();
            let ink = token(CHART_TOKENS.ink, theme().foreground);
            layer()
                .children(
                    notes
                        .get()
                        .into_iter()
                        .map(|(at, words)| ((f.x(at.0), f.y(at.1)), words))
                        .filter(|((x, y), _)| *x > 0.0 && *x < f.w && *y > 0.0 && *y < f.h)
                        .map(|((x, y), words)| {
                            label(words, x + 6.0, f.label_px, ink)
                                .top(px(y - f.label_px * 0.6))
                                .bg(behind_words)
                        }),
                )
                .into_element()
        }))
        .child(dynamic(move || {
            let f = frame.get();
            let t = theme();
            let l = last.get();
            let (ground, ink) = if up.get() {
                (
                    token(LOOK_TOKENS.chart_buy, t.primary),
                    token(LOOK_TOKENS.chart_buy_ink, t.background),
                )
            } else {
                (token(DOWN_TOKEN, t.destructive), white())
            };
            tag(l.text, &f, f.y(l.at), ground, ink)
                .test_id("chart-last")
                .into_element()
        }))
        .child(dynamic(move || {
            let f = frame.get();
            let (Some((x, y)), Some(read)) =
                (hover.get().filter(|&at| f.contains(at)), readout.get())
            else {
                return view().into_element();
            };
            let t = theme();
            let (ground, ink) = (
                token(LOOK_TOKENS.chart_on, t.muted),
                token(LOOK_TOKENS.chart_on_ink, t.foreground),
            );
            let time = read.time.map(|words| {
                let w = measure(f.label_px, &words) + 16.0;
                let left = (x - w / 2.0).clamp(0.0, (f.w - w).max(0.0));
                view()
                    .absolute()
                    .left(px(left))
                    .top(px(f.h + 2.0))
                    .h(px(f.time_h - 4.0))
                    .justify_center()
                    .px(px(8.0))
                    .rounded(px(2.0))
                    .bg(move || ground)
                    .child(
                        text(words)
                            .test_id("chart-cross-time")
                            .number_of_lines(1)
                            .text_size(px(f.label_px))
                            .font_family(|| theme().font_mono.clone().unwrap_or_default())
                            .tabular_nums()
                            .text_color(move || ink),
                    )
            });
            layer()
                .child(tag(read.price, &f, y, ground, ink).test_id("chart-cross-price"))
                .children(time)
                .into_element()
        }))
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_chart_input_names_itself_in_words() {
        let act = Action::Chart {
            chart: 2,
            input: ChartInput::Wheel { dx: 0.0, dy: -40.0 },
        };
        assert_eq!(
            serde_json::to_value(&act).unwrap(),
            json!({ "action": "chart", "chart": 2, "input": { "input": "wheel", "dx": 0.0, "dy": -40.0 } })
        );
        let tool = Action::Chart {
            chart: 0,
            input: ChartInput::Tool { tool: Tool::Level },
        };
        let back: Action = serde_json::from_value(serde_json::to_value(&tool).unwrap()).unwrap();
        assert_eq!(back, tool);
    }

    #[test]
    fn the_frame_maps_candles_and_prices_into_the_plot() {
        let f = Frame {
            w: 800.0,
            h: 400.0,
            first: 100.0,
            bar_w: 8.0,
            lo: 24_000.0,
            hi: 24_200.0,
            axis_w: 70.0,
            time_h: 20.0,
            label_px: 11.0,
        };
        assert_eq!(f.x(100.0), 4.0);
        assert_eq!(f.x(199.5), 800.0);
        assert_eq!(f.y(24_200.0), 0.0);
        assert_eq!(f.y(24_000.0), 400.0);
        assert_eq!(f.y(24_100.0), 200.0);
        assert!(f.contains((0.0, 0.0)) && !f.contains((800.0, 0.0)));
        // A flat span puts every price in the middle.
        let flat = Frame {
            lo: 1.0,
            hi: 1.0,
            ..f
        };
        assert_eq!(flat.y(5.0), 200.0);
    }

    #[test]
    fn the_still_part_is_the_same_while_only_the_newest_candle_moves() {
        let bar = |at: f64, close: f64| Bar {
            at,
            open: 100.0,
            high: 102.0,
            low: 99.0,
            close,
            volume: 75.0,
        };
        let chart = CandleChart {
            bars: vec![bar(1.0, 101.0), bar(2.0, 99.5)],
            live: Some(bar(3.0, 100.5)),
            last: Tag {
                at: 100.5,
                text: "100.50".into(),
            },
            ..CandleChart::default()
        };
        let mut ticked = chart.clone();
        ticked.live = Some(bar(3.0, 101.5));
        ticked.last = Tag {
            at: 101.5,
            text: "101.50".into(),
        };
        assert_eq!(Still::of(&chart), Still::of(&ticked));
        // A candle closes: the still part changes.
        let mut closed = ticked.clone();
        closed.bars.push(bar(3.0, 101.5));
        closed.live = Some(bar(4.0, 101.5));
        assert_ne!(Still::of(&chart), Still::of(&closed));
    }

    #[test]
    fn the_models_calls_are_part_of_the_still_drawing_and_named_in_words() {
        let chart = CandleChart::default();
        let mut marked = chart.clone();
        marked.signals.push(SignalMark {
            at: 3.0,
            call: Call::Long,
            anchor: 99.0,
        });
        assert_ne!(Still::of(&chart), Still::of(&marked));
        assert_eq!(
            serde_json::to_value(marked.signals[0]).unwrap(),
            json!({ "at": 3.0, "call": "long", "anchor": 99.0 })
        );
        let act = Action::Chart {
            chart: 0,
            input: ChartInput::Signals,
        };
        assert_eq!(
            serde_json::to_value(&act).unwrap(),
            json!({ "action": "chart", "chart": 0, "input": { "input": "signals" } })
        );
        // Strips and a chart that leave things out still read.
        let old: Toolbar = serde_json::from_value(json!({ "tool": "trend" })).unwrap();
        assert_eq!(old.tool, Tool::Trend);
        assert!(old.signals.is_none() && old.picker.is_none());
    }

    #[test]
    fn a_strips_press_is_for_every_chart_and_the_pointers_for_its_own() {
        for all in [
            ChartInput::Tool { tool: Tool::Fib },
            ChartInput::Interval { index: 1 },
            ChartInput::Span { index: 0 },
            ChartInput::Magnet,
            ChartInput::Clear,
        ] {
            assert!(all.from_strips(), "{all:?}");
        }
        for own in [
            ChartInput::Grab { x: 1.0, y: 1.0 },
            ChartInput::Leave,
            ChartInput::Quote { sell: true },
        ] {
            assert!(!own.from_strips(), "{own:?}");
        }
    }
}
