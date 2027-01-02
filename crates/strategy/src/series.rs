//! Built-in calculations over several candles, one candle at a time.

use std::collections::VecDeque;

use flinttrade_core::indicators::swing::Turn;
use flinttrade_core::indicators::{
    Atr, BollingerBands, Dmi, Ema, EmaSeed, IndicatorError, IndicatorResult, Macd, Obv,
    ParabolicSar, Rma, Rsi, Sma, Stochastic, Supertrend, SupertrendStart, Turns, Vwap, Wma,
};

use crate::file::EmaStart;
use crate::program::Value;

/// The candle's numbers an engine may need.
#[derive(Debug, Clone, Copy)]
pub struct Bar {
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
    pub new_day: bool,
}

/// The most values one engine gives.
pub const OUTPUTS: usize = 3;

/// A running calculation.
#[derive(Debug, Clone)]
pub enum Engine {
    Sma(Sma),
    Ema(Ema),
    Rma(Rma),
    Wma(Wma),
    Rsi(Rsi),
    Highest(Window),
    Lowest(Window),
    Total(Window),
    SinceHighest(Window),
    SinceLowest(Window),
    TotalToday(Option<f64>),
    TotalSoFar(f64),
    MeanDeviation(Window),
    Percentile(Window, f64),
    PercentRank(Window),
    Weighted(Window, Vec<f64>),
    Macd(Macd),
    Bollinger(BollingerBands),
    Atr(Atr),
    Dmi(Dmi),
    Supertrend(Supertrend),
    Stochastic(Stochastic),
    Sar(ParabolicSar),
    StartedSar(StartedSar),
    SwingHigh(Turns),
    SwingLow(Turns),
    Obv(Obv),
    Vwap(Vwap),
    CandlesSince(Option<f64>),
    ValueWhen(Value),
}

/// The last few values.
#[derive(Debug, Clone)]
pub struct Window {
    size: usize,
    values: VecDeque<f64>,
}

impl Window {
    fn new(size: usize) -> Self {
        Self {
            size,
            values: VecDeque::new(),
        }
    }

    /// Adds a value and folds the window once it is full.
    fn fold(&mut self, value: f64, with: fn(f64, f64) -> f64) -> Option<f64> {
        self.push(value)
            .then(|| self.values.iter().copied().reduce(with))
            .flatten()
    }

    /// Adds a value, and answers whether the window is full.
    fn push(&mut self, value: f64) -> bool {
        if self.values.len() == self.size {
            self.values.pop_front();
        }
        self.values.push_back(value);
        self.values.len() == self.size
    }

    /// Adds a value and, once the window is full, finds how far the values
    /// are from their average, on average.
    fn mean_deviation(&mut self, value: f64) -> Option<f64> {
        if !self.push(value) {
            return None;
        }
        #[allow(clippy::cast_precision_loss)] // a period is small
        let count = self.values.len() as f64;
        let average = self.values.iter().sum::<f64>() / count;
        let apart = self.values.iter().map(|value| (value - average).abs());
        Some(apart.sum::<f64>() / count)
    }

    /// Adds a value and, once the window is full, finds the one `percent` of
    /// the way up, between two of them where it falls between.
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::cast_sign_loss
    )] // a place inside a small window
    fn percentile(&mut self, value: f64, percent: f64) -> Option<f64> {
        if !self.push(value) {
            return None;
        }
        let mut sorted: Vec<f64> = self.values.iter().copied().collect();
        sorted.sort_by(f64::total_cmp);
        let place = percent / 100.0 * (sorted.len() - 1) as f64;
        // A place a hair from a whole one is that one.
        let place = if (place - place.round()).abs() < 1e-9 {
            place.round()
        } else {
            place
        };
        let low = sorted.get(place.floor() as usize)?;
        let high = sorted.get(place.ceil() as usize)?;
        Some(low + place.fract() * (high - low))
    }

    /// Adds a value and, once the window is full, finds the percent of the
    /// values before it that are no higher.
    fn percent_rank(&mut self, value: f64) -> Option<f64> {
        if !self.push(value) {
            return None;
        }
        let before = self.values.len() - 1;
        let not_higher = self.values.iter().take(before).filter(|v| **v <= value);
        #[allow(clippy::cast_precision_loss)] // a period is small
        Some(100.0 * not_higher.count() as f64 / before as f64)
    }

    /// Adds a value and, once the window is full, averages the values with a
    /// weight for each, the oldest first.
    fn weighted(&mut self, value: f64, weights: &[f64]) -> Option<f64> {
        if !self.push(value) {
            return None;
        }
        let sum: f64 = self.values.iter().zip(weights).map(|(v, w)| v * w).sum();
        Some(sum / weights.iter().sum::<f64>())
    }

    /// Adds a value and, once the window is full, counts the candles since
    /// the one no other is `better` than. The latest of equals wins.
    fn since(&mut self, value: f64, better: fn(&f64, &f64) -> bool) -> Option<f64> {
        if !self.push(value) {
            return None;
        }
        let mut best = (0_u32, value);
        for (back, value) in (0_u32..).zip(self.values.iter().rev()) {
            if better(value, &best.1) {
                best = (back, *value);
            }
        }
        Some(f64::from(best.0))
    }
}

