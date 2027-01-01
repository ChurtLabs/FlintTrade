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
//!
//! The chart widget's chart also offers the adopted signal model's calls
//! ([`crate::signals`]): a switch beside its tools, off until it is turned
//! on and kept with the layout, and, while on, the model's long, short or
//! flat call on each closed candle in view. The calls are worked out once
//! a candle closes or the model changes ([`BarSignals`]), never on a tick.
//! The model reads the future's candles, so on an option's chart the
//! switch says so and shows none; with no adopted model it shows why and
//! cannot be turned on.

use std::rc::Rc;

use flinttrade_desk_core::chart_view::{
    self, ChartState, DAY, INTERVALS, Pointed, Shape, Span, Study, Style, Tool,
};
use flinttrade_desk_core::signals::{Adopted, BarSignals, Signal};
use flinttrade_screens::tracking::Choice;
use flinttrade_screens::tracking::candles::{
    Bar, Call, CandleChart, ChartInput, Frame, Legend, Menu, Press, Quotes, Readout, SignalMark,
    SignalSwitch, StudyLine, Style as ScreenStyle, Switch, Tag, Tool as ScreenTool, Toolbar,
};
use flinttrade_view::words::{desk as words, signals as signal_words};
use serde_json::Value;

use crate::{
    feed::OptionCandles, instrument::Instrument, market::Market, panels::chart::series_for,
};
use flinttrade_desk_core::candles::{Candle, DAY_SECONDS, Series};
use flinttrade_desk_core::past_prices::Past;

/// One chart fed from the desk's market: its zoom, pan, tool and
/// drawings, and the candles it shows.
pub struct LiveChart {
    state: ChartState,
    /// What it shows, in words.
    name: String,
    /// The market's one-minute candles.
    minutes: Series,
    /// The market's daily candles.
    days: Series,
    /// Those of the length the chart is set to.
    series: Series,
    cache: OptionCandles,
    /// Whether the market had prices for what it shows.
    priced: bool,
    /// Whether the model's calls are to be shown, as saved.
    signals_on: bool,
    /// What the model signals' switch offers, on a chart that has one.
    offer: Option<Offer>,
    /// The model's calls on the closed candles.
    calls: BarSignals,
    /// It shows a market that never closes.
    all_day: bool,
}

/// What a chart's model signals' switch can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// There is a model, and the chart shows the future.
    Ready,
    /// No adopted model.
    NoModel,
    /// The adopted model's files are there but refused.
    Refused,
    /// The chart shows an option; the model reads the future's candles.
    FutureOnly,
    /// The chart's candles are longer than the minute the model reads.
    MinuteOnly,
}

/// What a press on a chart changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    /// What the chart shows.
    pub shown: bool,
    /// What it saves: the zoom or the drawings.
    pub saved: bool,
}

impl Changed {
    /// Both.
    const BOTH: Self = Self {
        shown: true,
        saved: true,
    };
}

/// The chart's tool for the strip's.
const fn tool_of(tool: ScreenTool) -> Tool {
    match tool {
        ScreenTool::Pan => Tool::Pan,
        ScreenTool::Trend => Tool::Trend,
        ScreenTool::Ray => Tool::Ray,
        ScreenTool::Level => Tool::HLine,
        ScreenTool::Rect => Tool::Rect,
        ScreenTool::Fib => Tool::Fib,
        ScreenTool::Measure => Tool::Measure,
    }
}

/// The drawing tools, top to bottom, each with its name.
const TOOLS: [(ScreenTool, &str); 7] = [
    (ScreenTool::Pan, words::TOOL_PAN),
    (ScreenTool::Trend, words::TOOL_TREND_LINE),
    (ScreenTool::Ray, words::TOOL_RAY),
    (ScreenTool::Level, words::TOOL_HORIZONTAL_LINE),
    (ScreenTool::Rect, words::TOOL_RECTANGLE),
    (ScreenTool::Fib, words::TOOL_FIB),
    (ScreenTool::Measure, words::TOOL_MEASURE),
];

