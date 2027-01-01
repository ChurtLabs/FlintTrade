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
//!
//! Pivots, gaps, candle patterns and the reading over several candle lengths
//! ([`flinttrade_desk_core::chart_tools`]) are worked out when a candle
//! closes, not on a tick, and drawn with the indicators. A chart can also be
//! compared with a second instrument ([`LiveChart::compare_with`]): both
//! lines start from the first candle in view they share.

use std::rc::Rc;

use flinttrade_core::indicators::{Direction, FoundPattern, FrameReading, agreement};
use flinttrade_desk_core::chart_tools::{self, FRAMES, Gap, Pivots};
use flinttrade_desk_core::chart_view::{
    self, ChartState, DAY, INTERVALS, Pointed, Shape, Span, Study, Style, Tool,
};
use flinttrade_desk_core::signals::{Adopted, BarSignals, Signal};
use flinttrade_screens::tracking::Choice;
use flinttrade_screens::tracking::candles::{
    Bar, Call, CandleChart, ChartInput, Frame, Legend, Menu, PatternMark, Press, Quotes, Readout,
    SignalMark, SignalSwitch, StudyLine, Style as ScreenStyle, Switch, Tag, Tool as ScreenTool,
    Toolbar, Zone,
};
use flinttrade_view::en_in;
use flinttrade_view::words::{desk as words, signals as signal_words};
use serde_json::Value;

use crate::{
    feed::OptionCandles, instrument::Instrument, market::Market, panels::chart::series_for,
};
use flinttrade_desk_core::candles::{Candle, DAY_SECONDS, Series, decimal};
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
    /// The instrument it is compared with.
    compared: Option<Compared>,
    /// What is drawn over the candles, and what it was worked out from.
    tools: Tools,
    worked_from: Option<WorkedFrom>,
    /// It shows a market that never closes.
    all_day: bool,
}

/// A second instrument on a chart.
#[derive(Default)]
struct Compared {
    instrument: Instrument,
    name: String,
    cache: OptionCandles,
}

/// The colour's step of a compared instrument's line.
const COMPARED_COLOUR: usize = 3;

/// What is drawn over the candles besides the indicators' lines, for those
/// turned on.
#[derive(Default)]
struct Tools {
    pivots: Vec<(Study, Vec<Pivots>)>,
    patterns: Vec<FoundPattern>,
    gaps: Vec<Gap>,
    frames: Option<[Option<FrameReading>; FRAMES.len()]>,
}

/// What [`Tools`] are worked out from: they change only when this does.
#[derive(Clone, PartialEq)]
struct WorkedFrom {
    studies: Vec<Study>,
    bar_seconds: i64,
    name: String,
    spans: [Reach; 3],
}

/// What tells a series' closed candles from another's: how many there are,
/// when the first and the newest opened, and the prices of the last closed.
#[derive(Clone, PartialEq)]
struct Reach {
    count: usize,
    first: i64,
    newest: i64,
    closed: Option<[f64; 4]>,
}