/// The weights of an Arnaud Legoux moving average, the oldest first: a bell
/// `offset` of the way to the newest candle, narrower as `sigma` grows.
fn bell(period: usize, offset: f64, sigma: f64) -> IndicatorResult<Vec<f64>> {
    let is_usable = sigma > 0.0 && (0.0..=1.0).contains(&offset);
    #[allow(clippy::cast_precision_loss)] // a period is small
    let weights: Vec<f64> = (0..period)
        .map(|at| {
            let centre = offset * (period - 1) as f64;
            let width = period as f64 / sigma;
            let apart = at as f64 - centre;
            (-(apart * apart) / (2.0 * width * width)).exp()
        })
        .collect();
    // A very narrow bell between two candles gives every candle no weight.
    if is_usable && weights.iter().sum::<f64>() > 0.0 {
        Ok(weights)
    } else {
        Err(IndicatorError::BadParameter)
    }
}

/// The engine behind the word `name`, and which of its values the word is.
///
/// `fixed` holds the word's unchanging inputs in order, already checked to be
/// whole and at least 1 where they are periods. `None` when `name` is not
/// worked out over several candles.
pub fn engine(
    name: &str,
    fixed: &[f64],
    ema_start: EmaStart,
) -> Option<(&'static str, usize, IndicatorResult<Engine>)> {
    let number = |index: usize| fixed.get(index).copied().unwrap_or(f64::NAN);
    // Checked by the caller to be a small whole number.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let period = |index: usize| number(index) as usize;
    let macd = || Macd::new(period(0), period(1), period(2)).map(Engine::Macd);
    let bollinger = || BollingerBands::new(period(0), number(1)).map(Engine::Bollinger);
    let dmi = || Dmi::new(period(0)).map(Engine::Dmi);
    let supertrend = || {
        let start = if number(2) > 0.5 {
            SupertrendStart::Down
        } else {
            SupertrendStart::ByClose
        };
        Supertrend::with_start(period(0), number(1), start).map(Engine::Supertrend)
    };
    let stochastic = || Stochastic::new(period(0), period(1)).map(Engine::Stochastic);
    let sar = || {
        Ok(if number(2) == 0.0 {
            Engine::Sar(ParabolicSar::new(number(0), number(1)))
        } else {
            Engine::StartedSar(StartedSar::new(number(2), number(0), number(1)))
        })
    };
    let turns = |turn| Turns::new(turn, period(0), period(1));
    Some(match name {
        "sma" => ("sma", 0, Sma::new(period(0)).map(Engine::Sma)),
        "ema" => {
            let seed = match ema_start {
                EmaStart::Average => EmaSeed::Sma,
                EmaStart::FirstValue => EmaSeed::FirstValue,
            };
            ("ema", 0, Ema::with_seed(period(0), seed).map(Engine::Ema))
        }
        "rma" => ("rma", 0, Rma::new(period(0)).map(Engine::Rma)),
        "wma" => ("wma", 0, Wma::new(period(0)).map(Engine::Wma)),
        "rsi" => ("rsi", 0, Rsi::new(period(0)).map(Engine::Rsi)),
        "highest" => ("highest", 0, Ok(Engine::Highest(Window::new(period(0))))),
        "lowest" => ("lowest", 0, Ok(Engine::Lowest(Window::new(period(0))))),
        "total" => ("total", 0, Ok(Engine::Total(Window::new(period(0))))),
        "candles_since_highest" => {
            let window = Window::new(period(0));
            ("since_highest", 0, Ok(Engine::SinceHighest(window)))
        }
        "candles_since_lowest" => {
            let window = Window::new(period(0));
            ("since_lowest", 0, Ok(Engine::SinceLowest(window)))
        }
        "total_today" => ("total_today", 0, Ok(Engine::TotalToday(None))),
        "total_so_far" => ("total_so_far", 0, Ok(Engine::TotalSoFar(0.0))),
        "mean_deviation" => {
            let window = Window::new(period(0));
            ("mean_deviation", 0, Ok(Engine::MeanDeviation(window)))
        }
        "percentile" => {
            let engine = if (0.0..=100.0).contains(&number(1)) {
                Ok(Engine::Percentile(Window::new(period(0)), number(1)))
            } else {
                Err(IndicatorError::BadParameter)
            };
            ("percentile", 0, engine)
        }
        "percent_rank" => {
            let window = Window::new(period(0) + 1);
            ("percent_rank", 0, Ok(Engine::PercentRank(window)))
        }
        "alma" => {
            let weights = bell(period(0), number(1), number(2));
            let engine = |weights| Engine::Weighted(Window::new(period(0)), weights);
            ("alma", 0, weights.map(engine))
        }
        "macd" => ("macd", 0, macd()),
        "macd_signal" => ("macd", 1, macd()),
        "macd_histogram" => ("macd", 2, macd()),
        "bollinger_upper" => ("bollinger", 0, bollinger()),
        "bollinger_middle" => ("bollinger", 1, bollinger()),
        "bollinger_lower" => ("bollinger", 2, bollinger()),
        "atr" => ("atr", 0, Atr::new(period(0)).map(Engine::Atr)),
        "adx" => ("dmi", 0, dmi()),
        "plus_di" => ("dmi", 1, dmi()),
        "minus_di" => ("dmi", 2, dmi()),
        "supertrend" => ("supertrend", 0, supertrend()),
        "supertrend_up" => ("supertrend", 1, supertrend()),
        "stochastic_k" => ("stochastic", 0, stochastic()),
        "stochastic_d" => ("stochastic", 1, stochastic()),
        "sar" => ("sar", 0, sar()),
        "sar_up" => ("sar", 1, sar()),
        "swing_high" => ("swing_high", 0, turns(Turn::High).map(Engine::SwingHigh)),
        "swing_low" => ("swing_low", 0, turns(Turn::Low).map(Engine::SwingLow)),
        "obv" => ("obv", 0, Ok(Engine::Obv(Obv::new()))),
        "vwap" => ("vwap", 0, Ok(Engine::Vwap(Vwap::new()))),
        "candles_since" => ("candles_since", 0, Ok(Engine::CandlesSince(None))),
        "value_when" => ("value_when", 0, Ok(Engine::ValueWhen(Value::Missing))),
        _ => return None,
    })
}

