//! Candlestick chart painted on a canvas, with pan, zoom, a crosshair and
//! two drawing tools. Drawings are kept in price and candle coordinates, so
//! they stay on their bars when the chart pans, zooms or the layout reloads.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    dock::{BasePanel, Panel, PanelEvent, PanelInfo, PanelState},
    h_flex, v_flex,
};
use gpui_kit::*;
use serde_json::{Value, json};

use crate::{market::Market, stats::FrameStats};

const AXIS_W: f32 = 70.0;
const TIME_H: f32 = 20.0;
const MIN_BAR: f32 = 1.5;
const MAX_BAR: f32 = 40.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Pan,
    Trend,
    HLine,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drawing {
    Trend { a: (f64, f64), b: (f64, f64) },
    HLine { price: f64 },
}

impl Drawing {
    fn to_json(self) -> Value {
        match self {
            Drawing::Trend { a, b } => json!({ "kind": "trend", "a": [a.0, a.1], "b": [b.0, b.1] }),
            Drawing::HLine { price } => json!({ "kind": "hline", "price": price }),
        }
    }

    fn from_json(v: &Value) -> Option<Self> {
        let pair = |v: &Value| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?));
        match v.get("kind")?.as_str()? {
            "trend" => Some(Drawing::Trend {
                a: pair(v.get("a")?)?,
                b: pair(v.get("b")?)?,
            }),
            "hline" => Some(Drawing::HLine {
                price: v.get("price")?.as_f64()?,
            }),
            _ => None,
        }
    }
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

/// Notified whenever the chart's saved state changes, so the workspace can
/// write the layout file.
pub struct SaveRequest;

fn request_save(save: &Entity<SaveRequest>, cx: &mut App) {
    save.update(cx, |_, cx| cx.notify());
}

pub struct ChartPanel {
    market: Entity<Market>,
    save: Entity<SaveRequest>,
    stats: Entity<FrameStats>,
    focus: FocusHandle,
    /// When true the chart asks for a new frame every frame, so the frame
    /// timing measures the toolkit rather than the tick rate.
    continuous: bool,
    bar_w: f32,
    /// Candles between the newest one and the right edge. Zero follows live.
    right_offset: f32,
    tool: Tool,
    drawings: Vec<Drawing>,
    pending: Option<(f64, f64)>,
    hover: Option<Point<Pixels>>,
    drag: Option<(Pixels, f32)>,
    view: Rc<Cell<Option<View>>>,
    _sub: Subscription,
}

impl ChartPanel {
    pub fn new(
        market: Entity<Market>,
        save: Entity<SaveRequest>,
        stats: Entity<FrameStats>,
        continuous: bool,
        saved: Option<&Value>,
        cx: &mut Context<Self>,
    ) -> Self {
        let _sub = cx.observe(&market, |_, _, cx| cx.notify());
        let bar_w = saved
            .and_then(|v| v.get("bar_w")?.as_f64())
            .map_or(8.0, |w| (w as f32).clamp(MIN_BAR, MAX_BAR));
        let drawings = saved
            .and_then(|v| v.get("drawings")?.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(Drawing::from_json)
            .collect();
        Self {
            market,
            save,
            stats,
            focus: cx.focus_handle(),
            continuous,
            bar_w,
            right_offset: 0.0,
            tool: Tool::Pan,
            drawings,
            pending: None,
            hover: None,
            drag: None,
            view: Rc::default(),
            _sub,
        }
    }

    fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.tool = tool;
        self.pending = None;
        cx.notify();
    }

