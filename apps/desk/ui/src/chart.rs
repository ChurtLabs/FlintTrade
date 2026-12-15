//! The candlestick chart: candles and volume painted on a canvas, a
//! crosshair, pan (drag or sideways scroll), zoom (scroll), and trend-line
//! and horizontal-line drawings.
//!
//! The chart holds no feed. Its owner hands it candles with
//! [`Chart::set_series`] and listens for [`ChartEvent::Changed`] to save
//! [`Chart::saved_state`]. Drawings are kept in the core's saved-drawing
//! format, anchored to candle times and prices, so they stay on their bars
//! when the chart pans, zooms or the layout reloads.

use std::{cell::Cell, rc::Rc, time::Instant};

use flinttrade_core::Decimal;
use flinttrade_core::chart::drawing::{
    Drawing, DrawingSet, Figure, Point as Anchor, Segment, normalise,
};
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::theme::ChartPalette;
use flinttrade_view::{en_in, words::desk as words};
use gpui_kit::component::{
    Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::*;
use serde_json::{Value, json};

use crate::{colour::hsla, widgets::numbers_family};

/// The price axis's width at the standard text size.
const AXIS_W: f32 = 70.0;
/// The time axis's height at the standard text size.
const TIME_H: f32 = 20.0;
/// Axis label size at the standard text size.
const LABEL_PX: f32 = 11.0;
const MIN_BAR: f32 = 1.5;
const MAX_BAR: f32 = 40.0;
/// Decimals on the price axis and the price tags.
const PRICE_PLACES: u32 = 2;

/// One candle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Candle {
    /// When the candle opened.
    pub time: IstDateTime,
    /// Open price.
    pub open: f64,
    /// High price.
    pub high: f64,
    /// Low price.
    pub low: f64,
    /// Close price.
    pub close: f64,
    /// Volume in units.
    pub volume: u64,
}

impl Candle {
    fn seconds(&self) -> i64 {
        self.time.unix_millis().div_euclid(1000)
    }
}

/// What the chart draws from: the candles in time order and the last price.
#[derive(Clone, Debug, Default)]
pub struct Series {
    /// The candles, oldest first, evenly spaced within a session.
    pub candles: Rc<Vec<Candle>>,
    /// The index of `candles[0]` counted from the first candle the source
    /// ever made, so the view stays put when old candles are dropped.
    pub first_index: u64,
    /// The last traded price.
    pub last: f64,
    /// Seconds in one candle.
    pub bar_seconds: i64,
}

impl Series {
    fn end(&self) -> f64 {
        self.first_index as f64 + self.candles.len() as f64
    }

    /// The anchor time for a (possibly fractional) candle index: the open of
    /// the nearest candle, or whole candles past either end.
    fn time_at(&self, index: f64) -> Option<i64> {
        let (first, last) = (self.candles.first()?, self.candles.last()?);
        let k = index.round() - self.first_index as f64;
        let last_k = (self.candles.len() - 1) as f64;
        let step = self.bar_seconds.max(1);
        Some(if k < 0.0 {
            first.seconds() + k as i64 * step
        } else if k > last_k {
            last.seconds() + (k - last_k) as i64 * step
        } else {
            self.candles[k as usize].seconds()
        })
    }

    /// The candle index for an anchor time, fractional between candles and
    /// counted in whole candles past either end.
    fn index_of(&self, seconds: i64) -> Option<f64> {
        let (first, last) = (self.candles.first()?, self.candles.last()?);
        let base = self.first_index as f64;
        let step = self.bar_seconds.max(1) as f64;
        if seconds <= first.seconds() {
            return Some(base - (first.seconds() - seconds) as f64 / step);
        }
        if seconds >= last.seconds() {
            let last_k = (self.candles.len() - 1) as f64;
            return Some(base + last_k + (seconds - last.seconds()) as f64 / step);
        }
        let after = self.candles.partition_point(|c| c.seconds() < seconds);
        let (a, b) = (&self.candles[after - 1], &self.candles[after]);
        let span = (b.seconds() - a.seconds()).max(1) as f64;
        let within = ((seconds - a.seconds()) as f64 / span).min(1.0);
        Some(base + (after - 1) as f64 + within)
    }
}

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