impl LiveChart {
    /// A chart restored from `saved`, its axes at text size `scale`.
    #[must_use]
    pub fn new(saved: Option<&Value>, scale: f32) -> Self {
        let mut state = ChartState::new(saved);
        state.set_scale(scale);
        Self {
            state,
            name: String::new(),
            minutes: Series {
                bar_seconds: 60,
                ..Series::default()
            },
            days: Series::default(),
            series: Series {
                bar_seconds: 60,
                ..Series::default()
            },
            cache: OptionCandles::default(),
            priced: false,
            signals_on: false,
            offer: None,
            calls: BarSignals::default(),
            all_day: false,
        }
    }

    /// The minutes in candles of the length the chart is set to.
    fn grouped(&self, minutes: u32) -> Series {
        if self.all_day {
            self.minutes.grouped_all_day(minutes)
        } else {
            self.minutes.grouped(minutes)
        }
    }

    /// Whether it is set to daily candles.
    #[must_use]
    pub fn is_daily(&self) -> bool {
        self.state.setup().minutes == DAY
    }

    /// Shows the past candles of `past`, which has no live price: of
    /// `minutes` and of `days`, either empty until it is read.
    pub fn show_past(&mut self, past: &Past, minutes: Rc<Vec<Candle>>, days: Rc<Vec<Candle>>) {
        let series = |candles: Rc<Vec<Candle>>, bar_seconds| Series {
            last: candles.last().map_or(0.0, |candle| candle.close),
            candles,
            first_index: 0,
            bar_seconds,
        };
        self.all_day = past.trades();
        self.minutes = series(minutes, 60);
        self.days = series(days, DAY_SECONDS);
        self.series = match self.state.setup().minutes {
            DAY => self.days.clone(),
            minutes => self.grouped(minutes),
        };
        self.priced = !self.series.candles.is_empty();
        self.name = past.words();
    }

    /// Gives the chart the model signals' switch, on as `on` says; it
    /// stays unavailable until [`LiveChart::follow_model`] finds a model.
    pub fn offer_signals(&mut self, on: bool) {
        self.signals_on = on;
        self.offer = Some(Offer::NoModel);
    }

    /// Whether the model's calls are to be shown, as the switch was left.
    #[must_use]
    pub const fn signals_on(&self) -> bool {
        self.signals_on
    }

    /// What the switch offers now, on a chart that has one.
    #[cfg(test)]
    #[must_use]
    pub const fn offer(&self) -> Option<Offer> {
        self.offer
    }

    /// Follows the adopted model, for a chart that shows the future when
    /// `future`: works out the calls on the closed candles (every candle
    /// but the newest) when the switch is on and they or the model changed.
    /// Returns whether the calls changed.
    pub fn follow_model(&mut self, adopted: &Adopted, future: bool) -> bool {
        if self.offer.is_none() {
            return false;
        }
        let offer = match (adopted, future) {
            (Adopted::Missing, _) => Offer::NoModel,
            (Adopted::Refused(_), _) => Offer::Refused,
            (Adopted::Ready(_), false) => Offer::FutureOnly,
            (Adopted::Ready(_), true) if self.state.setup().minutes != 1 => Offer::MinuteOnly,
            (Adopted::Ready(_), true) => Offer::Ready,
        };
        self.offer = Some(offer);
        let model = adopted
            .model()
            .filter(|_| self.signals_on && offer == Offer::Ready && self.priced);
        let candles = &self.series.candles;
        let closed = &candles[..candles.len().saturating_sub(1)];
        self.calls
            .update(model.map(|m| &**m), closed, self.series.first_index)
    }

    /// The model's calls, as last worked out.
    #[cfg(test)]
    #[must_use]
    pub const fn calls(&self) -> &BarSignals {
        &self.calls
    }

