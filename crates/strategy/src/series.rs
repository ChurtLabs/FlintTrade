//! Built-in calculations over several candles, one candle at a time.

use std::collections::VecDeque;

use flinttrade_core::indicators::{
    Atr, BollingerBands, Dmi, Ema, EmaSeed, IndicatorResult, Macd, Obv, ParabolicSar, Rma, Rsi,
    Sma, Stochastic, Supertrend, Vwap, Wma,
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
    Macd(Macd),
    Bollinger(BollingerBands),
    Atr(Atr),
    Dmi(Dmi),
    Supertrend(Supertrend),
    Stochastic(Stochastic),
    Sar(ParabolicSar),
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
    let supertrend = || Supertrend::new(period(0), number(1)).map(Engine::Supertrend);
    let stochastic = || Stochastic::new(period(0), period(1)).map(Engine::Stochastic);
    let sar = || Ok(Engine::Sar(ParabolicSar::new(number(0), number(1))));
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
