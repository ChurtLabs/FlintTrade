//! The candle chart on NSH: candles and volume, the price grid, the time
//! labels, trend and horizontal lines, the last price and a crosshair; and
//! the chart widget around one, with its instrument picker; and, while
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
//!   following the pointer without the host.
//!
//! Every label (the axes, the tags) is a text view over them, as canvas
//! text is approximate on some platforms.

use nsh_base::{button, theme};
use nsh_core::canvas::CanvasGradient;
use nsh_core::prelude::*;
use serde::{Deserialize, Serialize};

use super::options::{self, Choices};
use super::{Action, numbers, post, tab_button};
use crate::theme::{CHART_TOKENS, DOWN_TOKEN, UP_TOKEN};

/// How far one line of a mouse wheel turns, in points: the host's zoom
/// reads points.
const WHEEL_LINE: f32 = 20.0;

/// The chart widget: an instrument picker, the price, and the chart or
/// why there is none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CandleWidget {
    /// The words before the picker.
    pub picker_label: String,
    /// The instruments on offer.
    pub picker: Option<Choices>,
    /// What it shows and its price, or that there is none.
    pub price: String,
    /// The chart; none while the market has no price for it.
    pub chart: Option<CandleChart>,
    /// What shows in place of the chart.
    pub no_price: String,
}

/// One chart, scaled and worded by the host.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CandleChart {
    /// Which of the widget's charts a press names.
    pub chart: usize,
    /// The tool buttons.
    pub tools: Tools,
    /// A short note beside the tools, such as the frame rate.
    #[serde(default)]
    pub overlay: Option<String>,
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
    /// The first end of a trend line being drawn.
    #[serde(default)]
    pub pending: Option<(f64, f64)>,
    /// What the crosshair reads, where the host last heard the pointer.
    #[serde(default)]
    pub readout: Option<Readout>,
    /// The adopted model's call on each closed candle in view, while its
    /// switch is on.
    #[serde(default)]
    pub signals: Vec<SignalMark>,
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

/// The tool buttons: which tool is in use and each button's words.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tools {
    /// The tool in use.
    pub tool: Tool,
    /// The pan tool's words.
    pub pan: String,
    /// The trend line tool's words.
    pub trend: String,
    /// The horizontal line tool's words.
    pub level: String,
    /// The words on the button that clears the drawings.
    pub clear: String,
    /// The words on the button that goes back to the latest candle.
    pub latest: String,
    /// The model signals' switch, on a chart that offers one.
    #[serde(default)]
    pub signals: Option<SignalSwitch>,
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
    /// A press draws a horizontal line.
    Level,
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
    /// A right click.
    Cancel,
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
}

/// The chart widget `widget` holds, for the widget `key`.
pub(super) fn draw_widget(key: String, widget: Memo<CandleWidget>) -> AnyElement {
    let head = computed(move || {
        widget.with(|w| (w.picker_label.clone(), w.picker.clone(), w.price.clone()))
    });
    let shown = computed(move || widget.with(|w| w.chart.is_some()));
    let k1 = key.clone();
    view()
        .size_full()
        .flex_col()
        .child(dynamic(move || {
            let (label, picker, price) = head.get();
            options::row()
                .flex_none()
                .px_2()
                .py_1()
                .border_b_1()
                .border_color(move || theme().border)
                .child(
                    text(label)
                        .text_xs()
                        .text_color(move || theme().muted_foreground),
                )
                .children(picker.map(|r| options::choices(&k1, r)))
                .child(view().flex_1())
                .child(
                    text(price)
                        .test_id("chart-price")
                        .text_sm()
                        .font_family(numbers)
                        .tabular_nums()
                        .text_color(move || theme().foreground),
                )
                .into_element()
        }))
        .child(dynamic(move || {
            if shown.get() {
                let first = widget
                    .with_untracked(|w| w.chart.clone())
                    .unwrap_or_default();
                return draw_chart(
                    key.clone(),
                    computed(move || widget.with(|w| w.chart.clone()).unwrap_or(first.clone())),
                    None,
                );
            }
            view()
                .flex_1()
                .items_center()
                .justify_center()
                .child(
                    text(move || widget.with(|w| w.no_price.clone()))
                        .test_id("chart-no-price")
                        .text_sm()
                        .text_color(move || theme().muted_foreground),
                )
                .into_element()
        }))
        .into_element()
}

