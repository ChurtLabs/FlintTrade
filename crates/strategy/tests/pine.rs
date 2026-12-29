//! Six strategies first written in Pine, run on 3,250 made-up 15-minute
//! candles, against the trades PineWASM (commit 7232121) made from the Pine
//! originals. For the bracket, trail, supertrend and limit adds, a reference
//! written by hand agreed with PineWASM on which candle every trade began and
//! ended. None of it comes from TradingView itself.

mod common;

use common::{candle, dec, read, run};
use flinttrade_core::Decimal;
use flinttrade_strategy::orders::Candle;
use flinttrade_strategy::plain::trades;
use serde_json::Value;

fn vectors() -> (Vec<Candle>, Value) {
    let vectors: Value = serde_json::from_str(include_str!("vectors/pine.json")).unwrap();
    let candles = vectors["candles"].as_array().unwrap();
    let candles = candles
        .iter()
        .map(|row| {
            let text: Vec<String> = (1..=5).map(|index| row[index].to_string()).collect();
            candle(
                row[0].as_i64().unwrap() * 1000,
                [&text[0], &text[1], &text[2], &text[3]],
                &text[4],
            )
        })
        .collect();
    (candles, vectors["trades"].clone())
}

type Row = (usize, Decimal, usize, Decimal);

/// Checks every trade but the first `skip` of the expected ones.
fn check(name: &str, code: &str, skip: usize) {
    let (candles, expected) = vectors();
    let number = |value: &Value| usize::try_from(value.as_u64().unwrap()).unwrap();
    let expected: Vec<Row> = expected[name]
        .as_array()
        .unwrap()
        .iter()
        .skip(skip)
        .map(|row| {
            let price = |index: usize| dec(&row[index].to_string());
            (number(&row[0]), price(1), number(&row[2]), price(3))
        })
        .collect();
    let ran = run(&read(code), &candles);
    let found: Vec<Row> = trades(&ran.updates)
        .iter()
        .map(|trade| {
            let at = |time| candles.iter().position(|c| c.open_time == time).unwrap();
            (
                at(trade.entry.time),
                trade.entry.price,
                at(trade.exit.time),
                trade.exit.price,
            )
        })
        .collect();
    for (index, (found, expected)) in found.iter().zip(&expected).enumerate() {
        assert_eq!(found, expected, "{name}: trade {index}");
    }
    assert_eq!(found.len(), expected.len(), "{name}: number of trades");
}

macro_rules! same_trades {
    ($($name:ident),+ $(,)?) => {
        $(#[test]
        fn $name() {
            check(
                stringify!($name),
                include_str!(concat!("strategies/", stringify!($name), ".txt")),
                0,
            );
        })+
    };
}

same_trades!(ema_cross, trail, bracket, opening_range, limit_adds);

/// TradingView's Supertrend starts pointing down and FlintTrade's starts
/// pointing up, so Pine takes one trade when it first turns up that this does
/// not. Every trade after that is the same.
#[test]
fn supertrend_after_its_first_trade() {
    check("supertrend", include_str!("strategies/supertrend.txt"), 1);
}