/// What the chart tells its owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartEvent {
    /// The zoom or the drawings changed: save [`Chart::saved_state`].
    Changed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Pan,
    Trend,
    HLine,
}

/// How the last paint mapped candles and prices to the window, kept for the
/// mouse handlers. All bounds are in window coordinates.
#[derive(Clone, Copy, Debug)]
struct View {
    plot: Bounds<Pixels>,
    first: f64,
    bar_w: f32,
    lo: f64,
    hi: f64,
}

impl View {
    fn x(&self, index: f64) -> Pixels {
        self.plot.left() + px(((index - self.first) as f32 + 0.5) * self.bar_w)
    }
    fn y(&self, price: f64) -> Pixels {
        let h = f32::from(self.plot.size.height);
        self.plot.top() + px(h * ((self.hi - price) / (self.hi - self.lo)) as f32)
    }
    fn index(&self, x: Pixels) -> f64 {
        self.first + f64::from(f32::from(x - self.plot.left()) / self.bar_w) - 0.5
    }
    fn price(&self, y: Pixels) -> f64 {
        let h = f64::from(f32::from(self.plot.size.height)).max(1.0);
        self.hi - f64::from(f32::from(y - self.plot.top())) / h * (self.hi - self.lo)
    }
}

/// A float price as a decimal at two places, for drawings and labels.
#[must_use]
pub fn decimal(value: f64) -> Decimal {
    Decimal::try_from(value)
        .unwrap_or_default()
        .round_dp(PRICE_PLACES)
}

fn float(value: Decimal) -> f64 {
    f64::try_from(value).unwrap_or_default()
}

fn price_label(value: f64) -> String {
    en_in::number(decimal(value), PRICE_PLACES)
}

/// Called after each paint with when it started and finished.
pub type PaintHook = Rc<dyn Fn(Instant, Instant, &mut App)>;

/// The chart widget.
pub struct Chart {
    series: Series,
    colours: ChartColours,
    text_scale: f32,
    /// A short note beside the tools, such as the frame rate.
    overlay: Option<SharedString>,
    /// When true the chart asks for a new frame every frame.
    continuous: bool,
    on_paint: Option<PaintHook>,
    bar_w: f32,
    /// Candles between the newest one and the right edge. Zero follows the latest.
    right_offset: f32,
    tool: Tool,
    drawings: Vec<Drawing>,
    next_id: u64,
    pending: Option<(f64, f64)>,
    hover: Option<Point<Pixels>>,
    drag: Option<(Pixels, f32)>,
    view: Rc<Cell<Option<View>>>,
}

impl EventEmitter<ChartEvent> for Chart {}

impl Chart {
    /// A chart in `colours`, restored from `saved` (as [`Self::saved_state`] wrote it).
    #[must_use]
    pub fn new(colours: ChartColours, saved: Option<&Value>) -> Self {
        let bar_w = saved
            .and_then(|v| v.get("bar_w")?.as_f64())
            .map_or(8.0, |w| (w as f32).clamp(MIN_BAR, MAX_BAR));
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
            series: Series::default(),
            colours,
            text_scale: 1.0,
            overlay: None,
            continuous: false,
            on_paint: None,
            bar_w,
            right_offset: 0.0,
            tool: Tool::Pan,
            drawings,
            next_id,
            pending: None,
            hover: None,
            drag: None,
            view: Rc::default(),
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

    /// Replaces the candles.
    pub fn set_series(&mut self, series: Series, cx: &mut Context<'_, Self>) {
        self.series = series;
        cx.notify();
    }

    /// Replaces the colours, after a theme change.
    pub fn set_colours(&mut self, colours: ChartColours, cx: &mut Context<'_, Self>) {
        self.colours = colours;
        cx.notify();
    }

    /// Scales the axis labels, 1 at the standard text size.
    pub fn set_text_scale(&mut self, scale: f32, cx: &mut Context<'_, Self>) {
        self.text_scale = scale.clamp(0.5, 2.0);
        cx.notify();
    }

    /// Shows a short note beside the tools.
    pub fn set_overlay(&mut self, overlay: Option<SharedString>, cx: &mut Context<'_, Self>) {
        self.overlay = overlay;
        cx.notify();
    }

    /// Redraws every frame, so frame timing measures the toolkit.
    pub fn set_continuous(&mut self, continuous: bool) {
        self.continuous = continuous;
    }

    /// Calls `hook` after each paint.
    pub fn on_paint(&mut self, hook: PaintHook) {
        self.on_paint = Some(hook);
    }

    fn set_tool(&mut self, tool: Tool, cx: &mut Context<'_, Self>) {
        self.tool = tool;
        self.pending = None;
        cx.notify();
    }

    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        cx.emit(ChartEvent::Changed);
        cx.notify();
    }