/// The chart `chart` holds, with its tools over it, for the widget `key`.
/// A grab on it gives `focus` the keyboard, when there is one.
pub(super) fn draw_chart(
    key: String,
    chart: Memo<CandleChart>,
    focus: Option<ElementRef>,
) -> AnyElement {
    let tools = computed(move || chart.with(|c| (c.chart, c.tools.clone(), c.overlay.clone())));
    let k1 = key.clone();
    view()
        .flex_1()
        .min_h_0()
        .flex_col()
        .child(dynamic(move || {
            let (id, tools, overlay) = tools.get();
            tool_row(&k1, id, tools, overlay)
        }))
        .child(plot_area(key, chart, focus))
        .into_element()
}

/// The tool buttons, and the note beside them.
fn tool_row(key: &str, id: usize, t: Tools, overlay: Option<String>) -> AnyElement {
    let tool = |label: String, which: Tool| {
        let key = key.to_owned();
        tab_button(label, t.tool == which, move || {
            post(
                &key,
                Action::Chart {
                    chart: id,
                    input: ChartInput::Tool { tool: which },
                },
            );
        })
    };
    let plain = |label: String, input: ChartInput| {
        let key = key.to_owned();
        button()
            .rounded_md()
            .px_2()
            .py_0p5()
            .active(|s| s.bg(move || theme().accent))
            .on_press(move || {
                post(
                    &key,
                    Action::Chart {
                        chart: id,
                        input: input.clone(),
                    },
                );
            })
            .child(text(label).text_xs().text_color(move || theme().foreground))
            .into_element()
    };
    view()
        .flex_none()
        .flex_row()
        .items_center()
        .gap_1()
        .p_1()
        .child(tool(t.pan, Tool::Pan))
        .child(tool(t.trend, Tool::Trend))
        .child(tool(t.level, Tool::Level))
        .child(plain(t.clear, ChartInput::Clear))
        .child(plain(t.latest, ChartInput::Latest))
        .children(t.signals.map(|s| signal_switch(key, id, s)))
        .child(view().flex_1())
        .children(overlay.map(|words| {
            text(words)
                .text_xs()
                .font_family(numbers)
                .text_color(move || theme().muted_foreground)
        }))
        .into_element()
}

/// The model signals' switch: outlined, filled while on, quiet and
/// inert while there is no model; its note after it.
fn signal_switch(key: &str, id: usize, s: SignalSwitch) -> AnyElement {
    let (key, on, available) = (key.to_owned(), s.on && s.available, s.available);
    view()
        .flex_row()
        .items_center()
        .gap_1()
        .child(
            button()
                .test_id("chart-signals")
                .selected(on)
                .rounded_md()
                .px_2()
                .py_0p5()
                .border_1()
                .border_color(move || theme().border)
                .when(on, |b| b.bg(move || theme().accent))
                .when(available, |b| b.active(|s| s.bg(move || theme().accent)))
                .on_press(move || {
                    if available {
                        post(
                            &key,
                            Action::Chart {
                                chart: id,
                                input: ChartInput::Signals,
                            },
                        );
                    }
                })
                .child(text(s.label).text_xs().text_color(move || {
                    if available {
                        theme().foreground
                    } else {
                        theme().muted_foreground
                    }
                })),
        )
        .children(s.note.map(|note| {
            text(note)
                .test_id("chart-signals-note")
                .text_xs()
                .text_color(move || theme().muted_foreground)
        }))
        .into_element()
}

/// What the still canvas draws.
#[derive(Clone, Debug, PartialEq)]
struct Still {
    frame: Frame,
    bars: Vec<Bar>,
    volume_top: f64,
    grid: Vec<f64>,
    levels: Vec<f64>,
    lines: Vec<[(f64, f64); 2]>,
    signals: Vec<SignalMark>,
}

impl Still {
    fn of(c: &CandleChart) -> Self {
        Self {
            frame: c.frame,
            bars: c.bars.clone(),
            volume_top: c.volume_top,
            grid: c.grid.iter().map(|t| t.at).collect(),
            levels: c.levels.iter().map(|t| t.at).collect(),
            lines: c.lines.clone(),
            signals: c.signals.clone(),
        }
    }
}

/// What the live canvas draws.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Live {
    frame: Frame,
    bar: Option<Bar>,
    volume_top: f64,
    last: f64,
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
            bar: c.live,
            volume_top: c.volume_top,
            last: c.last.at,
        })
    });
    let pending = computed(move || chart.with(|c| c.pending));
    let tool = computed(move || chart.with(|c| c.tools.tool));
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
    view()
        .test_id("chart-plot")
        .flex_1()
        .min_h(px(120.0))
        .relative()
        .cursor(move || match tool.get() {
            Tool::Pan => Cursor::Grab,
            Tool::Trend | Tool::Level => Cursor::Crosshair,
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
                s5(ChartInput::Cancel);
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
            canvas(move || pointer_drawing(frame.get(), hover.get(), pending.get()))
                .test_id("chart-pointer")
                .absolute()
                .left(px(0.0))
                .top(px(0.0))
                .w_full()
                .h_full(),
        )
        .child(labels(chart, frame, hover))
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
    d = d
        .save()
        .begin_path()
        .rect(bounds(point(px(0.0), px(0.0)), size(px(f.w), px(f.h))))
        .clip();
    for bar in &s.bars {
        d = candle(d, &f, bar, s.volume_top);
    }
    for mark in &s.signals {
        d = call_mark(d, &f, mark);
    }
    let ink = chart_ink(CHART_TOKENS.ink, t.foreground);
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
    d.restore()
}