    /// Shows `instrument`'s candles from `market` (the live prices, or the
    /// test market in the tests), or none while it has no prices for it
    /// ([`series_for`]).
    pub fn show(&mut self, market: &Market, instrument: Instrument) {
        let (series, priced) = series_for(market, instrument, &mut self.cache);
        self.days = market.day_series(instrument, &series);
        self.series = match self.state.setup().minutes {
            DAY => self.days.clone(),
            minutes => series.grouped(minutes),
        };
        self.minutes = series;
        self.priced = priced;
        self.name = instrument.symbol();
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

    /// Follows the pointer of a linked chart, or stops. Whether that changed
    /// anything.
    pub fn link(&mut self, linked: Option<Pointed>) -> bool {
        self.state.link(linked)
    }

    /// What the pointer is on here, for the linked charts.
    #[must_use]
    pub fn pointed(&self) -> Option<Pointed> {
        self.state.pointed(&self.series)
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
                state.set_tool(tool_of(tool));
                Changed {
                    shown: true,
                    saved: false,
                }
            }
            ChartInput::Interval { index } => {
                let Some(&minutes) = INTERVALS.get(index) else {
                    return Changed::default();
                };
                state.set_minutes(minutes);
                self.series = if minutes == DAY {
                    self.days.clone()
                } else {
                    self.grouped(minutes)
                };
                Changed::BOTH
            }
            ChartInput::Style { index } => {
                let Some(&style) = Style::ALL.get(index) else {
                    return Changed::default();
                };
                state.setup_mut().style = style;
                Changed::BOTH
            }
            ChartInput::Study { index } => {
                let Some(&study) = Study::ALL.get(index) else {
                    return Changed::default();
                };
                state.toggle_study(study);
                Changed::BOTH
            }
            ChartInput::Span { index } => {
                let offered = Span::offered(series.is_daily());
                let Some(&(span, _)) = offered.get(index) else {
                    return Changed::default();
                };
                state.show_span(series, span);
                Changed::BOTH
            }
            ChartInput::Magnet => {
                let setup = state.setup_mut();
                setup.magnet = !setup.magnet;
                Changed::BOTH
            }
            ChartInput::Hide => {
                let setup = state.setup_mut();
                setup.hidden = !setup.hidden;
                Changed::BOTH
            }
            ChartInput::Percent => {
                let setup = state.setup_mut();
                setup.percent = !setup.percent;
                Changed::BOTH
            }
            ChartInput::Undo => Changed {
                shown: true,
                saved: state.undo(),
            },
            ChartInput::Redo => Changed {
                shown: true,
                saved: state.redo(),
            },
            // The widget's own: the chart only shows the prices.
            ChartInput::Quote { .. } => Changed::default(),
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
            ChartInput::Signals => {
                if self.offer == Some(Offer::Ready) {
                    self.signals_on = !self.signals_on;
                    Changed {
                        shown: true,
                        saved: true,
                    }
                } else {
                    Changed::default()
                }
            }
        }
    }

    /// What the chart's screen shows, as chart `id` of its widget, with
    /// `quotes` in its corner; none while the market has no prices for it.
    #[must_use]
    pub fn screen(&self, id: usize, quotes: Option<Quotes>) -> Option<CandleChart> {
        self.priced.then(|| {
            let mut shown = screen(&self.state, &self.series, id);
            shown.legend.title = format!(
                "{} \u{b7} {}",
                self.name,
                words::minutes_short(self.state.setup().minutes)
            );
            shown.quotes = quotes;
            if self.signals_on && self.offer == Some(Offer::Ready) {
                shown.signals = marks(&shown.bars, &self.calls);
            }
            shown
        })
    }

    /// What the strips around the chart offer, with `overlay` among them.
    #[must_use]
    pub fn toolbar(&self, overlay: Option<String>) -> Toolbar {
        let setup = self.state.setup();
        let rows = |names: &[&str], chosen: &dyn Fn(usize) -> bool| {
            names
                .iter()
                .enumerate()
                .map(|(index, name)| Choice {
                    label: (*name).to_owned(),
                    chosen: chosen(index),
                })
                .collect()
        };
        let switch = |label: &str, on: bool| Switch {
            label: label.to_owned(),
            on,
        };
        let press = |label: &str, enabled: bool| Press {
            label: label.to_owned(),
            enabled,
        };
        let (undo, redo) = self.state.can();
        Toolbar {
            picker: None,
            interval: Menu {
                label: words::CANDLE_LENGTH.to_owned(),
                rows: INTERVALS
                    .into_iter()
                    .map(|minutes| Choice {
                        label: words::minutes_short(minutes),
                        chosen: minutes == setup.minutes,
                    })
                    .collect(),
            },
            style: Menu {
                label: words::CHART_STYLE.to_owned(),
                rows: rows(&words::CHART_STYLES, &|k| Style::ALL[k] == setup.style),
            },
            studies: Menu {
                label: words::INDICATORS.to_owned(),
                rows: rows(&words::STUDIES, &|k| setup.studies.contains(&Study::ALL[k])),
            },
            tool: TOOLS
                .into_iter()
                .map(|(tool, _)| tool)
                .find(|tool| tool_of(*tool) == self.state.tool())
                .unwrap_or_default(),
            tools: TOOLS
                .into_iter()
                .map(|(tool, name)| (tool, name.to_owned()))
                .collect(),
            magnet: switch(words::MAGNET, setup.magnet),
            hidden: switch(words::HIDE_DRAWINGS, setup.hidden),
            percent: switch(words::PERCENT_AXIS, setup.percent),
            undo: press(words::UNDO, undo),
            redo: press(words::REDO, redo),
            clear: press(words::CLEAR_DRAWINGS, !self.state.drawings().is_empty()),
            latest: press(
                words::LATEST,
                self.state.right_offset().abs() > f32::EPSILON,
            ),
            spans: Span::offered(self.series.is_daily())
                .into_iter()
                .map(|(_, name)| name.to_owned())
                .collect(),
            signals: self
                .offer
                .map(|offer| self::switch(offer, self.signals_on && offer == Offer::Ready)),
            overlay,
        }
    }
}