    fn anchor(&self, at: (f64, f64)) -> Option<Anchor> {
        Some(Anchor {
            time: self.series.time_at(at.0)?,
            price: decimal(at.1),
        })
    }

    fn add(&mut self, figure: Figure, cx: &mut Context<'_, Self>) {
        self.drawings.push(Drawing {
            id: format!("d{}", self.next_id),
            figure,
            hidden: None,
            locked: None,
            style: None,
        });
        self.next_id += 1;
        self.changed(cx);
    }

    fn on_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<'_, Self>) {
        let Some(view) = self.view.get() else { return };
        if !view.plot.contains(&ev.position) {
            return;
        }
        let at = (view.index(ev.position.x), view.price(ev.position.y));
        match self.tool {
            Tool::Pan => self.drag = Some((ev.position.x, self.right_offset)),
            Tool::HLine => self.add(Figure::HLine(decimal(at.1)), cx),
            Tool::Trend => match self.pending.take() {
                None => self.pending = Some(at),
                Some(a) => {
                    if let (Some(p1), Some(p2)) = (self.anchor(a), self.anchor(at)) {
                        self.add(Figure::Trendline(Segment { p1, p2 }), cx);
                    }
                }
            },
        }
        cx.notify();
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<'_, Self>) {
        self.hover = Some(ev.position);
        if let (Some((x0, off0)), Some(MouseButton::Left)) = (self.drag, ev.pressed_button) {
            let moved = f32::from(ev.position.x - x0) / self.bar_w;
            self.right_offset = self.clamp_offset(off0 + moved);
        }
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let delta = ev.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        if dy.abs() >= dx.abs() {
            self.bar_w = (self.bar_w * (dy * 0.002).exp()).clamp(MIN_BAR, MAX_BAR);
            self.changed(cx);
        } else {
            self.right_offset = self.clamp_offset(self.right_offset + dx / self.bar_w);
            cx.notify();
        }
    }

    fn clamp_offset(&self, offset: f32) -> f32 {
        let total = self.series.candles.len() as f32;
        let visible = self
            .view
            .get()
            .map_or(100.0, |v| f32::from(v.plot.size.width) / self.bar_w);
        offset.clamp(-visible * 0.3, (total - visible * 0.2).max(0.0))
    }
}

/// A drawing in chart coordinates, ready to paint.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    HLine(f64),
    Segment((f64, f64), (f64, f64)),
}

/// Everything the paint closure needs, copied out of the chart.
struct Scene {
    series: Series,
    bar_w: f32,
    right_offset: f32,
    shapes: Vec<Shape>,
    pending: Option<(f64, f64)>,
    hover: Option<Point<Pixels>>,
    colours: ChartColours,
    scale: f32,
}

fn shapes(series: &Series, drawings: &[Drawing]) -> Vec<Shape> {
    let point = |p: &Anchor| Some((series.index_of(p.time)?, float(p.price)));
    drawings
        .iter()
        .filter(|d| d.hidden != Some(true))
        .filter_map(|d| match &d.figure {
            Figure::HLine(price) => Some(Shape::HLine(float(*price))),
            Figure::Trendline(s) => Some(Shape::Segment(point(&s.p1)?, point(&s.p2)?)),
            _ => None,
        })
        .collect()
}