impl Reach {
    fn of(series: &Series) -> Self {
        let candles = &series.candles;
        let opened = |c: Option<&Candle>| c.map_or(0, Candle::seconds);
        let closed = candles.len().checked_sub(2).map(|k| &candles[k]);
        Self {
            count: candles.len(),
            first: opened(candles.first()),
            newest: opened(candles.last()),
            closed: closed.map(|c| [c.open, c.high, c.low, c.close]),
        }
    }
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
            compared: None,
            tools: Tools::default(),
            worked_from: None,
            all_day: false,
        }
    }

    /// Compares what the chart shows with `instrument`, or with nothing. It
    /// shows from the next [`Self::show`].
    pub fn compare_with(&mut self, instrument: Option<Instrument>) {
        self.compared = instrument.map(|instrument| Compared {
            instrument,
            name: instrument.symbol(),
            cache: OptionCandles::default(),
        });
    }

    /// The instrument it is compared with.
    #[must_use]
    pub fn compared(&self) -> Option<Instrument> {
        self.compared.as_ref().map(|c| c.instrument)
    }

    /// Works out what is drawn over the candles, when a candle closed or
    /// something was turned on or off.
    fn work_out(&mut self) {
        let studies = &self.state.setup().studies;
        let from = WorkedFrom {
            studies: studies.clone(),
            bar_seconds: self.series.bar_seconds,
            name: self.name.clone(),
            spans: [&self.series, &self.minutes, &self.days].map(Reach::of),
        };
        if self.worked_from.as_ref() != Some(&from) {
            let (series, days) = (&self.series, &self.days);
            self.tools = Tools {
                pivots: studies
                    .iter()
                    .filter_map(|&s| Some((s, chart_tools::pivots(series, days, s.pivots()?))))
                    .collect(),
                patterns: if studies.contains(&Study::Patterns) {
                    chart_tools::patterns(series)
                } else {
                    Vec::new()
                },
                gaps: Vec::new(),
                frames: studies
                    .contains(&Study::Frames)
                    .then(|| chart_tools::frames(&self.minutes, days)),
            };
            self.worked_from = Some(from);
        }
        // The newest candle may close a gap before it ends.
        if studies.contains(&Study::Gaps) {
            self.tools.gaps = chart_tools::gaps(&self.series, &self.minutes, &self.days);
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
    pub fn show_ended(&mut self, past: &Past, minutes: Rc<Vec<Candle>>, days: Rc<Vec<Candle>>) {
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
        self.work_out();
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
        let minutes = self.state.setup().minutes;
        let beside = self.compared.as_mut().map(|other| {
            let (series, priced) = series_for(market, other.instrument, &mut other.cache);
            let series = match minutes {
                DAY if priced => market.day_series(other.instrument, &series),
                DAY => Series::default(),
                minutes => series.grouped(minutes),
            };
            chart_tools::beside(&self.series, &series)
        });
        self.state.set_beside(beside.unwrap_or_default());
        self.work_out();
    }

    /// Shows `candles`, one-minute ones of a past day and those before it,
    /// the last price being `last`: what a replay has played so far.
    pub fn show_past(&mut self, name: &str, candles: &[Candle], last: f64) {
        let series = Series {
            candles: std::rc::Rc::new(candles.to_vec()),
            first_index: 0,
            last,
            bar_seconds: 60,
        };
        self.days = series.days(&[]);
        self.series = match self.state.setup().minutes {
            DAY => self.days.clone(),
            minutes => series.grouped(minutes),
        };
        self.minutes = series;
        self.priced = true;
        name.clone_into(&mut self.name);
        self.work_out();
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

    /// The price at `(x, y)` of the chart's area, for a right click there:
    /// none off the plot, with no price, or while a drawing is half made,
    /// which a right click drops instead.
    #[must_use]
    pub fn price_at(&self, at: (f32, f32)) -> Option<f64> {
        let view = self.state.frame(&self.series).view;
        (self.priced && self.state.pending().is_none() && view.contains(at))
            .then(|| view.price(at.1))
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
            ChartInput::Menu { .. } => {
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
                // The widget shows the market again, with the second
                // instrument's candles of this length.
                self.state.set_beside(Vec::new());
                self.work_out();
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
                self.work_out();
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
            ChartInput::Quote { .. }
            | ChartInput::Compare { .. }
            | ChartInput::Order { .. }
            | ChartInput::Lots { .. } => Changed::default(),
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
            self.overlays(&mut shown);
            if self.signals_on && self.offer == Some(Offer::Ready) {
                shown.signals = marks(&shown.bars, &self.calls);
            }
            shown
        })
    }

    /// Adds to `shown` the second instrument's line, the pivots, the gaps,
    /// the patterns and the reading over several lengths, each with its
    /// words in the corner.
    fn overlays(&self, shown: &mut CandleChart) {
        let (state, series) = (&self.state, &self.series);
        let candles = series.candles.as_slice();
        let Some(newest) = candles.len().checked_sub(1) else {
            return;
        };
        let frame = state.frame(series);
        let range = (frame.from, frame.to);
        let places = series.price_places();
        let price = |value: f64| chart_view::price_label(value, places);
        let percent = |value: f64| format!("{}%", en_in::signed(decimal(value), 2));
        #[allow(clippy::cast_precision_loss)]
        let index = |k: usize| series.first_index as f64 + k as f64;
        let pointed = state
            .hovered(series)
            .or_else(|| state.linked(series).map(|(place, _)| place));
        let at = pointed.unwrap_or(newest);
        let mut say = |colour: usize, name: &str, value: String| {
            shown.legend.studies.push((colour, name.to_owned(), value));
        };

        if let Some(other) = &self.compared {
            let mut points: Vec<(f64, f64)> = state
                .compared(series, range)
                .into_iter()
                .map(|(k, price)| (index(k), price))
                .collect();
            let start = state.compared_from(range);
            let moved = start.zip(state.beside(at)).and_then(|(start, now)| {
                let before = state.beside(start)?;
                let own = candles[at].close / candles[start].close - 1.0;
                Some(format!(
                    "{} \u{b7} {} {}",
                    percent((now / before - 1.0) * 100.0),
                    self.name,
                    percent(own * 100.0),
                ))
            });
            say(
                COMPARED_COLOUR,
                &other.name,
                moved.unwrap_or_else(|| words::COMPARE_WAITING.to_owned()),
            );
            let live = shown
                .live
                .as_ref()
                .and_then(|live| points.pop_if(|(k, _)| *k >= live.at));
            shown.studies.push(StudyLine {
                colour: COMPARED_COLOUR,
                faint: false,
                points,
                live,
            });
        }

        for (study, days) in &self.tools.pivots {
            let (colour, name) = (study.colour(), words::STUDIES[study.index()]);
            let of = days.iter().find(|d| (d.from..d.to).contains(&at));
            say(
                colour,
                name,
                of.and_then(|d| d.levels.first())
                    .map_or_else(|| words::NO_PIVOTS.to_owned(), |(_, pivot)| price(*pivot)),
            );
            let in_view = days
                .iter()
                .filter(|d| d.from < frame.to && d.to > frame.from);
            let last = in_view.clone().next_back().map(|d| d.from);
            for day in in_view {
                let ends = (index(day.from) - 0.5, index(day.to - 1) + 0.5);
                for (place, &(level, at)) in day.levels.iter().enumerate() {
                    shown.studies.push(StudyLine {
                        colour,
                        faint: place > 0,
                        points: vec![(ends.0, at), (ends.1, at)],
                        live: None,
                    });
                    if last == Some(day.from) {
                        // Over its line, from the left of what is in view.
                        let view = &frame.view;
                        let over = view.price(view.y(at) - state.label_px() * 0.75);
                        let left = ends.0.max(view.first - 0.4);
                        shown
                            .notes
                            .push(((left, over), format!("{level} {}", price(at))));
                    }
                }
            }
        }

        let on = |study: Study| state.setup().studies.contains(&study);
        if on(Study::Patterns) {
            let study = Study::Patterns;
            let found = &self.tools.patterns;
            let names = |at: usize| {
                let here = found.iter().filter(|p| p.at == at);
                let names: Vec<_> = here.map(|p| words::pattern(p.kind)).collect();
                (!names.is_empty()).then(|| names.join(", "))
            };
            let value = match pointed {
                Some(at) => names(at).unwrap_or_else(|| words::NO_PATTERN_HERE.to_owned()),
                None => found
                    .last()
                    .and_then(|p| Some(format!("{}, {}", names(p.at)?, self.when(p.at))))
                    .unwrap_or_else(|| words::NO_PATTERN.to_owned()),
            };
            say(study.colour(), words::STUDIES[study.index()], value);
            for p in found.iter().filter(|p| (range.0..range.1).contains(&p.at)) {
                let (at, up) = (index(p.at), p.kind.rises());
                // One mark a candle and side, however many patterns it ends.
                if shown.patterns.iter().any(|m| {
                    m.at.total_cmp(&at).is_eq() && (m.up == Some(true)) == (up == Some(true))
                }) {
                    continue;
                }
                shown.patterns.push(PatternMark {
                    at,
                    up,
                    anchor: if up == Some(true) {
                        candles[p.at].low
                    } else {
                        candles[p.at].high
                    },
                });
            }
        }

        if on(Study::Gaps) {
            let study = Study::Gaps;
            let gaps = &self.tools.gaps;
            let day = candles[at].time.date();
            let here = gaps.iter().find(|g| candles[g.from].time.date() == day);
            let mut value = here.map_or_else(
                || words::NO_GAP.to_owned(),
                |g| {
                    let size = format!("{}%", en_in::number(decimal(g.percent().abs()), 2));
                    let filled = g.filled.map(|when| {
                        if series.is_daily() {
                            en_in::date(when.date())
                        } else if when.date() == day {
                            en_in::time_hm(when.time())
                        } else {
                            en_in::date_time(when)
                        }
                    });
                    words::gap(g.open > g.close, &size, filled.as_deref())
                },
            );
            let (closed, all) = chart_tools::closed_same_day(series, gaps);
            if all > 0 {
                let count = |n: usize| en_in::quantity(i64::try_from(n).unwrap_or(i64::MAX));
                value = format!(
                    "{value} \u{b7} {}",
                    words::gaps_closed(&count(closed), &count(all))
                );
            }
            say(study.colour(), words::STUDIES[study.index()], value);
            let in_view = gaps
                .iter()
                .filter(|g| g.from < frame.to && g.to >= frame.from);
            shown.zones.extend(in_view.map(|g| Zone {
                from: index(g.from) - 0.5,
                to: index(g.to),
                low: g.open.min(g.close),
                high: g.open.max(g.close),
                up: g.open > g.close,
            }));
        }

        if let Some(frames) = &self.tools.frames {
            let study = Study::Frames;
            let read: Vec<FrameReading> = frames.iter().flatten().copied().collect();
            let whole = agreement(&read).map_or_else(
                || words::FRAME_NO_TREND.to_owned(),
                |(way, count, all)| match way {
                    Direction::Rising => words::frames_agree(count, all, words::FRAME_RISING),
                    Direction::Falling => words::frames_agree(count, all, words::FRAME_FALLING),
                    Direction::Flat => words::FRAMES_SPLIT.to_owned(),
                },
            );
            say(study.colour(), words::STUDIES[study.index()], whole);
            for (minutes, read) in FRAMES.into_iter().zip(frames) {
                say(
                    study.colour(),
                    &words::minutes_short(minutes),
                    read.as_ref()
                        .map_or_else(|| words::FRAME_TOO_FEW.to_owned(), frame_words),
                );
            }
        }
    }

    /// When candle `k` opened, in short.
    fn when(&self, k: usize) -> String {
        let time = self.series.candles[k].time;
        if self.series.is_daily() {
            en_in::date(time.date())
        } else {
            en_in::date_time(time)
        }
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
            compare: None,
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

/// What one candle length says, in words.
fn frame_words(read: &FrameReading) -> String {
    let mut said = vec![
        match read.trend {
            Some(Direction::Rising) => words::FRAME_RISING,
            Some(Direction::Falling) => words::FRAME_FALLING,
            Some(Direction::Flat) => words::FRAME_FLAT,
            None => words::FRAME_NO_TREND,
        }
        .to_owned(),
    ];
    said.extend(
        read.rsi
            .map(|rsi| format!("{} {}", words::RSI, en_in::number(decimal(rsi), 1))),
    );
    said.extend(read.macd.map(|macd| {
        if macd < 0.0 {
            words::MACD_DOWN
        } else {
            words::MACD_UP
        }
        .to_owned()
    }));
    said.extend(read.over_average.map(|over| {
        if over {
            words::OVER_AVERAGE
        } else {
            words::UNDER_AVERAGE
        }
        .to_owned()
    }));
    said.join(" \u{b7} ")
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
        let colour = study.colour();
        let lines = study.lines(candles);
        if let Some(value) = lines.first().map(|l| l[at]).filter(|v| v.is_finite()) {
            shown.legend.studies.push((
                colour,
                words::STUDIES[study.index()].to_owned(),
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

    /// A chart of two days of five-minute moves: the second opens 1% up and
    /// trades back to the first's close.
    fn two_day_chart() -> LiveChart {
        use flinttrade_core::ist::IstDateTime;
        let day =
            |n: u8| time::Date::from_calendar_date(2026, time::Month::December, n).expect("date");
        let candle = |n: u8, minute: u8, open: f64, close: f64| Candle {
            time: IstDateTime::new(
                day(n),
                time::Time::from_hms(9, 15 + minute, 0).expect("time"),
            ),
            open,
            high: open.max(close) + 0.5,
            low: open.min(close) - 0.5,
            close,
            volume: 10,
        };
        let candles = vec![
            candle(14, 0, 95.0, 105.0),
            candle(14, 1, 105.0, 100.0),
            candle(15, 0, 101.0, 102.0),
            candle(15, 1, 102.0, 100.0),
            candle(15, 2, 100.0, 103.0),
        ];
        let mut chart = LiveChart::new(None, 1.0);
        chart.minutes = Series {
            last: 103.0,
            candles: std::rc::Rc::new(candles),
            first_index: 0,
            bar_seconds: 60,
        };
        chart.days = chart.minutes.days(&[]);
        chart.series = chart.minutes.clone();
        chart.priced = true;
        "NIFTY FUT".clone_into(&mut chart.name);
        chart
    }

    fn turn_on(chart: &mut LiveChart, study: Study) {
        let index = study.index();
        assert!(chart.input(ChartInput::Study { index }).saved);
    }

    fn said(shown: &CandleChart, name: &str) -> String {
        let row = shown.legend.studies.iter().find(|(_, n, _)| n == name);
        row.unwrap_or_else(|| panic!("no {name}")).2.clone()
    }

    #[::core::prelude::v1::test]
    fn pivots_are_drawn_across_their_day_and_named_once() {
        let mut chart = two_day_chart();
        turn_on(&mut chart, Study::Pivots);
        let shown = chart.screen(0, None).expect("a chart");
        // (105.5 + 94.5 + 100) / 3, over the second day alone.
        assert_eq!(said(&shown, "Pivots, classic"), "100.00");
        assert_eq!(shown.studies.len(), 7);
        let pivot = &shown.studies[0];
        assert!(!pivot.faint && pivot.live.is_none());
        assert_eq!(pivot.points, [(1.5, 100.0), (4.5, 100.0)]);
        assert_eq!(shown.notes.len(), 7);
        assert_eq!(shown.notes[0].1, "P 100.00");
        turn_on(&mut chart, Study::Pivots);
        assert!(chart.screen(0, None).expect("a chart").studies.is_empty());
    }

    #[::core::prelude::v1::test]
    fn another_instruments_levels_are_its_own() {
        let mut chart = two_day_chart();
        turn_on(&mut chart, Study::Pivots);
        // The same minutes, at twice the price.
        let mut candles = chart.minutes.candles.to_vec();
        for c in &mut candles {
            (c.open, c.high) = (c.open * 2.0, c.high * 2.0);
            (c.low, c.close) = (c.low * 2.0, c.close * 2.0);
        }
        chart.minutes.candles = std::rc::Rc::new(candles);
        chart.days = chart.minutes.days(&[]);
        chart.series = chart.minutes.clone();
        chart.work_out();
        let shown = chart.screen(0, None).expect("a chart");
        assert_eq!(said(&shown, "Pivots, classic"), "200.00");
    }

    #[::core::prelude::v1::test]
    fn a_gap_is_shaded_until_it_closes_and_put_in_words() {
        let mut chart = two_day_chart();
        turn_on(&mut chart, Study::Gaps);
        let shown = chart.screen(0, None).expect("a chart");
        assert_eq!(
            shown.zones,
            [Zone {
                from: 1.5,
                to: 3.0,
                low: 100.0,
                high: 101.0,
                up: true
            }]
        );
        assert_eq!(said(&shown, "Opening gaps"), "up 1.00%, closed 09:16");
    }

    #[::core::prelude::v1::test]
    fn a_pattern_is_marked_and_the_newest_is_named() {
        let mut chart = two_day_chart();
        turn_on(&mut chart, Study::Patterns);
        let shown = chart.screen(0, None).expect("a chart");
        // The fall at 09:16 covers the rise before it.
        let mark = shown.patterns.last().expect("a mark");
        assert_eq!((mark.at, mark.up, mark.anchor), (3.0, Some(false), 102.5));
        assert!(said(&shown, "Candle patterns").starts_with("Bearish engulfing, 15 Dec"));
    }

    #[::core::prelude::v1::test]
    fn too_few_candles_for_a_length_are_said_and_not_guessed() {
        let mut chart = two_day_chart();
        turn_on(&mut chart, Study::Frames);
        let shown = chart.screen(0, None).expect("a chart");
        assert_eq!(said(&shown, "Several time frames"), words::FRAME_NO_TREND);
        assert_eq!(said(&shown, "5m"), words::FRAME_TOO_FEW);
        assert_eq!(said(&shown, "1D"), words::FRAME_TOO_FEW);
    }

    #[::core::prelude::v1::test]
    fn a_second_instrument_starts_from_the_same_price_and_stays_in_view() {
        let mut chart = two_day_chart();
        chart.compare_with(Some(Instrument::nifty_call(24_000)));
        chart.state.set_beside(vec![50.0, 50.0, 55.0, 60.0, 75.0]);
        let shown = chart.screen(0, None).expect("a chart");
        let line = shown.studies.last().expect("a line");
        assert_eq!(line.points[0], (0.0, 105.0));
        // Up half, on this chart's prices.
        let (_, newest) = line.live.expect("the newest");
        assert!((newest - 157.5).abs() < 1e-9);
        assert!(shown.frame.hi > 157.5);
        assert_eq!(
            said(&shown, "NIFTY 24,000 CE"),
            "+50.00% \u{b7} NIFTY FUT -1.90%"
        );
        // Before its prices come, that is said and nothing is drawn.
        chart.state.set_beside(Vec::new());
        let shown = chart.screen(0, None).expect("a chart");
        assert_eq!(said(&shown, "NIFTY 24,000 CE"), words::COMPARE_WAITING);
        assert!(shown.studies.iter().all(|l| l.points.is_empty()));
    }

    #[::core::prelude::v1::test]
    fn every_indicator_has_its_name() {
        let chart = chart();
        let rows = chart.toolbar(None).studies.rows;
        assert_eq!(rows.len(), Study::ALL.len());
        assert_eq!(rows[Study::Frames.index()].label, "Several time frames");
        assert_eq!(rows[Study::PivotsDemark.index()].label, "Pivots, DeMark");
    }
}