/// The model signals' switch for `offer`, drawn on as `on` says.
#[must_use]
pub fn switch(offer: Offer, on: bool) -> SignalSwitch {
    SignalSwitch {
        label: signal_words::TOGGLE.to_owned(),
        on,
        available: offer == Offer::Ready,
        note: match offer {
            Offer::Ready => None,
            Offer::NoModel => Some(signal_words::NO_MODEL.to_owned()),
            Offer::Refused => Some(signal_words::REFUSED.to_owned()),
            Offer::FutureOnly => Some(signal_words::FUTURE_ONLY.to_owned()),
            Offer::MinuteOnly => Some(signal_words::MINUTE_ONLY.to_owned()),
        },
    }
}

/// The calls on the closed candles in view: a long's and a flat's mark
/// under the candle's low, a short's over its high.
#[must_use]
pub fn marks(bars: &[Bar], calls: &BarSignals) -> Vec<SignalMark> {
    bars.iter()
        .filter_map(|b| {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let index = b.at.max(0.0) as u64;
            calls.at(index).map(|signal| match signal {
                Signal::Long => SignalMark {
                    at: b.at,
                    call: Call::Long,
                    anchor: b.low,
                },
                Signal::Short => SignalMark {
                    at: b.at,
                    call: Call::Short,
                    anchor: b.high,
                },
                Signal::Flat => SignalMark {
                    at: b.at,
                    call: Call::Flat,
                    anchor: b.low,
                },
            })
        })
        .collect()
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
/// the indicators, the drawings, the last price, the corner's words and the
/// crosshair's readout, every label worded.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn screen(state: &ChartState, series: &Series, id: usize) -> CandleChart {
    let frame = state.frame(series);
    let view = frame.view;
    let setup = state.setup();
    let mut bars: Vec<Bar> = frame.shown(series).map(|(i, c)| bar(i, c)).collect();
    let live = if frame.newest_shown(series) {
        bars.pop()
    } else {
        None
    };
    let volume_top = bars.iter().map(|b| b.volume).fold(0.0, f64::max);
    let places = series.price_places();
    let mut shown = CandleChart {
        chart: id,
        tool: TOOLS
            .into_iter()
            .map(|(tool, _)| tool)
            .find(|tool| tool_of(*tool) == state.tool())
            .unwrap_or_default(),
        style: match setup.style {
            Style::Candles => ScreenStyle::Candles,
            Style::Hollow => ScreenStyle::Hollow,
            Style::Line => ScreenStyle::Line,
            Style::Area => ScreenStyle::Area,
        },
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
        volume_top,
        live,
        last: Tag {
            at: series.last,
            text: chart_view::price_label(series.last, places),
        },
        times: chart_view::time_labels(series, &view, state.label_px() / chart_view::LABEL_PX)
            .into_iter()
            .map(|(at, text)| Tag { at, text })
            .collect(),
        pending: state.pending(),
        linked: state
            .linked(series)
            .map(|(place, price)| (series.first_index as f64 + place as f64, price)),
        readout: state.readout(series).map(|r| Readout {
            price: r.price,
            time: r.time,
        }),
        ..CandleChart::default()
    };
    shown.grid = match bars.first().filter(|_| setup.percent) {
        Some(first) => chart_view::percent_grid(&view, first.open, places),
        None => chart_view::grid(&view, places),
    }
    .into_iter()
    .map(|(at, text)| Tag { at, text })
    .collect();
    if !setup.hidden {
        for shape in chart_view::shapes(series, state.drawings()) {
            match shape {
                Shape::HLine(at, text) => shown.levels.push(Tag { at, text }),
                Shape::Segment(a, b) => shown.lines.push([a, b]),
                Shape::Box(a, b) => shown.boxes.push([a, b]),
                Shape::Note(at, text) => shown.notes.push((at, text)),
            }
        }
    }
    legend(state, series, &mut shown, (frame.from, frame.to));
    shown.bars = bars;
    shown
}