impl Render for Chart {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.continuous {
            window.request_animation_frame();
        }
        let scene = Scene {
            series: self.series.clone(),
            bar_w: self.bar_w,
            right_offset: self.right_offset,
            shapes: shapes(&self.series, &self.drawings),
            pending: self.pending,
            hover: self.hover,
            colours: self.colours,
            scale: self.text_scale,
        };
        let view_cell = self.view.clone();
        let hook = self.on_paint.clone();
        let tool = self.tool;
        let dim = self.colours.dim;
        // The axes, tags and the overlay are figures: draw them in the
        // numbers family. The tool buttons keep the interface family.
        let numbers = numbers_family(cx);

        let tool_button =
            |id: &'static str, label: &'static str, t: Tool, cx: &mut Context<'_, Self>| {
                Button::new(id)
                    .label(label)
                    .xsmall()
                    .ghost()
                    .selected(tool == t)
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.set_tool(t, cx)))
            };

        v_flex()
            .size_full()
            .child(
                h_flex()
                    .gap_1()
                    .p_1()
                    .child(tool_button("chart-pan", words::TOOL_PAN, Tool::Pan, cx))
                    .child(tool_button(
                        "chart-trend",
                        words::TOOL_TREND_LINE,
                        Tool::Trend,
                        cx,
                    ))
                    .child(tool_button(
                        "chart-hline",
                        words::TOOL_HORIZONTAL_LINE,
                        Tool::HLine,
                        cx,
                    ))
                    .child(
                        Button::new("chart-clear")
                            .label(words::CLEAR_DRAWINGS)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.drawings.clear();
                                this.pending = None;
                                this.changed(cx);
                            })),
                    )
                    .child(
                        Button::new("chart-latest")
                            .label(words::LATEST)
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.right_offset = 0.0;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .children(self.overlay.clone().map(|text| {
                        div()
                            .text_xs()
                            .text_color(dim)
                            .font_family(numbers.clone())
                            .child(text)
                    })),
            )
            .child(
                div()
                    .id("chart-canvas")
                    .flex_1()
                    .w_full()
                    .font_family(numbers)
                    .cursor(if tool == Tool::Pan {
                        CursorStyle::OpenHand
                    } else {
                        CursorStyle::Crosshair
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, _, cx| this.on_down(ev, cx)),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _: &MouseDownEvent, _, cx| {
                            this.pending = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_move(
                        cx.listener(|this, ev: &MouseMoveEvent, _, cx| this.on_move(ev, cx)),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, _| this.drag = None),
                    )
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if !hovered {
                            this.hover = None;
                            cx.notify();
                        }
                    }))
                    .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                        this.on_scroll(ev, window, cx)
                    }))
                    .child(
                        canvas(
                            |bounds, _, _| bounds,
                            move |_, bounds, window, cx| {
                                let started = Instant::now();
                                let view = paint(&scene, bounds, window, cx);
                                view_cell.set(Some(view));
                                if let Some(hook) = &hook {
                                    hook(started, Instant::now(), cx);
                                }
                            },
                        )
                        .size_full(),
                    ),
            )
    }
}

