//! The candle charts as their NSH screens draw them
//! ([`flinttrade_screens::tracking::candles`]): one chart's state and
//! candles ([`LiveChart`]), what its screen shows, worked out here on the
//! core's sums ([`flinttrade_desk_core::chart_view`]) and worded in en-IN,
//! and what the pointer on it does ([`LiveChart::input`]).
//!
//! The chart widget and the Scalper's three charts are each one
//! [`LiveChart`]. The screen gets the candles in view and their frame; the
//! newest candle, which the live price still moves, apart from the closed
//! ones, so a tick within a minute changes only the newest candle and the
//! last price and the screen redraws only its live canvas.

use flinttrade_desk_core::chart_view::{self, ChartState, Shape, Tool};
use flinttrade_screens::tracking::candles::{
    Bar, CandleChart, ChartInput, Frame, Readout, Tag, Tool as ScreenTool, Tools,
};
use flinttrade_view::words::desk as words;
use serde_json::Value;

use crate::{
    feed::OptionCandles, instrument::Instrument, market::Market, panels::chart::series_for,
};
use flinttrade_desk_core::candles::{Candle, Series};

/// One chart fed from the desk's market: its zoom, pan, tool and
/// drawings, and the candles it shows.
pub struct LiveChart {
    state: ChartState,
    series: Series,
    cache: OptionCandles,
    /// Whether the market had prices for what it shows.
    priced: bool,
}

/// What a press on a chart changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// What the chart shows.
    pub shown: bool,
    /// What it saves: the zoom or the drawings.
    pub saved: bool,
}

impl LiveChart {
    /// A chart restored from `saved`, its axes at text size `scale`.
    #[must_use]
    pub fn new(saved: Option<&Value>, scale: f32) -> Self {
        let mut state = ChartState::new(saved);
        state.set_scale(scale);
        Self {
            state,
            series: Series {
                bar_seconds: 60,
                ..Series::default()
            },
            cache: OptionCandles::default(),
            priced: false,
        }
    }

    /// Shows `instrument`'s candles from `market` (the live prices, or the
    /// test market in the tests), or none while it has no prices for it
    /// ([`series_for`]).
    pub fn show(&mut self, market: &Market, instrument: Instrument) {
        let (series, priced) = series_for(market, instrument, &mut self.cache);
        self.series = series;
        self.priced = priced;
    }

    /// Whether the market had prices for what it shows.
    #[cfg(test)]
    #[must_use]
    pub const fn priced(&self) -> bool {
        self.priced
    }

    /// Follows a change of text size.
    pub fn set_scale(&mut self, scale: f32) {
        self.state.set_scale(scale);
    }

    /// The zoom and the drawings, to save.
    #[must_use]
    pub fn saved_state(&self) -> Value {
        self.state.saved_state()
    }

    /// The chart's state.
    #[cfg(test)]
    #[must_use]
    pub const fn state(&self) -> &ChartState {
        &self.state
    }

    /// What the pointer did on the chart's screen.
    pub fn input(&mut self, input: ChartInput) -> Changed {
        let (state, series) = (&mut self.state, &self.series);
        match input {
            ChartInput::Area { w, h } => Changed {
                shown: state.set_area(w, h),
                saved: false,
            },
            ChartInput::Wheel { dx, dy } => Changed {
                shown: true,
                saved: state.wheel(series, dx, dy),
            },
            ChartInput::Grab { x, y } => Changed {
                shown: true,
                saved: state.grab(series, (x, y)),
            },
            ChartInput::Drag { dx } => {
                state.drag_by(series, dx);
                Changed {
                    shown: true,
                    saved: false,
                }
            }
            ChartInput::Release => {
                state.release();
                Changed::default()
            }
            ChartInput::Hover { x, y } => {
                state.hover(Some((x, y)));
                Changed {
                    shown: true,
                    saved: false,
                }
            }
            ChartInput::Leave => {
                state.hover(None);
                Changed {
                    shown: true,
                    saved: false,
                }
            }
            ChartInput::Cancel => {
                state.cancel();
                Changed {
                    shown: true,
                    saved: false,
                }
            }
            ChartInput::Tool { tool } => {
                state.set_tool(match tool {
                    ScreenTool::Pan => Tool::Pan,
                    ScreenTool::Trend => Tool::Trend,
                    ScreenTool::Level => Tool::HLine,
                });
                Changed {
                    shown: true,
                    saved: false,
                }
            }
            ChartInput::Clear => Changed {
                shown: true,
                saved: state.clear(),
            },
            ChartInput::Latest => {
                state.latest();
                Changed {
                    shown: true,
                    saved: false,
                }
            }
        }
    }