impl Engine {
    /// Adds a candle. `inputs` are the word's changing inputs in order.
    ///
    /// A missing source is left out, so an average of an average starts when
    /// the inner one does.
    pub fn update(&mut self, bar: Bar, inputs: &[Value]) -> [Value; OUTPUTS] {
        let source = inputs.first().and_then(|value| value.number());
        let mut out = [Value::Missing; OUTPUTS];
        let some = Value::from_number;
        match self {
            Self::Sma(e) => out[0] = some(source.and_then(|v| e.update(v))),
            Self::Ema(e) => out[0] = some(source.and_then(|v| e.update(v))),
            Self::Rma(e) => out[0] = some(source.and_then(|v| e.update(v))),
            Self::Wma(e) => out[0] = some(source.and_then(|v| e.update(v))),
            Self::Rsi(e) => out[0] = some(source.and_then(|v| e.update(v))),
            Self::Highest(w) => out[0] = some(source.and_then(|v| w.fold(v, f64::max))),
            Self::Lowest(w) => out[0] = some(source.and_then(|v| w.fold(v, f64::min))),
            Self::Total(w) => out[0] = some(source.and_then(|v| w.fold(v, |a, b| a + b))),
            Self::SinceHighest(w) => out[0] = some(source.and_then(|v| w.since(v, f64::gt))),
            Self::SinceLowest(w) => out[0] = some(source.and_then(|v| w.since(v, f64::lt))),
            Self::TotalToday(total) => {
                if bar.new_day {
                    *total = None;
                }
                if let Some(value) = source {
                    *total = Some(total.unwrap_or(0.0) + value);
                }
                out[0] = some(*total);
            }
            Self::TotalSoFar(total) => {
                if let Some(value) = source {
                    *total += value;
                    out[0] = some(Some(*total));
                }
            }
            Self::MeanDeviation(w) => {
                out[0] = some(source.and_then(|v| w.mean_deviation(v)));
            }
            Self::Percentile(w, percent) => {
                out[0] = some(source.and_then(|v| w.percentile(v, *percent)));
            }
            Self::PercentRank(w) => out[0] = some(source.and_then(|v| w.percent_rank(v))),
            Self::Weighted(w, weights) => {
                out[0] = some(source.and_then(|v| w.weighted(v, weights)));
            }
            Self::Macd(e) => {
                if let Some(bar) = source.and_then(|v| e.update(v)) {
                    out = [some(Some(bar.macd)), some(bar.signal), some(bar.histogram)];
                }
            }
            Self::Bollinger(e) => {
                if let Some(bands) = source.and_then(|v| e.update(v)) {
                    out = [bands.upper, bands.middle, bands.lower].map(|v| some(Some(v)));
                }
            }
            Self::Atr(e) => out[0] = some(e.update(bar.high, bar.low, bar.close)),
            Self::Dmi(e) => {
                if let Some(dmi) = e.update(bar.high, bar.low, bar.close) {
                    out = [
                        some(dmi.adx),
                        some(Some(dmi.plus_di)),
                        some(Some(dmi.minus_di)),
                    ];
                }
            }
            Self::Supertrend(e) => {
                if let Some(trend) = e.update(bar.high, bar.low, bar.close) {
                    out[0] = some(Some(trend.value));
                    out[1] = Value::Truth(trend.uptrend);
                }
            }
            Self::Stochastic(e) => {
                if let Some(stochastic) = e.update(bar.high, bar.low, bar.close) {
                    out[0] = some(Some(stochastic.k));
                    out[1] = some(stochastic.d);
                }
            }
            Self::Sar(e) => {
                if let Some(sar) = e.update(bar.high, bar.low) {
                    out[0] = some(Some(sar.sar));
                    out[1] = Value::Truth(sar.uptrend);
                }
            }
            Self::StartedSar(e) => {
                if let Some((sar, up)) = e.update(bar.high, bar.low, bar.close) {
                    out[0] = some(Some(sar));
                    out[1] = Value::Truth(up);
                }
            }
            Self::SwingHigh(e) => out[0] = some(e.push(bar.high)),
            Self::SwingLow(e) => out[0] = some(e.push(bar.low)),
            Self::Obv(e) => out[0] = some(Some(e.update(bar.close, bar.volume))),
            Self::Vwap(e) => {
                out[0] = some(e.update(bar.high, bar.low, bar.close, bar.volume, bar.new_day));
            }
            Self::CandlesSince(since) => {
                *since = if inputs.first().is_some_and(|value| value.is_yes()) {
                    Some(0.0)
                } else {
                    since.map(|count| count + 1.0)
                };
                out[0] = some(*since);
            }
            Self::ValueWhen(held) => {
                if inputs.first().is_some_and(|value| value.is_yes()) {
                    *held = inputs.get(1).copied().unwrap_or(Value::Missing);
                }
                out[0] = *held;
            }
        }
        out
    }
}