    fn on_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(view) = self.view.get() else { return };
        if !view.plot.contains(&ev.position) {
            return;
        }
        let at = (view.index(ev.position.x), view.price(ev.position.y));
        match self.tool {
            Tool::Pan => self.drag = Some((ev.position.x, self.right_offset)),
            Tool::HLine => {
                self.drawings.push(Drawing::HLine { price: at.1 });
                request_save(&self.save, cx);
            }
            Tool::Trend => match self.pending.take() {
                None => self.pending = Some(at),
                Some(a) => {
                    self.drawings.push(Drawing::Trend { a, b: at });
                    request_save(&self.save, cx);
                }
            },
        }
        cx.notify();
    }

    fn on_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.hover = Some(ev.position);
        if let (Some((x0, off0)), Some(MouseButton::Left)) = (self.drag, ev.pressed_button) {
            let moved = f32::from(ev.position.x - x0) / self.bar_w;
            self.right_offset = self.clamp_offset(off0 + moved, cx);
        }
        cx.notify();
    }

    fn on_scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        let delta = ev.delta.pixel_delta(window.line_height());
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
        if dy.abs() >= dx.abs() {
            self.bar_w = (self.bar_w * (dy * 0.002).exp()).clamp(MIN_BAR, MAX_BAR);
            request_save(&self.save, cx);
        } else {
            self.right_offset = self.clamp_offset(self.right_offset + dx / self.bar_w, cx);
        }
        cx.notify();
    }

    fn clamp_offset(&self, offset: f32, cx: &App) -> f32 {
        let total = self.market.read(cx).feed.candles.len() as f32;
        let visible = self
            .view
            .get()
            .map_or(100.0, |v| f32::from(v.plot.size.width) / self.bar_w);
        offset.clamp(-visible * 0.3, (total - visible * 0.2).max(0.0))
    }
}

impl EventEmitter<PanelEvent> for ChartPanel {}
impl Focusable for ChartPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
impl BasePanel for ChartPanel {
    fn panel_name(&self) -> &'static str {
        "Chart"
    }
    fn dump(&self, _: &App) -> PanelState {
        let mut state = PanelState::new(self.panel_name());
        state.info = PanelInfo::panel(json!({
            "bar_w": self.bar_w,
            "drawings": self.drawings.iter().map(|d| d.to_json()).collect::<Vec<_>>(),
        }));
        state
    }
}
impl Panel for ChartPanel {
    fn title(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        "NIFTY FUT · synthetic"
    }
    fn tab_name(&self, _: &App) -> Option<SharedString> {
        Some("Chart".into())
    }
}

/// Everything the paint closure needs, copied out of the models.
struct Scene {
    candles: Vec<(f64, f64, f64, f64, u64)>,
    first_index: u64,
    ltp: f64,
    bar_w: f32,
    right_offset: f32,
    drawings: Vec<Drawing>,
    pending: Option<(f64, f64)>,
    hover: Option<Point<Pixels>>,
    colors: Colors,
}

#[derive(Clone, Copy)]
struct Colors {
    up: Hsla,
    down: Hsla,
    grid: Hsla,
    text: Hsla,
    muted: Hsla,
    draw: Hsla,
    background: Hsla,
}

impl Render for ChartPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.continuous {
            window.request_animation_frame();
        }
        let theme = cx.theme();
        let colors = Colors {
            up: theme.chart_bullish,
            down: theme.chart_bearish,
            grid: theme.chart_grid,
            text: theme.foreground,
            muted: theme.muted_foreground,
            draw: theme.primary,
            background: theme.background,
        };
        let feed = &self.market.read(cx).feed;
        // Copy only what can be on screen: at most a few thousand candles.
        let scene = Scene {
            candles: feed
                .candles
                .iter()
                .map(|c| (c.open, c.high, c.low, c.close, c.volume))
                .collect(),
            first_index: feed.first_index,
            ltp: feed.ltp,
            bar_w: self.bar_w,
            right_offset: self.right_offset,
            drawings: self.drawings.clone(),
            pending: self.pending,
            hover: self.hover,
            colors,
        };
        let stats = self.stats.clone();
        let view_cell = self.view.clone();
        let fps = self.stats.read(cx).fps;
        let tool = self.tool;

        let tool_button =
            |id: &'static str, label: &'static str, t: Tool, cx: &mut Context<Self>| {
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
                    .child(tool_button("pan", "Pan", Tool::Pan, cx))
                    .child(tool_button("trend", "Trend line", Tool::Trend, cx))
                    .child(tool_button("hline", "Horizontal line", Tool::HLine, cx))
                    .child(
                        Button::new("clear")
                            .label("Clear drawings")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.drawings.clear();
                                this.pending = None;
                                request_save(&this.save, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("live")
                            .label("Go live")
                            .xsmall()
                            .ghost()
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.right_offset = 0.0;
                                cx.notify();
                            })),
                    )
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(colors.muted)
                            .child(format!("{fps:.0} fps")),
                    ),
            )
            .child(
                div()
                    .id("chart-canvas")
                    .flex_1()
                    .w_full()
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
                                let finished = Instant::now();
                                stats.update(cx, |s, _| s.record(started, finished));
                            },
                        )
                        .size_full(),
                    ),
            )
    }
}