fn paint(s: &Scene, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> View {
    let c = s.colours;
    let (axis_w, time_h) = (AXIS_W * s.scale, TIME_H * s.scale);
    window.paint_quad(fill(bounds, c.paper));
    let plot = Bounds::new(
        bounds.origin,
        size(
            (bounds.size.width - px(axis_w)).max(px(10.)),
            (bounds.size.height - px(time_h)).max(px(10.)),
        ),
    );
    window.paint_quad(fill(
        plot,
        linear_gradient(
            180.0,
            linear_color_stop(c.plot_top, 0.0),
            linear_color_stop(c.plot_bottom, 1.0),
        ),
    ));
    let candles = s.series.candles.as_slice();
    let first_index = s.series.first_index;
    let visible = (f32::from(plot.size.width) / s.bar_w) as f64;
    let right = s.series.end() - f64::from(s.right_offset);
    let first = right - visible;

    let lo_i = (first.floor() - first_index as f64).max(0.0) as usize;
    let hi_i = ((right.ceil() - first_index as f64).max(0.0) as usize).min(candles.len());
    let shown = if lo_i < hi_i {
        &candles[lo_i..hi_i]
    } else {
        &[][..]
    };
    let (mut lo, mut hi) = shown.iter().fold((f64::MAX, f64::MIN), |(l, h), c| {
        (l.min(c.low), h.max(c.high))
    });
    if lo > hi {
        (lo, hi) = (s.series.last - 50.0, s.series.last + 50.0);
    }
    let pad = ((hi - lo) * 0.08).max(1.0);
    let view = View {
        plot,
        first,
        bar_w: s.bar_w,
        lo: lo - pad,
        hi: hi + pad,
    };
    let label_px = LABEL_PX * s.scale;

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // Price grid and axis labels.
        let step = nice_step((view.hi - view.lo) / 6.0);
        let mut level = (view.lo / step).ceil() * step;
        let last_y = view.y(s.series.last);
        while level < view.hi {
            let y = view.y(level);
            hline(window, plot.left(), plot.right(), y, c.grid);
            // The last-price tag covers grid labels right next to it.
            if (y - last_y).abs() < px(label_px * 1.4) {
                level += step;
                continue;
            }
            text(
                window,
                cx,
                &price_label(level),
                point(plot.right() + px(6.), y - px(label_px * 0.6)),
                c.axis,
                label_px,
            );
            level += step;
        }

        // Time labels every few candles, at least 90 px apart. A label
        // shows the date where the day changes and the time otherwise.
        let every = ((90.0 * s.scale / s.bar_w).ceil() as u64).max(1);
        let mut idx = (first.max(first_index as f64) as u64).div_ceil(every) * every;
        let mut last_date = None;
        while (idx as f64) < right {
            let Some(candle) = idx
                .checked_sub(first_index)
                .and_then(|k| candles.get(k as usize))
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
            text(
                window,
                cx,
                &label,
                point(
                    view.x(idx as f64) - px(label_px * 2.5),
                    plot.bottom() + px(3.),
                ),
                c.axis,
                label_px,
            );
            idx += every;
        }

        // Volume, then candles, clipped to the plot.
        window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
            let vmax = shown.iter().map(|c| c.volume).max().unwrap_or(1).max(1) as f32;
            let vol_h = f32::from(plot.size.height) * 0.15;
            let body_w = (s.bar_w * 0.7).max(1.0);
            for (k, candle) in shown.iter().enumerate() {
                let x = view.x((first_index + (lo_i + k) as u64) as f64);
                let colour = if candle.close >= candle.open {
                    c.up
                } else {
                    c.down
                };
                let vh = vol_h * candle.volume as f32 / vmax;
                window.paint_quad(fill(
                    Bounds::new(
                        point(x - px(body_w / 2.), plot.bottom() - px(vh)),
                        size(px(body_w), px(vh)),
                    ),
                    colour.opacity(0.25),
                ));
                window.paint_quad(fill(
                    Bounds::new(
                        point(x - px(0.5), view.y(candle.high)),
                        size(px(1.), view.y(candle.low) - view.y(candle.high)),
                    ),
                    colour,
                ));
                let top = view.y(candle.open.max(candle.close));
                let height = (view.y(candle.open.min(candle.close)) - top).max(px(1.));
                window.paint_quad(fill(
                    Bounds::new(point(x - px(body_w / 2.), top), size(px(body_w), height)),
                    colour,
                ));
            }

            // Drawings, then the one being placed.
            for shape in &s.shapes {
                match *shape {
                    Shape::HLine(price) => {
                        hline(window, plot.left(), plot.right(), view.y(price), c.ink)
                    }
                    Shape::Segment(a, b) => segment(window, &view, a, b, c.ink),
                }
            }
            if let (Some(a), Some(m)) = (s.pending, s.hover) {
                segment(
                    window,
                    &view,
                    a,
                    (view.index(m.x), view.price(m.y)),
                    c.ink.opacity(0.6),
                );
            }

            // Last price line.
            hline(
                window,
                plot.left(),
                plot.right(),
                view.y(s.series.last),
                c.ink.opacity(0.35),
            );

            // Crosshair.
            if let Some(m) = s.hover.filter(|m| plot.contains(m)) {
                hline(window, plot.left(), plot.right(), m.y, c.cross);
                vline(window, m.x, plot.top(), plot.bottom(), c.cross);
            }
        });

        // Axis tags drawn over the grid labels.
        let tag_at = |window: &mut Window, cx: &mut App, price: f64, y, ground, ink| {
            tag(
                window,
                cx,
                &price_label(price),
                (plot.right(), y),
                (ground, ink),
                (axis_w, label_px),
            );
        };
        for shape in &s.shapes {
            if let Shape::HLine(price) = *shape {
                tag_at(window, cx, price, view.y(price), c.ink, c.paper);
            }
        }
        tag_at(
            window,
            cx,
            s.series.last,
            view.y(s.series.last),
            c.chip,
            c.ink,
        );
        if let Some(m) = s.hover.filter(|m| plot.contains(m)) {
            tag_at(window, cx, view.price(m.y), m.y, c.cross, c.paper);
        }
    });
    view
}

