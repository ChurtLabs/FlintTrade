//! Candles and runs shared by the tests.
#![allow(dead_code)] // each test binary uses a part of it

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_core::ist::IstDateTime;
use flinttrade_strategy::Runner;
use flinttrade_strategy::file::CandleSize;
use flinttrade_strategy::orders::{Candle, OrderUpdate};
use flinttrade_strategy::plain::{PlainFiller, PlainRules};
use flinttrade_strategy::runner::replay;
use flinttrade_strategy_import::{Import, Options, compare};
use serde_json::Value;

pub fn dec(text: &str) -> Decimal {
    Decimal::from_str_exact(text).unwrap()
}

pub fn options() -> Options {
    Options {
        candle: CandleSize::Minutes(15),
        tick: Some(dec("0.05")),
    }
}

/// The made-up candles the strategy crate's own Pine tests use.
pub fn candles() -> Vec<Candle> {
    let vectors: Value =
        serde_json::from_str(include_str!("../../../strategy/tests/vectors/pine.json")).unwrap();
    let rows = vectors["candles"].as_array().unwrap();
    rows.iter()
        .map(|row| {
            let millis = row[0].as_i64().unwrap() * 1000;
            let number = |index: usize| dec(&row[index].to_string());
            Candle {
                open_time: IstDateTime::from_unix_millis(millis).unwrap(),
                close_time: IstDateTime::from_unix_millis(millis + 900_000).unwrap(),
                open: number(1),
                high: number(2),
                low: number(3),
                close: number(4),
                volume: number(5),
            }
        })
        .collect()
}

/// A trade: the entry's candle and price, the exit's, and the units.
pub type Row = (usize, String, usize, String, String);

/// To four places, so both sides' doubles and decimals compare.
fn show(number: f64) -> String {
    format!("{number:.4}")
}

/// Everything the import's orders did.
pub fn our_updates(import: &Import, candles: &[Candle]) -> Vec<OrderUpdate> {
    updates_in_lots(import, candles, Decimal::ONE)
}

/// The same for an instrument with lots of `lot` units.
pub fn updates_in_lots(import: &Import, candles: &[Candle], lot: Decimal) -> Vec<OrderUpdate> {
    let file = import.strategy.as_ref().unwrap();
    let instrument = InstrumentId::new(Exchange::Nse, "2885").unwrap();
    let mut runner = Runner::new(file, instrument).unwrap();
    let mut filler = PlainFiller::new(PlainRules::of(file, lot, import.start_money));
    let mut updates = Vec::new();
    let last = replay(&mut runner, &mut filler, candles, &mut |_, news, _| {
        updates.extend_from_slice(news);
    })
    .unwrap();
    updates.extend(last);
    updates
}

pub fn our_trades(import: &Import, candles: &[Candle]) -> Vec<Row> {
    let fill = import.strategy.as_ref().unwrap().test.fill;
    let index = |time: IstDateTime| candles.iter().position(|c| c.open_time == time).unwrap();
    let number = |value: Decimal| show(value.to_string().parse().unwrap());
    compare::our_trades(&our_updates(import, candles), candles, fill)
        .iter()
        .map(|trade| {
            (
                index(trade.entry_time),
                number(trade.entry_price),
                index(trade.exit_time),
                number(trade.exit_price),
                number(trade.units),
            )
        })
        .collect()
}

/// The trades PineWASM made from a script of `tests/pine` on the same candles.
///
/// They were recorded with PineWASM's `compile_and_run` at the commit named in
/// `crates/pinewasm-parse/README.md`: a price step of 0.05, 15-minute candles,
/// sessions from 0915 to 1530 in Asia/Kolkata, and everything else as it comes.
/// Scripts in version 5 went through its `migrate` first.
pub fn their_trades(script: &str) -> Vec<Row> {
    let recorded: Value = serde_json::from_str(include_str!("../pine/trades.json")).unwrap();
    let trades = recorded[script].clone();
    assert!(trades.is_array(), "no trades are recorded for {script}");
    serde_json::from_value(trades).unwrap()
}
