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
use pinewasm_compiler::MarketData;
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
    let file = import.strategy.as_ref().unwrap();
    let instrument = InstrumentId::new(Exchange::Nse, "2885").unwrap();
    let mut runner = Runner::new(file, instrument).unwrap();
    let mut filler = PlainFiller::new(PlainRules::of(file, Decimal::ONE, import.start_money));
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

pub fn their_trades(source: &str, candles: &[Candle]) -> Vec<Row> {
    let mut market = MarketData::default();
    let number = |value: Decimal| value.to_string().parse::<f64>().unwrap();
    for candle in candles {
        #[allow(clippy::cast_precision_loss)]
        market.time.push(candle.open_time.unix_millis());
        market.open.push(number(candle.open));
        market.high.push(number(candle.high));
        market.low.push(number(candle.low));
        market.close.push(number(candle.close));
        market.volume.push(number(candle.volume));
    }
    market.mintick = 0.05;
    market.timeframe = "15".into();
    market.syminfo.timezone = "Asia/Kolkata".into();
    market.syminfo.session_hours = "0915-1530".into();
    let version_5 = source.contains("//@version=5");
    let source = if version_5 {
        pinewasm_migrate::migrate(source, &Default::default()).output
    } else {
        source.to_owned()
    };
    let ran = pinewasm_compiler::compile_and_run(
        &source,
        &market,
        Default::default(),
        &Default::default(),
    );
    let errors: Vec<_> = ran.diagnostics.iter().filter(|d| d.is_error()).collect();
    assert!(errors.is_empty(), "{errors:#?}\n{source}");
    assert!(ran.runtime_errors.is_empty(), "{:?}", ran.runtime_errors);
    ran.strategy
        .iter()
        .flat_map(|strategy| &strategy.trades)
        .map(|trade| {
            (
                trade.entry_bar as usize,
                show(trade.entry_price),
                trade.exit_bar as usize,
                show(trade.exit_price),
                show(trade.qty.abs()),
            )
        })
        .collect()
}