/// The parabolic SAR as Pine's manual writes it, which TradingView's own
/// follows. It starts on the second candle the way the close went, and turns
/// before it is held within the last two candles.
#[derive(Debug, Clone)]
pub struct StartedSar {
    start: f64,
    step: f64,
    max: f64,
    now: Option<SarNow>,
    /// The last candle's high, low and close, then the one's before it.
    last: [Option<[f64; 3]>; 2],
}

#[derive(Debug, Clone, Copy)]
struct SarNow {
    sar: f64,
    furthest: f64,
    speed: f64,
    up: bool,
}

impl StartedSar {
    fn new(start: f64, step: f64, max: f64) -> Self {
        Self {
            start,
            step,
            max,
            now: None,
            last: [None, None],
        }
    }

    fn update(&mut self, high: f64, low: f64, close: f64) -> Option<(f64, bool)> {
        // As wide as Pine's own comparisons.
        const SAME: f64 = 1e-10;
        let [last, before] = self.last;
        self.last = [Some([high, low, close]), last];
        let [last_high, last_low, last_close] = last?;
        let mut is_new = self.now.is_none();
        let mut now = self.now.unwrap_or_else(|| {
            let up = close - last_close > SAME;
            SarNow {
                sar: if up { last_low } else { last_high },
                furthest: if up { high } else { low },
                speed: self.start,
                up,
            }
        });
        now.sar += now.speed * (now.furthest - now.sar);
        let turns = if now.up {
            now.sar - low > SAME
        } else {
            high - now.sar > SAME
        };
        if turns {
            is_new = true;
            now.sar = if now.up {
                high.max(now.furthest)
            } else {
                low.min(now.furthest)
            };
            now.up = !now.up;
            now.furthest = if now.up { high } else { low };
            now.speed = self.start;
        }
        let further = if now.up {
            high > now.furthest
        } else {
            low < now.furthest
        };
        if !is_new && further {
            now.furthest = if now.up { high } else { low };
            now.speed = (now.speed + self.step).min(self.max);
        }
        let edge = |[high, low, _]: [f64; 3]| if now.up { low } else { high };
        let held = [Some([last_high, last_low, last_close]), before];
        for edge in held.into_iter().flatten().map(edge) {
            now.sar = if now.up {
                now.sar.min(edge)
            } else {
                now.sar.max(edge)
            };
        }
        self.now = Some(now);
        Some((now.sar, now.up))
    }
}
