//! Candles and runs shared by the tests.
#![allow(dead_code)] // each test binary uses a part of it

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::code;
use flinttrade_strategy::file::StrategyFile;
use flinttrade_strategy::orders::{Candle, OrderUpdate};
use flinttrade_strategy::plain::{PlainFiller, PlainRules};
use flinttrade_strategy::runner::{Decision, Runner, replay};

pub fn dec(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}

pub fn instrument() -> InstrumentId {
    InstrumentId::new(Exchange::Nse, "2885").unwrap()
}

/// A 15-minute candle opening `millis` after the epoch.
pub fn candle(millis: i64, prices: [&str; 4], volume: &str) -> Candle {
    let [open, high, low, close] = prices.map(dec);
    Candle {
        open_time: IstDateTime::from_unix_millis(millis).unwrap(),
        close_time: IstDateTime::from_unix_millis(millis + 900_000).unwrap(),
        open,
        high,
        low,
        close,
        volume: dec(volume),
    }
}

/// 1 January 2026, 09:15 IST.
pub const OPEN: i64 = 1_767_239_100_000;

/// Candles from 09:15 on, each given as open, high, low and close.
pub fn candles(prices: &[[&str; 4]]) -> Vec<Candle> {
    (0_i64..)
        .zip(prices)
        .map(|(index, prices)| candle(OPEN + index * 900_000, *prices, "100"))
        .collect()
}

/// Candles whose four prices are all the close.
pub fn flat(closes: &[&str]) -> Vec<Candle> {
    let prices: Vec<_> = closes.iter().map(|close| [*close; 4]).collect();
    candles(&prices)
}

pub fn read(text: &str) -> StrategyFile {
    code::read(text).unwrap_or_else(|problems| panic!("{problems:?}\n{text}"))
}

/// A strategy on 15-minute candles from its rules, indented once.
pub fn strategy(before: &str, rules: &str) -> StrategyFile {
    read(&format!(
        "strategy(\"Test\", candle=\"15m\", holding=\"overnight\")\n{before}\ndef on_candle():\n{rules}\n"
    ))
}

/// Everything a run did.
pub struct Ran {
    pub updates: Vec<OrderUpdate>,
    pub decisions: Vec<Decision>,
}

pub fn run_with(file: &StrategyFile, rules: PlainRules, candles: &[Candle]) -> Ran {
    let mut runner = Runner::new(file, instrument()).unwrap();
    let mut filler = PlainFiller::new(rules);
    let mut ran = Ran {
        updates: Vec::new(),
        decisions: Vec::new(),
    };
    let last = replay(
        &mut runner,
        &mut filler,
        candles,
        &mut |_, news, decision| {
            ran.updates.extend_from_slice(news);
            ran.decisions.push(decision.clone());
        },
    )
    .unwrap();
    ran.updates.extend(last);
    ran
}

pub fn run(file: &StrategyFile, candles: &[Candle]) -> Ran {
    run_with(file, PlainRules::of(file, Decimal::ONE, None), candles)
}