fn nice_step(raw: f64) -> f64 {
    let pow = 10f64.powf(raw.max(1e-9).log10().floor());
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

fn hline(window: &mut Window, x0: Pixels, x1: Pixels, y: Pixels, colour: Hsla) {
    window.paint_quad(fill(
        Bounds::new(point(x0, y), size(x1 - x0, px(1.))),
        colour,
    ));
}

fn vline(window: &mut Window, x: Pixels, y0: Pixels, y1: Pixels, colour: Hsla) {
    window.paint_quad(fill(
        Bounds::new(point(x, y0), size(px(1.), y1 - y0)),
        colour,
    ));
}

fn segment(window: &mut Window, view: &View, a: (f64, f64), b: (f64, f64), colour: Hsla) {
    let mut path = PathBuilder::stroke(px(1.5));
    path.move_to(point(view.x(a.0), view.y(a.1)));
    path.line_to(point(view.x(b.0), view.y(b.1)));
    if let Ok(path) = path.build() {
        window.paint_path(path, colour);
    }
}

fn text(
    window: &mut Window,
    cx: &mut App,
    s: &str,
    origin: Point<Pixels>,
    colour: Hsla,
    font_px: f32,
) {
    let s: SharedString = s.to_owned().into();
    let run = TextRun {
        len: s.len(),
        font: window.text_style().font(),
        color: colour,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(s, px(font_px), &[run], None);
    let _ = line.paint(origin, px(font_px * 1.3), TextAlign::Left, None, window, cx);
}

/// A price tag on the axis: `at` is the axis's left edge and the price's
/// height, `colours` the ground and the ink, `sizes` the axis width and
/// the label size.
fn tag(
    window: &mut Window,
    cx: &mut App,
    s: &str,
    at: (Pixels, Pixels),
    colours: (Hsla, Hsla),
    sizes: (f32, f32),
) {
    let (x, y) = at;
    let (axis_w, label_px) = sizes;
    let half = label_px * 0.75;
    window.paint_quad(fill(
        Bounds::new(
            point(x + px(2.), y - px(half)),
            size(px(axis_w - 4.), px(half * 2.)),
        ),
        colours.0,
    ));
    text(
        window,
        cx,
        s,
        point(x + px(6.), y - px(label_px * 0.65)),
        colours.1,
        label_px,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use flinttrade_view::theme::{DayResult, ThemeId, palette};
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
                candle(at(15, 9, 15)),
                candle(at(15, 9, 16)),
                candle(at(15, 9, 17)),
            ]),
            first_index: 10,
            last: 100.5,
            bar_seconds: 60,
        }
    }

    #[::core::prelude::v1::test]
    fn anchors_map_between_candles_and_times() {
        let s = series();
        for index in 10..16 {
            let time = s.time_at(index as f64).expect("time");
            assert_eq!(s.index_of(time), Some(index as f64));
        }
        // Past the newest candle, whole candles run on at the bar length.
        let ahead = s.time_at(18.0).expect("time");
        assert_eq!(ahead - s.time_at(15.0).expect("time"), 180);
        assert_eq!(s.index_of(ahead), Some(18.0));
        // Before the oldest, the same backwards.
        assert_eq!(s.index_of(s.time_at(7.0).expect("time")), Some(7.0));
        // A time in the night gap falls between the session's candles.
        let night = at(15, 3, 0).unix_millis() / 1000;
        let index = s.index_of(night).expect("index");
        assert!(index > 12.0 && index < 13.0, "{index}");
        assert_eq!(Series::default().time_at(1.0), None);
    }

    #[::core::prelude::v1::test]
    fn drawings_survive_saving_and_restoring() {
        let colours = ChartColours::from_palette(&palette(ThemeId::Matte, DayResult::None).chart);
        let mut chart = Chart::new(colours, None);
        let s = series();
        chart.series = s.clone();
        chart.drawings.push(Drawing {
            id: "d1".to_owned(),
            figure: Figure::HLine(decimal(24_010.55)),
            hidden: None,
            locked: None,
            style: None,
        });
        let p1 = chart.anchor((11.0, 100.25)).expect("anchor");
        let p2 = chart.anchor((14.0, 101.0)).expect("anchor");
        chart.drawings.push(Drawing {
            id: "d2".to_owned(),
            figure: Figure::Trendline(Segment { p1, p2 }),
            hidden: None,
            locked: None,
            style: None,
        });
        chart.bar_w = 12.0;
        let saved = chart.saved_state();
        let restored = Chart::new(colours, Some(&saved));
        assert_eq!(restored.drawings(), chart.drawings());
        assert_eq!(restored.bar_w, 12.0);
        assert_eq!(restored.next_id, 3);
        assert_eq!(
            shapes(&s, restored.drawings()),
            vec![
                Shape::HLine(24_010.55),
                Shape::Segment((11.0, 100.25), (14.0, 101.0))
            ]
        );
    }

    #[::core::prelude::v1::test]
    fn unreadable_saved_state_starts_clean() {
        let colours = ChartColours::from_palette(&palette(ThemeId::Light, DayResult::None).chart);
        let chart = Chart::new(colours, Some(&json!({ "bar_w": "wide", "drawings": 7 })));
        assert!(chart.drawings().is_empty());
        assert_eq!(chart.bar_w, 8.0);
    }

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
    fn labels_are_en_in() {
        assert_eq!(price_label(24_012.346), "24,012.35");
        assert_eq!(price_label(123_456.0), "1,23,456.00");
        assert_eq!(decimal(0.1 + 0.2), Decimal::new(30, 2));
    }

    #[::core::prelude::v1::test]
    fn view_maps_back_and_forth() {
        let view = View {
            plot: Bounds::new(point(px(10.), px(20.)), size(px(800.), px(400.))),
            first: 100.0,
            bar_w: 8.0,
            lo: 23_900.0,
            hi: 24_100.0,
        };
        assert!((view.index(view.x(137.0)) - 137.0).abs() < 1e-3);
        assert!((view.price(view.y(24_012.0)) - 24_012.0).abs() < 1e-2);
    }

    #[::core::prelude::v1::test]
    fn grid_steps_are_round() {
        assert_eq!(nice_step(33.0), 20.0);
        assert_eq!(nice_step(40.0), 50.0);
        assert_eq!(nice_step(12.0), 10.0);
        assert_eq!(nice_step(0.3), 0.2);
    }
}