fn paint(s: &Scene, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> View {
    let c = s.colors;
    window.paint_quad(fill(bounds, c.background));
    let plot = Bounds::new(
        bounds.origin,
        size(
            (bounds.size.width - px(AXIS_W)).max(px(10.)),
            (bounds.size.height - px(TIME_H)).max(px(10.)),
        ),
    );
    let end = s.first_index as f64 + s.candles.len() as f64;
    let visible = (f32::from(plot.size.width) / s.bar_w) as f64;
    let right = end - f64::from(s.right_offset);
    let first = right - visible;

    let lo_i = (first.floor() - s.first_index as f64).max(0.0) as usize;
    let hi_i = ((right.ceil() - s.first_index as f64).max(0.0) as usize).min(s.candles.len());
    let shown = if lo_i < hi_i {
        &s.candles[lo_i..hi_i]
    } else {
        &[][..]
    };
    let (mut lo, mut hi) = shown
        .iter()
        .fold((f64::MAX, f64::MIN), |(l, h), c| (l.min(c.2), h.max(c.1)));
    if lo > hi {
        (lo, hi) = (s.ltp - 50.0, s.ltp + 50.0);
    }
    let pad = ((hi - lo) * 0.08).max(1.0);
    let view = View {
        plot,
        first,
        bar_w: s.bar_w,
        lo: lo - pad,
        hi: hi + pad,
    };

    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        // Price grid and axis labels.
        let step = nice_step((view.hi - view.lo) / 6.0);
        let mut level = (view.lo / step).ceil() * step;
        while level < view.hi {
            let y = view.y(level);
            hline(window, plot.left(), plot.right(), y, c.grid);
            text(
                window,
                cx,
                &format!("{level:.2}"),
                point(plot.right() + px(6.), y - px(7.)),
                c.muted,
            );
            level += step;
        }

        // Time labels every few candles, at least 90 px apart.
        let every = ((90.0 / s.bar_w).ceil() as u64).max(1);
        let mut idx = (first.max(0.0) as u64).div_ceil(every) * every;
        while (idx as f64) < right {
            let x = view.x(idx as f64);
            let minute = (idx % 375) as u32;
            let label = format!(
                "D{} {:02}:{:02}",
                idx / 375 + 1,
                9 + (15 + minute) / 60,
                (15 + minute) % 60
            );
            text(
                window,
                cx,
                &label,
                point(x - px(28.), plot.bottom() + px(3.)),
                c.muted,
            );
            idx += every;
        }

        // Volume, then candles, clipped to the plot.
        window.with_content_mask(Some(ContentMask { bounds: plot }), |window| {
            let vmax = shown.iter().map(|c| c.4).max().unwrap_or(1).max(1) as f32;
            let vol_h = f32::from(plot.size.height) * 0.15;
            let body_w = (s.bar_w * 0.7).max(1.0);
            for (k, &(o, h, l, cl, v)) in shown.iter().enumerate() {
                let index = (s.first_index + (lo_i + k) as u64) as f64;
                let x = view.x(index);
                let color = if cl >= o { c.up } else { c.down };
                let vh = vol_h * v as f32 / vmax;
                window.paint_quad(fill(
                    Bounds::new(
                        point(x - px(body_w / 2.), plot.bottom() - px(vh)),
                        size(px(body_w), px(vh)),
                    ),
                    color.opacity(0.25),
                ));
                window.paint_quad(fill(
                    Bounds::new(
                        point(x - px(0.5), view.y(h)),
                        size(px(1.), view.y(l) - view.y(h)),
                    ),
                    color,
                ));
                let top = view.y(o.max(cl));
                let height = (view.y(o.min(cl)) - top).max(px(1.));
                window.paint_quad(fill(
                    Bounds::new(point(x - px(body_w / 2.), top), size(px(body_w), height)),
                    color,
                ));
            }

            // Drawings, then the one being placed.
            for d in &s.drawings {
                match *d {
                    Drawing::HLine { price } => {
                        hline(window, plot.left(), plot.right(), view.y(price), c.draw)
                    }
                    Drawing::Trend { a, b } => segment(window, &view, a, b, c.draw),
                }
            }
            if let (Some(a), Some(m)) = (s.pending, s.hover) {
                segment(
                    window,
                    &view,
                    a,
                    (view.index(m.x), view.price(m.y)),
                    c.draw.opacity(0.6),
                );
            }

            // Last price line.
            hline(
                window,
                plot.left(),
                plot.right(),
                view.y(s.ltp),
                c.text.opacity(0.35),
            );

            // Crosshair.
            if let Some(m) = s.hover.filter(|m| plot.contains(m)) {
                hline(window, plot.left(), plot.right(), m.y, c.muted);
                vline(window, m.x, plot.top(), plot.bottom(), c.muted);
            }
        });

        // Axis tags drawn over the grid labels.
        for d in &s.drawings {
            if let Drawing::HLine { price } = *d {
                tag(
                    window,
                    cx,
                    &format!("{price:.2}"),
                    plot.right(),
                    view.y(price),
                    c.draw,
                    c.background,
                );
            }
        }
        tag(
            window,
            cx,
            &format!("{:.2}", s.ltp),
            plot.right(),
            view.y(s.ltp),
            c.text,
            c.background,
        );
        if let Some(m) = s.hover.filter(|m| plot.contains(m)) {
            tag(
                window,
                cx,
                &format!("{:.2}", view.price(m.y)),
                plot.right(),
                m.y,
                c.muted,
                c.background,
            );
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

fn hline(window: &mut Window, x0: Pixels, x1: Pixels, y: Pixels, color: Hsla) {
    window.paint_quad(fill(
        Bounds::new(point(x0, y), size(x1 - x0, px(1.))),
        color,
    ));
}

fn vline(window: &mut Window, x: Pixels, y0: Pixels, y1: Pixels, color: Hsla) {
    window.paint_quad(fill(
        Bounds::new(point(x, y0), size(px(1.), y1 - y0)),
        color,
    ));
}

fn segment(window: &mut Window, view: &View, a: (f64, f64), b: (f64, f64), color: Hsla) {
    let mut path = PathBuilder::stroke(px(1.5));
    path.move_to(point(view.x(a.0), view.y(a.1)));
    path.line_to(point(view.x(b.0), view.y(b.1)));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn text(window: &mut Window, cx: &mut App, s: &str, origin: Point<Pixels>, color: Hsla) {
    let s: SharedString = s.to_owned().into();
    let run = TextRun {
        len: s.len(),
        font: window.text_style().font(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(s, px(11.), &[run], None);
    let _ = line.paint(origin, px(14.), TextAlign::Left, None, window, cx);
}

fn tag(window: &mut Window, cx: &mut App, s: &str, x: Pixels, y: Pixels, bg: Hsla, fg: Hsla) {
    window.paint_quad(fill(
        Bounds::new(
            point(x + px(2.), y - px(8.)),
            size(px(AXIS_W - 4.), px(16.)),
        ),
        bg,
    ));
    text(window, cx, s, point(x + px(6.), y - px(7.)), fg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn drawings_survive_a_json_round_trip() {
        for d in [
            Drawing::HLine { price: 24_010.5 },
            Drawing::Trend {
                a: (10.0, 1.0),
                b: (20.5, 2.0),
            },
        ] {
            assert_eq!(Drawing::from_json(&d.to_json()), Some(d));
        }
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