/// Fills in `shown`'s indicators and corner words, its candles being
/// `series.candles[from..to]`: the figures are the candle's under the
/// pointer, here or in a linked chart, or else the newest one's.
fn legend(
    state: &ChartState,
    series: &Series,
    shown: &mut CandleChart,
    (from, to): (usize, usize),
) {
    let candles = series.candles.as_slice();
    let places = series.price_places();
    let Some(newest) = candles.len().checked_sub(1) else {
        return;
    };
    let at = state
        .hovered(series)
        .or_else(|| state.linked(series).map(|(place, _)| place))
        .unwrap_or(newest);
    let candle = &candles[at];
    let before = at.checked_sub(1).map_or(candle.open, |k| candles[k].close);
    shown.legend = Legend {
        title: String::new(),
        figures: words::OHLC
            .into_iter()
            .zip([candle.open, candle.high, candle.low, candle.close])
            .map(|(letter, price)| (letter.to_owned(), chart_view::price_label(price, places)))
            .collect(),
        change: chart_view::move_label(before, candle.close, places),
        up: candle.close >= candle.open,
        studies: Vec::new(),
    };
    #[allow(clippy::cast_precision_loss)]
    let index = |k: usize| series.first_index as f64 + k as f64;
    let live = shown.live.is_some();
    for &study in &state.setup().studies {
        let colour = study.index();
        let lines = study.lines(candles);
        if let Some(value) = lines.first().map(|l| l[at]).filter(|v| v.is_finite()) {
            shown.legend.studies.push((
                colour,
                words::STUDIES[colour].to_owned(),
                chart_view::price_label(value, places),
            ));
        }
        for (place, line) in lines.iter().enumerate() {
            let value = |k: usize| Some((index(k), line[k])).filter(|(_, v)| v.is_finite());
            let closed = if live { to - 1 } else { to };
            shown.studies.push(StudyLine {
                colour,
                faint: place > 0,
                points: (from..closed).filter_map(value).collect(),
                live: live.then(|| value(closed)).flatten(),
            });
        }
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
        chart.show(&market(), Instrument::NIFTY_FUT);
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
        assert_eq!(shown.tool, ScreenTool::Pan);
        // Every label is worded in en-IN.
        assert!(shown.grid.iter().all(|t| t.text.contains('.')));
        assert!(!shown.times.is_empty());
        assert_eq!(
            shown.last.text,
            chart_view::price_label(chart.series.last, 2)
        );
        // A chart with no prices shows none.
        let mut empty = LiveChart::new(None, 1.0);
        empty.show(&Market::empty(), Instrument::NIFTY_FUT);
        assert!(empty.screen(0, None).is_none());
    }

    #[::core::prelude::v1::test]
    fn the_adopted_models_calls_show_on_the_futures_closed_candles_once_switched_on() {
        use flinttrade_desk_core::signals::{self, testing};

        // A chart with no switch (the Scalper's) never offers one.
        let mut plain = chart();
        assert!(!plain.follow_model(&testing::adopted(), true));
        assert!(plain.toolbar(None).signals.is_none());

        // The chart widget's, off as saved, with no adopted model: the
        // switch is there, cannot be turned on, and says why.
        let mut chart = chart();
        chart.offer_signals(false);
        chart.follow_model(&signals::Adopted::Missing, true);
        assert_eq!(chart.offer(), Some(Offer::NoModel));
        let switch = chart.toolbar(None).signals.expect("the switch");
        assert!(!switch.available && !switch.on);
        assert_eq!(switch.note.as_deref(), Some(signal_words::NO_MODEL));
        assert_eq!(chart.input(ChartInput::Signals), Changed::default());
        assert!(!chart.signals_on());

        // A model: available, still off until turned on; nothing scored.
        let adopted = testing::adopted();
        chart.follow_model(&adopted, true);
        assert_eq!(chart.offer(), Some(Offer::Ready));
        assert!(chart.calls().latest().is_none());
        assert!(chart.screen(0, None).expect("a chart").signals.is_empty());
        let pressed = chart.input(ChartInput::Signals);
        assert!(pressed.shown && pressed.saved && chart.signals_on());
        assert!(chart.follow_model(&adopted, true), "scored once on");
        assert!(!chart.follow_model(&adopted, true), "not again on a tick");
        let shown = chart.screen(0, None).expect("a chart");
        assert!(
            chart
                .toolbar(None)
                .signals
                .as_ref()
                .is_some_and(|s| s.on && s.available)
        );
        assert!(!shown.signals.is_empty());
        // Each mark is the model's call on a closed candle in view, drawn
        // under a long's or a flat's low and over a short's high; the
        // newest candle, still open, has none.
        for mark in &shown.signals {
            let bar = shown
                .bars
                .iter()
                .find(|b| b.at == mark.at)
                .expect("a closed candle in view");
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let call = chart.calls().at(mark.at as u64).expect("a call");
            match (call, mark.call) {
                (signals::Signal::Long, Call::Long) | (signals::Signal::Flat, Call::Flat) => {
                    assert_eq!(mark.anchor, bar.low);
                }
                (signals::Signal::Short, Call::Short) => assert_eq!(mark.anchor, bar.high),
                other => panic!("{other:?}"),
            }
        }
        let live = shown.live.expect("the newest candle");
        assert!(shown.signals.iter().all(|m| m.at < live.at));
        // The same candles scored straight with the model give the same
        // calls.
        let candles = &chart.series.candles;
        let direct = testing::model()
            .score(&candles[..candles.len() - 1])
            .expect("scored");
        for (k, call) in direct.iter().enumerate() {
            assert_eq!(chart.calls().at(chart.series.first_index + k as u64), *call);
        }

        // On an option's chart the model is not run, and the switch says so.
        let mut option = LiveChart::new(None, 1.0);
        option.offer_signals(true);
        option.show(&market(), Instrument::nifty_call(24_000));
        option.follow_model(&adopted, false);
        assert_eq!(option.offer(), Some(Offer::FutureOnly));
        let shown = option.screen(0, None).expect("a chart");
        assert!(shown.signals.is_empty());
        assert_eq!(
            option.toolbar(None).signals.and_then(|s| s.note).as_deref(),
            Some(signal_words::FUTURE_ONLY)
        );

        // The model goes: no calls, and the switch remembers it was on.
        assert!(chart.follow_model(&signals::Adopted::Missing, true));
        assert!(chart.screen(0, None).expect("a chart").signals.is_empty());
        assert!(chart.signals_on());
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
    fn a_linked_chart_shows_where_the_others_pointer_is() {
        let (mut one, mut two) = (chart(), chart());
        assert!(one.pointed().is_none());
        one.input(ChartInput::Hover { x: 400.0, y: 100.0 });
        let on = one.pointed().expect("a candle");
        assert!(two.link(Some(on)));
        let (mine, other) = (
            one.screen(0, None).expect("a chart"),
            two.screen(0, None).expect("a chart"),
        );
        let (index, price) = other.linked.expect("the same moment");
        assert!((other.frame.x(index) - 400.0).abs() <= other.frame.bar_w);
        assert_eq!(price, on.price);
        assert_eq!(other.legend.figures, mine.legend.figures);
        assert!(mine.linked.is_none());
        assert!(two.link(None));
        assert!(two.screen(0, None).expect("a chart").linked.is_none());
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
        assert_eq!(shown.tool, ScreenTool::Level);
        let saved = chart.saved_state();
        let back = LiveChart::new(Some(&saved), 1.0);
        assert_eq!(back.state().drawings(), chart.state().drawings());
        assert!(chart.input(ChartInput::Clear).saved);
    }

    #[::core::prelude::v1::test]
    fn the_strips_set_the_candles_length_style_indicators_and_axis() {
        let mut chart = chart();
        let minutes = chart.series.candles.len();
        assert_eq!(
            chart.screen(0, None).expect("a chart").legend.figures.len(),
            4
        );
        // Five-minute candles: a fifth as many, and the length is saved.
        let five = INTERVALS.iter().position(|&m| m == 5).expect("5m");
        assert_eq!(
            chart.input(ChartInput::Interval { index: five }),
            Changed::BOTH
        );
        assert!(chart.series.candles.len() <= minutes / 5 + 2);
        assert!(chart.toolbar(None).interval.rows[five].chosen);
        let title = chart.screen(0, None).expect("a chart").legend.title;
        assert!(title.ends_with("5m"), "{title}");
        // An indicator adds its line and its figure, and goes again.
        chart.input(ChartInput::Study { index: 0 });
        let shown = chart.screen(0, None).expect("a chart");
        assert_eq!((shown.studies.len(), shown.legend.studies.len()), (1, 1));
        chart.input(ChartInput::Study { index: 0 });
        assert!(chart.screen(0, None).expect("a chart").studies.is_empty());
        chart.input(ChartInput::Style { index: 2 });
        assert_eq!(
            chart.screen(0, None).expect("a chart").style,
            ScreenStyle::Line
        );
        chart.input(ChartInput::Percent);
        let grid = chart.screen(0, None).expect("a chart").grid;
        assert!(grid.iter().all(|t| t.text.ends_with('%')), "{grid:?}");
        // All of it is kept with the layout; what is not offered changes
        // nothing.
        let back = LiveChart::new(Some(&chart.saved_state()), 1.0);
        assert_eq!(back.state().setup(), chart.state().setup());
        assert_eq!(
            chart.input(ChartInput::Interval { index: 99 }),
            Changed::default()
        );
    }

    #[::core::prelude::v1::test]
    fn a_drawing_can_be_hidden_undone_and_made_again() {
        let mut chart = chart();
        chart.input(ChartInput::Tool {
            tool: ScreenTool::Level,
        });
        let levels = |chart: &LiveChart| chart.screen(0, None).expect("a chart").levels.len();
        chart.input(ChartInput::Grab { x: 100.0, y: 100.0 });
        assert_eq!(levels(&chart), 1);
        chart.input(ChartInput::Hide);
        assert_eq!(levels(&chart), 0);
        chart.input(ChartInput::Hide);
        assert!(chart.toolbar(None).undo.enabled);
        assert!(chart.input(ChartInput::Undo).saved);
        assert_eq!(levels(&chart), 0);
        assert!(chart.input(ChartInput::Redo).saved);
        assert_eq!(levels(&chart), 1);
        assert!(!chart.toolbar(None).redo.enabled);
    }

    #[::core::prelude::v1::test]
    fn the_model_reads_one_minute_candles_only() {
        use flinttrade_desk_core::signals::testing;
        let mut chart = chart();
        chart.offer_signals(true);
        chart.input(ChartInput::Interval { index: 2 });
        chart.follow_model(&testing::adopted(), true);
        assert_eq!(chart.offer(), Some(Offer::MinuteOnly));
        assert!(chart.screen(0, None).expect("a chart").signals.is_empty());
    }
}