/// One candle and its volume, the volume against `top` and never past a
/// sixth and a bit of the plot.
#[allow(clippy::cast_possible_truncation)]
fn candle(d: Painter, f: &Frame, bar: &Bar, top: f64) -> Painter {
    let ink = candle_ink(bar);
    let x = f.x(bar.at);
    let body_w = (f.bar_w * 0.7).max(1.0);
    let vol_h = f.h * 0.15;
    let vh = if top > 0.0 {
        (vol_h * (bar.volume / top) as f32).min(vol_h)
    } else {
        0.0
    };
    let top_y = f.y(bar.open.max(bar.close));
    let body_h = (f.y(bar.open.min(bar.close)) - top_y).max(1.0);
    d.fill_color(ink.opacity(0.25))
        .fill_rect(x - body_w / 2.0, f.h - vh, body_w, vh)
        .fill_color(ink)
        .fill_rect(
            x - 0.5,
            f.y(bar.high),
            1.0,
            (f.y(bar.low) - f.y(bar.high)).max(1.0),
        )
        .fill_rect(x - body_w / 2.0, top_y, body_w, body_h)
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

/// The newest candle and the last price's line.
fn live_drawing(l: &Live) -> Painter {
    let f = l.frame;
    let mut d = Painter::new()
        .save()
        .begin_path()
        .rect(bounds(point(px(0.0), px(0.0)), size(px(f.w), px(f.h))))
        .clip();
    if let Some(bar) = &l.bar {
        d = candle(d, &f, bar, l.volume_top.max(bar.volume));
    }
    let ink = chart_ink(CHART_TOKENS.ink, theme().foreground);
    d.fill_color(ink.opacity(0.35))
        .fill_rect(0.0, f.y(l.last), f.w, 1.0)
        .restore()
}

/// The crosshair, and a trend line being drawn to the pointer.
fn pointer_drawing(f: Frame, hover: Option<(f32, f32)>, pending: Option<(f64, f64)>) -> Painter {
    let mut d = Painter::new();
    let Some((x, y)) = hover.filter(|&at| f.contains(at)) else {
        return d;
    };
    let t = theme();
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
    let cross = chart_ink(CHART_TOKENS.cross, t.muted_foreground);
    d.fill_color(cross)
        .fill_rect(0.0, y, f.w, 1.0)
        .fill_rect(x, 0.0, 1.0, f.h)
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
    let w = measure(size, &words) + 4.0;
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
    let half = f.label_px * 0.75;
    view()
        .absolute()
        .left(px(f.w + 2.0))
        .top(px(y - half))
        .w(px((f.axis_w - 4.0).max(10.0)))
        .h(px(half * 2.0))
        .justify_center()
        .px(px(4.0))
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
                    label(t.text, f.w + 6.0, f.label_px, axis)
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
                .children(times.get().into_iter().map(|t| {
                    label(t.text, f.x(t.at) - f.label_px * 2.5, f.label_px, axis).top(px(f.h + 3.0))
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
            let f = frame.get();
            let t = theme();
            let l = last.get();
            tag(
                l.text,
                &f,
                f.y(l.at),
                token(CHART_TOKENS.chip, t.muted),
                token(CHART_TOKENS.ink, t.foreground),
            )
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
                token(CHART_TOKENS.cross, t.muted_foreground),
                token(CHART_TOKENS.paper, t.background),
            );
            let time = read.time.map(|words| {
                let w = measure(f.label_px, &words) + 8.0;
                let left = (x - w / 2.0).clamp(0.0, (f.w - w).max(0.0));
                view()
                    .absolute()
                    .left(px(left))
                    .top(px(f.h + 1.0))
                    .px(px(4.0))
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
        // A chart sent before the switch existed still reads.
        let old: Tools = serde_json::from_value(json!({
            "tool": "pan", "pan": "Pan", "trend": "Trend line", "level": "Horizontal line",
            "clear": "Clear drawings", "latest": "Latest"
        }))
        .unwrap();
        assert!(old.signals.is_none());
    }
}