    /// What the chart's screen shows, as chart `id` of its widget, with
    /// `overlay` beside its tools; none while the market has no prices
    /// for it.
    #[must_use]
    pub fn screen(&self, id: usize, overlay: Option<String>) -> Option<CandleChart> {
        self.priced
            .then(|| screen(&self.state, &self.series, id, overlay))
    }
}

/// A candle as the screen draws it, at `index`.
fn bar(index: f64, c: &Candle) -> Bar {
    #[allow(clippy::cast_precision_loss)]
    let volume = c.volume as f64;
    Bar {
        at: index,
        open: c.open,
        high: c.high,
        low: c.low,
        close: c.close,
        volume,
    }
}

/// What a chart's screen shows of `series`: the candles in view and their
/// frame, the newest apart while it is in view, the grid, the time labels,
/// the drawings, the last price and the crosshair's readout, every label
/// worded.
#[must_use]
pub fn screen(
    state: &ChartState,
    series: &Series,
    id: usize,
    overlay: Option<String>,
) -> CandleChart {
    let frame = state.frame(series);
    let view = frame.view;
    let mut bars: Vec<Bar> = frame.shown(series).map(|(i, c)| bar(i, c)).collect();
    let live = if frame.newest_shown(series) {
        bars.pop()
    } else {
        None
    };
    let volume_top = bars.iter().map(|b| b.volume).fold(0.0, f64::max);
    let mut levels = Vec::new();
    let mut lines = Vec::new();
    for shape in chart_view::shapes(series, state.drawings()) {
        match shape {
            Shape::HLine(at, text) => levels.push(Tag { at, text }),
            Shape::Segment(a, b) => lines.push([a, b]),
        }
    }
    let tag = |(at, text): (f64, String)| Tag { at, text };
    CandleChart {
        chart: id,
        tools: Tools {
            tool: match state.tool() {
                Tool::Pan => ScreenTool::Pan,
                Tool::Trend => ScreenTool::Trend,
                Tool::HLine => ScreenTool::Level,
            },
            pan: words::TOOL_PAN.to_owned(),
            trend: words::TOOL_TREND_LINE.to_owned(),
            level: words::TOOL_HORIZONTAL_LINE.to_owned(),
            clear: words::CLEAR_DRAWINGS.to_owned(),
            latest: words::LATEST.to_owned(),
        },
        overlay,
        frame: Frame {
            w: view.w,
            h: view.h,
            first: view.first,
            bar_w: view.bar_w,
            lo: view.lo,
            hi: view.hi,
            axis_w: state.axis_w(),
            time_h: state.time_h(),
            label_px: state.label_px(),
        },
        bars,
        volume_top,
        live,
        last: Tag {
            at: series.last,
            text: chart_view::price_label(series.last),
        },
        grid: chart_view::grid(&view).into_iter().map(tag).collect(),
        times: chart_view::time_labels(series, &view, state.label_px() / chart_view::LABEL_PX)
            .into_iter()
            .map(tag)
            .collect(),
        levels,
        lines,
        pending: state.pending(),
        readout: state.readout(series).map(|r| Readout {
            price: r.price,
            time: r.time,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::feed::Feed;
    use flinttrade_desk_core::chart_view::{AXIS_W, TIME_H};

    fn market() -> Market {
        let mut market = Market::empty();
        market.feed = Some(Feed::test_market(
            5,
            time::Date::from_calendar_date(2026, time::Month::December, 14).expect("date"),
        ));
        market
    }

    fn chart() -> LiveChart {
        let mut chart = LiveChart::new(None, 1.0);
        chart.show(&market(), Instrument::Future);
        chart.input(ChartInput::Area {
            w: 800.0 + AXIS_W,
            h: 400.0 + TIME_H,
        });
        chart
    }

    #[::core::prelude::v1::test]
    fn the_newest_candle_is_sent_apart_from_the_closed_ones() {
        let chart = chart();
        assert!(chart.priced());
        let shown = chart.screen(0, None).expect("a chart");
        let live = shown.live.expect("the newest candle, followed");
        let last_closed = shown.bars.last().expect("closed candles");
        assert_eq!(live.at, last_closed.at + 1.0);
        assert_eq!(shown.frame.w, 800.0);
        assert!(shown.bars.iter().all(|b| b.at >= shown.frame.first.floor()));
        assert!(shown.volume_top >= last_closed.volume);
        assert_eq!(shown.tools.tool, ScreenTool::Pan);
        // Every label is worded in en-IN.
        assert!(shown.grid.iter().all(|t| t.text.contains('.')));
        assert!(!shown.times.is_empty());
        assert_eq!(shown.last.text, chart_view::price_label(chart.series.last));
        // A chart with no prices shows none.
        let mut empty = LiveChart::new(None, 1.0);
        empty.show(&Market::empty(), Instrument::Future);
        assert!(empty.screen(0, None).is_none());
    }

    #[::core::prelude::v1::test]
    fn pan_and_zoom_change_the_candles_in_view() {
        let mut chart = chart();
        let before = chart.screen(0, None).expect("a chart");
        // A wheel up zooms in, which is saved: fewer candles, wider.
        let zoom = chart.input(ChartInput::Wheel {
            dx: 0.0,
            dy: -200.0,
        });
        assert!(zoom.saved && zoom.shown);
        let zoomed = chart.screen(0, None).expect("a chart");
        assert!(zoomed.frame.bar_w > before.frame.bar_w);
        assert!(zoomed.bars.len() < before.bars.len());
        assert!(zoomed.frame.first > before.frame.first);
        // A drag to the right shows older candles; the newest leaves the
        // view, so none is live.
        chart.input(ChartInput::Grab { x: 400.0, y: 200.0 });
        let pan = chart.input(ChartInput::Drag { dx: 200.0 });
        assert!(pan.shown && !pan.saved);
        chart.input(ChartInput::Release);
        let panned = chart.screen(0, None).expect("a chart");
        assert!(panned.frame.first < zoomed.frame.first);
        assert!(panned.live.is_none());
        // Latest goes back.
        chart.input(ChartInput::Latest);
        let back = chart.screen(0, None).expect("a chart");
        assert_eq!(back.frame.first, zoomed.frame.first);
        assert!(back.live.is_some());
    }

    #[::core::prelude::v1::test]
    fn the_crosshair_reads_and_drawings_are_saved() {
        let mut chart = chart();
        let shown = chart.screen(0, None).expect("a chart");
        assert!(shown.readout.is_none());
        let f = shown.frame;
        let y = f.y(f.lo + (f.hi - f.lo) / 2.0);
        chart.input(ChartInput::Hover { x: 400.0, y });
        let read = chart
            .screen(0, None)
            .expect("a chart")
            .readout
            .expect("a readout");
        assert!(read.price.contains(','), "{}", read.price);
        assert!(read.time.is_some_and(|t| t.ends_with("IST")));
        chart.input(ChartInput::Leave);
        assert!(chart.screen(0, None).expect("a chart").readout.is_none());
        // A horizontal line is drawn and saved.
        chart.input(ChartInput::Tool {
            tool: ScreenTool::Level,
        });
        let drew = chart.input(ChartInput::Grab { x: 100.0, y });
        assert!(drew.saved);
        let shown = chart.screen(0, None).expect("a chart");
        assert_eq!(shown.levels.len(), 1);
        assert_eq!(shown.tools.tool, ScreenTool::Level);
        let saved = chart.saved_state();
        let back = LiveChart::new(Some(&saved), 1.0);
        assert_eq!(back.state().drawings(), chart.state().drawings());
        assert!(chart.input(ChartInput::Clear).saved);
    }
}
